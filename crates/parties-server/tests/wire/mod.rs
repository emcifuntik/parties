//! A real server on the loopback interface, and a client that speaks the
//! wire through the transport's own client.
//!
//! Every server lives in a temporary directory of its own, removed when the
//! test ends; every wait is bounded by [`soon`].

// Every test binary uses a different part of this module.
#![allow(dead_code)]

use core::future::Future;
use core::net::SocketAddr;
use core::time::Duration;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};

use parties_identity::SigningKey;
use parties_proto::bytes::Bytes;
use parties_proto::frame::FrameCodec;
use parties_proto::stream::StreamType;
use parties_proto::v2::{self, client_frame::Body, response::Payload, server_frame::Kind};
use parties_server::net::limits::NetLimits;
use parties_server::net::{NetConfig, Server, wall_clock};
use parties_server::settings::WorldConfig;
use parties_server::{Storage, World};
use parties_transport::handshake::client::{
    Authentication, ClientInfo, JoinCredential, Login, OwnerClaimToken, ServerCheck,
};
use parties_transport::{
    ClientConfig, ClientEndpoint, ClientSession, FrameReader, FrameWriter, Refusal, ServerConfig,
    ServerTrust,
};

/// The longest any step may take.
pub const STEP: Duration = Duration::from_secs(10);

/// Awaits `future`, and fails the test when it does not finish in time.
pub async fn soon<T>(future: impl Future<Output = T>) -> T {
    tokio::time::timeout(STEP, future)
        .await
        .expect("the step finishes in time")
}

/// A directory of its own under the system's temporary directory, removed
/// when dropped.
pub struct TempDir(PathBuf);

impl TempDir {
    pub fn new(name: &str) -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let path = std::env::temp_dir().join(format!(
            "parties-net-{name}-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).expect("a temporary directory");
        Self(path)
    }

    pub fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// A signing key that depends only on `seed`.
pub fn key(seed: u8) -> SigningKey {
    SigningKey::from_seed(&[seed; 32])
}

/// A server and what a test needs to reach it.
pub struct TestServer {
    pub server: Server,
    pub address: SocketAddr,
    pub key: Arc<SigningKey>,
    /// The ownership claim of a server without an owner.
    pub claim: Option<[u8; 32]>,
}

/// Limits that keep hostile tests short.
pub fn test_limits() -> NetLimits {
    NetLimits {
        auth_backoff_base: Duration::from_millis(1),
        auth_backoff_max: Duration::from_millis(1),
        ..NetLimits::default()
    }
}

/// Opens the world of `dir`, migrating a new database.
pub fn open_world(dir: &Path, key: &SigningKey) -> World {
    let mut storage = Storage::open(&dir.join("parties.db")).expect("the database opens");
    if !storage
        .pending_migrations()
        .expect("the schema version is readable")
        .is_empty()
    {
        storage.migrate().expect("the database migrates");
    }
    World::open(storage, WorldConfig::new(key.public_key()), wall_clock()).expect("the world opens")
}

/// Starts a server over the data in `dir`, as `parties-server` does: a
/// claim when it has no owner.
pub fn start(dir: &Path, limits: NetLimits) -> TestServer {
    start_with(dir, limits, transport())
}

/// The transport configuration `parties-server` uses, with the default
/// congestion controller.
pub fn transport() -> ServerConfig {
    parties_server::net::server_transport(parties_transport::CongestionControl::default())
}

pub fn start_with(dir: &Path, limits: NetLimits, transport: ServerConfig) -> TestServer {
    let key = Arc::new(key(200));
    let mut world = open_world(dir, &key);
    let claim = if world.has_owner() {
        None
    } else {
        let (token, _) = world.issue_owner_claim(wall_clock());
        Some(token.expect("a claim"))
    };
    restart(dir, world, key, limits, transport, claim)
}

/// Starts the network part around a world that is already open.
pub fn restart(
    dir: &Path,
    world: World,
    key: Arc<SigningKey>,
    limits: NetLimits,
    transport: ServerConfig,
    claim: Option<[u8; 32]>,
) -> TestServer {
    let server = Server::start(
        world,
        Arc::clone(&key),
        NetConfig {
            listen: vec!["127.0.0.1:0".parse().expect("an address")],
            transport,
            limits,
            files_dir: dir.join("files"),
            uploads_dir: dir.join("tmp"),
            claim_file: None,
        },
    )
    .expect("the server starts");
    let address = server.local_addrs()[0];
    TestServer {
        server,
        address,
        key,
        claim,
    }
}

/// A client on the wire.
pub struct Raw {
    pub endpoint: ClientEndpoint,
    pub session: ClientSession,
    pub events: Vec<v2::Event>,
    next_request: u32,
}

pub fn client_info() -> ClientInfo {
    ClientInfo {
        name: "parties-server tests".to_owned(),
        version: "2.0.0".to_owned(),
        platform: "loopback".to_owned(),
    }
}

pub fn client_endpoint() -> ClientEndpoint {
    ClientEndpoint::bind(
        "127.0.0.1:0".parse().expect("an address"),
        ClientConfig::default(),
    )
    .expect("a client socket")
}

/// Signs in with the key of `seed`, a display name and a credential.
pub async fn sign_in(
    server: &TestServer,
    seed: u8,
    join: Option<JoinCredential>,
) -> Result<Raw, Refusal> {
    let endpoint = client_endpoint();
    let check = soon(endpoint.connect(
        server.address,
        &ServerTrust::pinned(server.key.public_key()),
    ))
    .await
    .expect("connected");
    let ServerCheck::Trusted(trusted) = check else {
        panic!("the key is pinned");
    };
    let greeted = soon(trusted.hello(&client_info())).await.expect("greeted");
    let login = Login {
        display_name: format!("User {seed}"),
        join,
        ..Login::default()
    };
    match soon(greeted.authenticate(&key(seed), &login))
        .await
        .expect("an answer")
    {
        Authentication::Accepted(session) => Ok(Raw {
            endpoint,
            session: *session,
            events: Vec::new(),
            next_request: 1,
        }),
        Authentication::Refused(refused) => Err(refused.refusal),
    }
}

/// The owner: signs in with the server's claim.
pub async fn claim(server: &TestServer, seed: u8) -> Raw {
    let token = server.claim.expect("the server has an open claim");
    sign_in(
        server,
        seed,
        Some(JoinCredential::OwnerClaim(OwnerClaimToken::new(token))),
    )
    .await
    .expect("the claim admits")
}

/// A join code credential.
pub fn code(text: &str) -> JoinCredential {
    JoinCredential::Code(text.parse().expect("a join code"))
}

impl Raw {
    pub fn me(&self) -> u64 {
        self.session.accepted.user_id
    }

    pub fn session_id(&self) -> u64 {
        self.session.accepted.session_id
    }

    /// The id of the channel called `name` in the snapshot.
    pub fn channel(&self, name: &str) -> u64 {
        self.session
            .ready
            .channels
            .iter()
            .find(|channel| channel.name == name)
            .unwrap_or_else(|| panic!("a channel called {name}"))
            .id
    }

    /// Sends a request and reads until its response; events on the way are
    /// kept.
    pub async fn request(&mut self, body: Body) -> v2::Response {
        let request_id = self.next_request;
        self.next_request += 1;
        soon(self.session.control_tx.send(&v2::ClientFrame {
            request_id,
            reason: String::new(),
            body: Some(body),
        }))
        .await
        .expect("sent");
        loop {
            let frame = soon(self.session.control_rx.next())
                .await
                .expect("a frame")
                .expect("the stream is open");
            match frame.kind {
                Some(Kind::Response(response)) if response.request_id == request_id => {
                    return response;
                }
                Some(Kind::Event(event)) => self.events.push(event),
                _ => {}
            }
        }
    }

    /// A request that must succeed; its payload.
    pub async fn ok(&mut self, body: Body) -> Option<Payload> {
        let response = self.request(body).await;
        assert!(
            response.status.is_none(),
            "the request succeeds: {:?}",
            response.status
        );
        response.payload
    }

    /// Reads events until one matches.
    pub async fn event(&mut self, wanted: impl Fn(&v2::Event) -> bool) -> v2::Event {
        if let Some(index) = self.events.iter().position(&wanted) {
            return self.events.remove(index);
        }
        loop {
            let frame = soon(self.session.control_rx.next())
                .await
                .expect("a frame")
                .expect("the stream is open");
            if let Some(Kind::Event(event)) = frame.kind {
                if wanted(&event) {
                    return event;
                }
                self.events.push(event);
            }
        }
    }

    /// Creates a join code as the owner.
    pub async fn create_code(&mut self) -> String {
        match self
            .ok(Body::CreateJoinCode(v2::CreateJoinCode {
                label: "test".to_owned(),
                max_uses: 10,
                ..v2::CreateJoinCode::default()
            }))
            .await
        {
            Some(Payload::CreateJoinCode(result)) => result.code,
            other => panic!("a join code: {other:?}"),
        }
    }

    /// Runs one bulk request; its response frames.
    pub async fn bulk(&mut self, body: Body) -> Vec<v2::Response> {
        let (send, recv) = soon(self.session.connection.open_stream(StreamType::Bulk))
            .await
            .expect("a bulk stream");
        let mut writer = FrameWriter::<v2::ClientFrame>::new(send, FrameCodec::BULK);
        soon(writer.send(&v2::ClientFrame {
            request_id: 1,
            reason: String::new(),
            body: Some(body),
        }))
        .await
        .expect("sent");
        writer.stream_mut().finish().expect("finished");
        let mut reader = FrameReader::<v2::Response>::new(recv, FrameCodec::BULK);
        let mut frames = Vec::new();
        while let Some(frame) = soon(reader.next()).await.expect("a frame") {
            frames.push(frame);
        }
        frames
    }

    /// Joins a voice channel and publishes a track of `kind`; its id.
    pub async fn publish(&mut self, kind: v2::TrackKind) -> u32 {
        let request = v2::PublishTrack {
            kind: kind.into(),
            codec: if matches!(kind, v2::TrackKind::Screen | v2::TrackKind::Camera) {
                v2::VideoCodec::Av1.into()
            } else {
                v2::VideoCodec::Unspecified.into()
            },
            width: 1280,
            height: 720,
            ..v2::PublishTrack::default()
        };
        match self.ok(Body::PublishTrack(request)).await {
            Some(Payload::PublishTrack(result)) => result.track.expect("a track").id,
            other => panic!("a track: {other:?}"),
        }
    }

    pub async fn join_voice(&mut self, channel: u64) {
        self.ok(Body::JoinVoice(v2::JoinVoice {
            channel_id: channel,
            decode_codecs: vec![v2::VideoCodec::Av1.into()],
            ..v2::JoinVoice::default()
        }))
        .await;
    }
}

/// The bytes of a file of `len` bytes that depend on `seed`.
pub fn file_bytes(len: usize, seed: u8) -> Vec<u8> {
    (0..len)
        .map(|n| (n as u8).wrapping_mul(31).wrapping_add(seed))
        .collect()
}

pub fn sha512(data: &[u8]) -> Bytes {
    use sha2::Digest;
    Bytes::copy_from_slice(&sha2::Sha512::digest(data))
}
