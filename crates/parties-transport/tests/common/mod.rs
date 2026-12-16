//! Helpers shared by the integration tests.
//!
//! Every test runs both ends of a connection in one process, over the
//! loopback interface and ports the operating system picks. Deadlines are
//! shortened so that a test takes a fraction of a second, and every wait is
//! bounded by [`soon`], so that a defect fails a test instead of hanging
//! it.
//!
//! [`raw`] is a second, independent implementation of a peer, written
//! against the QUIC library directly: the tests use it to do what the
//! crate's own client and server never do.

// Every test binary uses a different part of this module.
#![allow(dead_code)]

pub mod raw;

use core::future::Future;
use core::net::SocketAddr;
use core::time::Duration;
use std::sync::Arc;

use parties_identity::{PublicKey, SigningKey};
use parties_proto::bytes::Bytes;
use parties_proto::v2::{
    AuthOk, Channel, ChannelKind, ChannelPermissions, JoinPolicy, JoinRequirements, Member, Ready,
    Role, RoleLimits, ServerSettings, Track, TrackKind, VoiceState,
};
use parties_transport::handshake::client::{
    Authentication, ClientInfo, Login, ServerCheck, TrustedServer,
};
use parties_transport::handshake::server::{
    Admission, AdmissionPolicy, AdmissionRequest, ServerInfo,
};
use parties_transport::{
    ClientConfig, ClientEndpoint, ClientSession, ReadyFrames, ServerConfig, ServerEndpoint,
    ServerHandshakeError, ServerIdentity, ServerSession, ServerTrust,
};
use tokio::task::JoinHandle;

/// The longest any step of a test may take. Far above what loopback needs,
/// so that a slow machine does not fail a test, and far below forever.
const STEP: Duration = Duration::from_secs(5);

/// Awaits `future`, and fails the test when it does not finish in time.
pub async fn soon<T>(future: impl Future<Output = T>) -> T {
    tokio::time::timeout(STEP, future)
        .await
        .expect("the step finishes in time")
}

/// A signing key that depends only on `seed`.
pub fn key(seed: u8) -> SigningKey {
    SigningKey::from_seed(&[seed; 32])
}

/// The seed of the server's identity key in most tests.
pub const SERVER: u8 = 0x51;

/// The seed of the user's identity key in most tests.
pub const USER: u8 = 0x75;

/// An address on the loopback interface with a port the system picks.
pub fn loopback() -> SocketAddr {
    SocketAddr::from(([127, 0, 0, 1], 0))
}

/// The configuration of a server with deadlines short enough for a test.
pub fn server_config() -> ServerConfig {
    ServerConfig {
        auth_deadline: Duration::from_millis(1500),
        refusal_linger: Duration::from_millis(500),
        ready_timeout: Duration::from_secs(3),
        ..ServerConfig::default()
    }
}

/// The configuration of a client with deadlines short enough for a test.
pub fn client_config() -> ClientConfig {
    ClientConfig {
        handshake_timeout: Duration::from_secs(3),
        ..ClientConfig::default()
    }
}

/// What the test server announces: an open server with a name.
pub fn info() -> ServerInfo {
    ServerInfo::new(
        "Friday Night",
        JoinRequirements {
            policy: JoinPolicy::Open.into(),
            ..JoinRequirements::default()
        },
    )
    .expect("a short name fits HelloAck")
}

pub fn member(user_id: u64, display_name: &str) -> Member {
    Member {
        user_id,
        display_name: display_name.to_owned(),
        picture_sha512: Bytes::from(vec![0xA5; 64]),
        joined_at_ms: 1_800_000_000_000 + user_id,
        ..Member::default()
    }
}

/// A small state snapshot with something in every field.
pub fn snapshot() -> Ready {
    Ready {
        more: false,
        seq: 41,
        settings: Some(ServerSettings {
            revision: 3,
            name: "Friday Night".to_owned(),
            ..ServerSettings::default()
        }),
        owner_id: 100,
        everyone_role_id: 1,
        me: Some(member(7, "Mila")),
        roles: vec![
            Role {
                id: 1,
                name: "@everyone".to_owned(),
                permissions: 0x3,
                ..Role::default()
            },
            Role {
                id: 2,
                name: "Moderator".to_owned(),
                position: 1,
                permissions: 0xFF,
                ..Role::default()
            },
        ],
        channels: vec![Channel {
            id: 50,
            kind: ChannelKind::Voice.into(),
            name: "Lobby".to_owned(),
            ..Channel::default()
        }],
        server_permissions: 0x3,
        channel_permissions: vec![ChannelPermissions {
            channel_id: 50,
            permissions: 0x3,
        }],
        limits: Some(RoleLimits {
            max_video_bitrate: 4000,
            ..RoleLimits::default()
        }),
        voice_states: vec![VoiceState {
            session_id: 9,
            user_id: 100,
            channel_id: 50,
            ..VoiceState::default()
        }],
        tracks: vec![Track {
            id: 21,
            kind: TrackKind::Voice.into(),
            session_id: 9,
            user_id: 100,
            channel_id: 50,
            ..Track::default()
        }],
        members: vec![member(100, "Owner"), member(7, "Mila")],
        members_partial: false,
        member_count: 2,
        read_states: Vec::new(),
        // The cache key of the server: it travels with the snapshot.
        picture_cache_key: vec![0xC3; 32].into(),
    }
}

/// A state snapshot with `members` entries in its member directory: about
/// 120 bytes each, so a few hundred of them no longer fit one frame.
pub fn large_snapshot(members: usize) -> Ready {
    let mut ready = snapshot();
    ready.members = (0..members)
        .map(|index| {
            let id = 1000 + u64::try_from(index).expect("an index");
            member(id, &format!("Member number {index} of the directory"))
        })
        .collect();
    ready.member_count = u32::try_from(members).expect("a count");
    ready
}

/// The identifiers the test server hands out.
pub fn auth_ok() -> AuthOk {
    AuthOk {
        user_id: 7,
        session_id: 0x5E55_0001,
        picture_wanted: true,
    }
}

/// Admits a session with the given snapshot.
pub fn admit(ready: Ready) -> Admission {
    Admission::admit(
        auth_ok(),
        ReadyFrames::split(ready).expect("the snapshot is within the limits"),
    )
}

/// A policy that admits every verified key with [`snapshot`].
pub fn admit_everyone() -> impl AdmissionPolicy + 'static {
    |_request: AdmissionRequest| async { admit(snapshot()) }
}

/// A server endpoint on the loopback interface.
pub struct TestServer {
    pub endpoint: Arc<ServerEndpoint>,
    pub address: SocketAddr,
    pub key: PublicKey,
}

impl TestServer {
    /// A server with the identity key of seed [`SERVER`] and the test
    /// configuration.
    pub fn start() -> Self {
        Self::with(SERVER, server_config())
    }

    pub fn with(seed: u8, config: ServerConfig) -> Self {
        let identity =
            ServerIdentity::self_signed(Arc::new(key(seed))).expect("a certificate is generated");
        let key = *identity.public_key();
        let endpoint =
            ServerEndpoint::bind(loopback(), identity, config).expect("the socket is bound");
        let address = endpoint
            .local_addr()
            .expect("a bound socket has an address");
        Self {
            endpoint: Arc::new(endpoint),
            address,
            key,
        }
    }

    /// Accepts the next connection and runs the handshake with `policy`, in
    /// a task of its own.
    pub fn serve<P>(&self, policy: P) -> JoinHandle<Result<ServerSession, ServerHandshakeError>>
    where
        P: AdmissionPolicy + 'static,
    {
        self.serve_as(info(), policy)
    }

    pub fn serve_as<P>(
        &self,
        info: ServerInfo,
        mut policy: P,
    ) -> JoinHandle<Result<ServerSession, ServerHandshakeError>>
    where
        P: AdmissionPolicy + 'static,
    {
        let endpoint = Arc::clone(&self.endpoint);
        tokio::spawn(async move {
            let incoming = endpoint.accept().await.expect("the endpoint is open");
            incoming.accept().handshake(&info, &mut policy).await
        })
    }

    /// The pin of this server.
    pub fn trust(&self) -> ServerTrust {
        ServerTrust::pinned(self.key)
    }
}

/// The result of a server task.
pub async fn served(
    task: JoinHandle<Result<ServerSession, ServerHandshakeError>>,
) -> Result<ServerSession, ServerHandshakeError> {
    soon(task).await.expect("the server task does not panic")
}

/// A client endpoint on the loopback interface with the test configuration.
pub fn client() -> ClientEndpoint {
    client_with(client_config())
}

pub fn client_with(config: ClientConfig) -> ClientEndpoint {
    ClientEndpoint::bind(loopback(), config).expect("the socket is bound")
}

/// Connects with the server's key pinned.
pub async fn connect(endpoint: &ClientEndpoint, server: &TestServer) -> TrustedServer {
    match soon(endpoint.connect(server.address, &server.trust()))
        .await
        .expect("the connection is established")
    {
        ServerCheck::Trusted(connection) => connection,
        ServerCheck::Unknown(_) => panic!("a pinned key is not unknown"),
    }
}

/// What the test client says about itself.
pub fn client_info() -> ClientInfo {
    ClientInfo {
        name: "parties-transport tests".to_owned(),
        version: "2.0.0".to_owned(),
        platform: "loopback".to_owned(),
    }
}

/// The whole client side: connect with the pin, greet, sign in with the
/// key of seed [`USER`].
pub async fn sign_in(endpoint: &ClientEndpoint, server: &TestServer) -> ClientSession {
    let connection = connect(endpoint, server).await;
    let greeted = soon(connection.hello(&client_info()))
        .await
        .expect("the server answers Hello");
    match soon(greeted.authenticate(&key(USER), &Login::default()))
        .await
        .expect("the server answers Authenticate")
    {
        Authentication::Accepted(session) => *session,
        Authentication::Refused(refused) => panic!("refused: {}", refused.refusal),
    }
}

/// Both ends of an authenticated connection.
pub struct Pair {
    pub server: TestServer,
    pub client_endpoint: ClientEndpoint,
    pub client: ClientSession,
    pub session: ServerSession,
}

/// An authenticated connection between the crate's own client and server.
pub async fn established() -> Pair {
    established_with(server_config(), client_config()).await
}

pub async fn established_with(server_config: ServerConfig, client_config: ClientConfig) -> Pair {
    let server = TestServer::with(SERVER, server_config);
    let task = server.serve(admit_everyone());
    let client_endpoint = client_with(client_config);
    let client = sign_in(&client_endpoint, &server).await;
    let session = served(task).await.expect("the handshake succeeds");
    Pair {
        server,
        client_endpoint,
        client,
        session,
    }
}
