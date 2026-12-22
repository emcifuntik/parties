//! A server that says what a test tells it, for moments the real one does
//! not stop at. It is the transport's server endpoint with a party of one
//! voice room; it admits one session, and what it answers is the test's.

use core::net::Ipv4Addr;
use std::sync::Arc;

use parties_identity::{KeyHash, SigningKey};
use parties_proto::v2::{
    self, AuthOk, ClientFrame, JoinPolicy, JoinRequirements, Response, ServerFrame,
    client_frame::Body,
};
use parties_transport::handshake::server::{Admission, AdmissionRequest, ServerInfo};
use parties_transport::{
    Connection, FrameReader, FrameWriter, ReadyFrames, ServerConfig, ServerEndpoint, ServerIdentity,
};
use tokio::task::JoinHandle;

use super::soon;

const USER: u64 = 7;
const SESSION: u64 = 70;
const EVERYONE: u64 = 100;
const ROOM: u64 = 50;

/// The number of the last event before the client signed in.
const SEQ: u64 = 10;

/// A server that waits for its one session.
pub struct ScriptedServer {
    /// The link that joins its party.
    pub link: String,
    session: JoinHandle<ScriptedSession>,
}

impl ScriptedServer {
    pub fn start() -> Self {
        let key = Arc::new(SigningKey::from_seed(&[210; 32]));
        let hash = KeyHash::of(&key.public_key());
        let identity = ServerIdentity::self_signed(key).expect("a certificate of the key");
        let endpoint = ServerEndpoint::bind(
            (Ipv4Addr::LOCALHOST, 0).into(),
            identity,
            ServerConfig::default(),
        )
        .expect("a loopback socket");
        let address = endpoint.local_addr().expect("the bound address");
        Self {
            link: format!("parties://{address}#h={hash}"),
            session: tokio::spawn(admit(endpoint)),
        }
    }

    /// The session of the client, once it has signed in.
    pub async fn session(self) -> ScriptedSession {
        soon(self.session).await.expect("a client signs in")
    }
}

/// Admits the first client that gets through the handshake. One that only
/// looks at the key of the server first does not.
async fn admit(endpoint: ServerEndpoint) -> ScriptedSession {
    let open = JoinRequirements {
        policy: JoinPolicy::Open.into(),
        ..JoinRequirements::default()
    };
    let info = ServerInfo::new("Scripted".to_owned(), open).expect("a short name");
    let mut policy = |_: AdmissionRequest| async {
        let ok = AuthOk {
            user_id: USER,
            session_id: SESSION,
            picture_wanted: false,
        };
        Admission::admit(ok, ReadyFrames::split(party()).expect("a small party"))
    };
    loop {
        let incoming = endpoint.accept().await.expect("the endpoint is open");
        if let Ok(session) = incoming.accept().handshake(&info, &mut policy).await {
            return ScriptedSession {
                tx: session.control_tx,
                rx: session.control_rx,
                _connection: session.connection,
                _endpoint: endpoint,
            };
        }
    }
}

/// A party of the user alone, with a voice room.
fn party() -> v2::Ready {
    v2::Ready {
        seq: SEQ,
        settings: Some(v2::ServerSettings {
            revision: 1,
            name: "Scripted".to_owned(),
            ..v2::ServerSettings::default()
        }),
        owner_id: 1,
        everyone_role_id: EVERYONE,
        me: Some(user()),
        roles: vec![v2::Role {
            id: EVERYONE,
            name: "@everyone".to_owned(),
            ..v2::Role::default()
        }],
        channels: vec![v2::Channel {
            id: ROOM,
            kind: v2::ChannelKind::Voice.into(),
            name: "Lobby".to_owned(),
            ..v2::Channel::default()
        }],
        channel_permissions: vec![v2::ChannelPermissions {
            channel_id: ROOM,
            permissions: 0x3,
        }],
        members: vec![user()],
        member_count: 1,
        ..v2::Ready::default()
    }
}

fn user() -> v2::Member {
    v2::Member {
        user_id: USER,
        display_name: "Mila".to_owned(),
        presence: v2::Presence::Online.into(),
        ..v2::Member::default()
    }
}

/// The one session, from the side of the server.
pub struct ScriptedSession {
    tx: FrameWriter<ServerFrame>,
    rx: FrameReader<ClientFrame>,
    // Dropped, they end the session.
    _connection: Connection,
    _endpoint: ServerEndpoint,
}

impl ScriptedSession {
    /// Lets the user into the voice room they ask for, and tells nobody
    /// that they are in it. Other requests on the way stay unanswered.
    pub async fn let_into_the_room(&mut self) {
        let request_id = loop {
            let frame = soon(self.rx.next())
                .await
                .expect("a frame")
                .expect("the stream is open");
            if let Some(Body::JoinVoice(join)) = frame.body {
                assert_eq!(join.channel_id, ROOM);
                break frame.request_id;
            }
        };
        self.send(Response {
            request_id,
            status: None,
            payload: None,
        })
        .await;
    }

    /// Tells everybody that the user is in the room.
    pub async fn say_who_is_in_the_room(&mut self) {
        let state = v2::VoiceState {
            session_id: SESSION,
            user_id: USER,
            channel_id: ROOM,
            ..v2::VoiceState::default()
        };
        self.send(v2::Event {
            seq: SEQ + 1,
            body: Some(v2::event::Body::VoiceStateUpdated(v2::VoiceStateUpdated {
                state: Some(state),
            })),
        })
        .await;
    }

    async fn send(&mut self, frame: impl Into<ServerFrame>) {
        soon(self.tx.send(&frame.into()))
            .await
            .expect("the control stream takes a frame");
    }
}
