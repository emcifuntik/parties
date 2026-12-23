//! A scripted server, and an engine to connect to it.
//!
//! | Module | What it holds |
//! |---|---|
//! | this one | [`TestServer`] and [`Peer`]: a server a test scripts request by request. [`Client`]: an engine with an identity |
//! | [`room`] | [`room::RoomServer`]: a server with voice rooms that answers by itself and forwards audio |
//! | [`chat`] | [`chat::ChatServer`]: a server with a chat, files and pictures that answers by itself, and can be made to misbehave |
//! | [`real`] | [`real::RealServer`]: the real server (`parties-server`), in process, over a world in a temporary directory |
//! | [`sound`] | Tones for a virtual microphone, and how much of a tone the virtual speakers played |
//! | [`voice`] | [`voice::Voice`]: a member with a virtual microphone and speakers in a voice room |
//! | [`greedy`] | [`greedy::greedy_host`]: a video host whose encoder makes more than its target, so that a real server refuses frames of a share |
//!
//! [`TestServer`] is the transport's server endpoint and handshake with a script in place of a world: it
//! admits a session with the snapshot the test gave it, and hands the test a [`Peer`] for every admitted
//! session. Through the peer the test reads the client's requests, answers them, pushes events and closes
//! the connection with a close code of its choice.
//!
//! Both ends run in one process over the loopback interface, on ports the operating system picks. Every
//! wait is bounded by [`soon`], so a defect fails a test instead of hanging it.

// Every test binary uses a different part of this module.
#![allow(dead_code)]

pub mod chat;
pub mod greedy;
pub mod query;
pub mod real;
pub mod room;
pub mod sound;
pub mod voice;

use core::future::Future;
use core::net::SocketAddr;
use core::time::Duration;
use std::sync::{Arc, Mutex};

use parties_audio::device::virtual_device::VirtualBackend;
use parties_core::{
    Change, ChangeStream, Connect, Engine, EngineConfig, HeadlessPlatform, ReconnectPolicy,
    ServerRef, SessionId, SessionReader, SessionState, Update, VideoHost,
};
use parties_identity::handshake::PasswordKey;
use parties_identity::{Host, JoinLink, PhraseV2, PublicKey, SigningKey};
use parties_proto::codes::CloseCode;
use parties_proto::frame::FrameCodec;
use parties_proto::stream::StreamType;
use parties_proto::v2::authenticate::JoinCredential;
use parties_proto::v2::{
    self, AuthOk, Authenticate, Channel, ChannelKind, ChannelPermissions, ClientFrame, Event,
    Hello, JoinPolicy, JoinRequirements, Member, Presence, Ready, Response, Role, ServerFrame,
    ServerSettings, Status, StatusCode, event, response,
};
use parties_store::settings::VoiceSettings;
use parties_store::{
    IdentitySecret, Keystore, MemoryKeystore, NewKey, PartyAddress, Store, Timestamp,
};
use parties_transport::handshake::client::ClientInfo;
use parties_transport::handshake::server::{Admission, AdmissionRequest, ServerInfo};
use parties_transport::{
    ClientConfig, Connection, FrameReader, FrameWriter, ReadyFrames, Refusal, ServerConfig,
    ServerEndpoint, ServerIdentity,
};
use tokio::sync::mpsc;
use tokio::task::JoinHandle;

/// The longest any step of a test may take. Far above what loopback needs,
/// so that a slow machine does not fail a test, and far below forever.
pub const STEP: Duration = Duration::from_secs(10);

/// Awaits `future`, and fails the test when it does not finish in time,
/// with the line that waited for it.
#[track_caller]
pub fn soon<T>(future: impl Future<Output = T>) -> impl Future<Output = T> {
    let step = std::panic::Location::caller();
    async move {
        match tokio::time::timeout(STEP, future).await {
            Ok(done) => done,
            Err(_) => panic!("the step at {step} did not finish in time"),
        }
    }
}

/// A signing key that depends only on `seed`.
pub fn key(seed: u8) -> SigningKey {
    SigningKey::from_seed(&[seed; 32])
}

/// The user id of the member the tests sign in as.
pub const ME: u64 = 7;

/// The role every member has.
pub const EVERYONE: u64 = 100;

/// The voice channel of the fixture snapshot.
pub const LOBBY: u64 = 50;

/// The text channel of the fixture snapshot.
pub const GENERAL: u64 = 51;

pub fn member(user_id: u64, name: &str) -> Member {
    Member {
        user_id,
        display_name: name.to_owned(),
        presence: Presence::Online as i32,
        joined_at_ms: 1_760_000_000_000,
        ..Member::default()
    }
}

pub fn channel(id: u64, kind: ChannelKind, name: &str) -> Channel {
    Channel {
        id,
        kind: kind as i32,
        name: name.to_owned(),
        ..Channel::default()
    }
}

/// A small state snapshot with something in every collection the tests
/// look at.
pub fn snapshot(name: &str) -> Ready {
    Ready {
        seq: 10,
        settings: Some(ServerSettings {
            revision: 1,
            name: name.to_owned(),
            ..ServerSettings::default()
        }),
        owner_id: 1,
        everyone_role_id: EVERYONE,
        me: Some(member(ME, "Mila")),
        roles: vec![Role {
            id: EVERYONE,
            name: "@everyone".to_owned(),
            ..Role::default()
        }],
        channels: vec![
            channel(LOBBY, ChannelKind::Voice, "Lobby"),
            channel(GENERAL, ChannelKind::Text, "general"),
        ],
        channel_permissions: vec![ChannelPermissions {
            channel_id: LOBBY,
            permissions: 0x3,
        }],
        members: vec![member(ME, "Mila"), member(8, "Jonas")],
        member_count: 2,
        ..Ready::default()
    }
}

/// What the scripted server does with the next sign-in.
pub struct Script {
    /// The snapshot an admitted session gets.
    pub ready: Ready,
    /// Refuse every sign-in with this, instead of admitting it.
    pub refusal: Option<Refusal>,
    /// The key of the join password. When it is set, a sign-in needs a
    /// proof made with it for its own connection; without one it is told
    /// `JOIN_REQUIRED`.
    pub password: Option<PasswordKey>,
    /// The session id of the next admitted session.
    pub next_session: u64,
}

/// A server that follows a script.
pub struct TestServer {
    endpoint: Arc<ServerEndpoint>,
    pub address: SocketAddr,
    pub key: PublicKey,
    script: Arc<Mutex<Script>>,
    peers: mpsc::Receiver<Peer>,
    accepting: JoinHandle<()>,
}

impl TestServer {
    /// Starts a server with the identity key of `seed` that admits every
    /// sign-in with `ready`.
    pub fn start(seed: u8, ready: Ready) -> Self {
        Self::start_with(seed, ready, ServerConfig::default())
    }

    pub fn start_with(seed: u8, ready: Ready, config: ServerConfig) -> Self {
        let open = JoinRequirements {
            policy: JoinPolicy::Open.into(),
            ..JoinRequirements::default()
        };
        Self::start_announcing(seed, ready, config, open)
    }

    /// Starts a server that announces `join` in `HelloAck`.
    pub fn start_announcing(
        seed: u8,
        ready: Ready,
        config: ServerConfig,
        join: JoinRequirements,
    ) -> Self {
        let identity =
            ServerIdentity::self_signed(Arc::new(key(seed))).expect("a certificate of the key");
        let public_key = *identity.public_key();
        let endpoint = Arc::new(
            ServerEndpoint::bind(SocketAddr::from(([127, 0, 0, 1], 0)), identity, config)
                .expect("a loopback socket"),
        );
        let address = endpoint.local_addr().expect("the bound address");
        let name = ready
            .settings
            .as_ref()
            .map(|settings| settings.name.clone())
            .unwrap_or_default();
        let script = Arc::new(Mutex::new(Script {
            ready,
            refusal: None,
            password: None,
            next_session: 70,
        }));
        let info = ServerInfo::new(name, join).expect("a short name fits HelloAck");
        let (admitted, peers) = mpsc::channel(16);
        let accepting = tokio::spawn(accept(
            Arc::clone(&endpoint),
            Arc::clone(&script),
            info,
            admitted,
        ));
        Self {
            endpoint,
            address,
            key: public_key,
            script,
            peers,
            accepting,
        }
    }

    /// Changes what the next sign-ins get.
    pub fn script(&self, change: impl FnOnce(&mut Script)) {
        change(&mut self.script.lock().expect("the script"));
    }

    /// The next session the server admitted.
    pub async fn peer(&mut self) -> Peer {
        soon(self.peers.recv())
            .await
            .expect("the server is running")
    }

    /// Whether no session was admitted that the test has not taken.
    pub fn no_peer(&mut self) -> bool {
        self.peers.try_recv().is_err()
    }

    /// Where the server is reached, as the client database writes it.
    pub fn party_address(&self) -> PartyAddress {
        let host = Host::from_ip(self.address.ip()).expect("a loopback address");
        PartyAddress::new(host, self.address.port()).expect("a port")
    }

    /// A join link to the server, with or without a join code.
    pub fn link(&self, code: Option<&str>) -> JoinLink {
        let code = code.map_or_else(String::new, |code| format!("/j/{code}"));
        format!(
            "parties://{}{code}#h={}",
            self.address,
            parties_identity::KeyHash::of(&self.key)
        )
        .parse()
        .expect("a join link")
    }

    /// Stops the server: every connection closes with `SERVER_SHUTDOWN`,
    /// and nothing answers at its address any more.
    pub async fn shutdown(self) {
        self.accepting.abort();
        self.endpoint.shutdown().await;
    }
}

/// Admits connections until the endpoint is closed.
async fn accept(
    endpoint: Arc<ServerEndpoint>,
    script: Arc<Mutex<Script>>,
    info: ServerInfo,
    admitted: mpsc::Sender<Peer>,
) {
    while let Some(incoming) = endpoint.accept().await {
        let script = Arc::clone(&script);
        let info = info.clone();
        let admitted = admitted.clone();
        tokio::spawn(async move {
            // What the client sent with its last `Authenticate`, and what
            // the script answered.
            let seen: Arc<Mutex<Option<(Authenticate, AuthOk, u64)>>> = Arc::default();
            let mut policy = {
                let seen = Arc::clone(&seen);
                move |request: AdmissionRequest| {
                    let script = Arc::clone(&script);
                    let seen = Arc::clone(&seen);
                    async move {
                        let mut script = script.lock().expect("the script");
                        if let Some(refusal) = script.refusal {
                            return Admission::Refuse(refusal);
                        }
                        if let Some(password) = &script.password {
                            // The proof is good on this connection only.
                            let expected = password.proof(&request.exporter);
                            let proven = matches!(
                                &request.authenticate.join_credential,
                                Some(JoinCredential::PasswordProof(proof))
                                    if proof.as_ref() == expected.as_bytes().as_slice()
                            );
                            if !proven {
                                return Admission::Refuse(Refusal::JoinRequired);
                            }
                        }
                        let ok = AuthOk {
                            user_id: ME,
                            session_id: script.next_session,
                            picture_wanted: false,
                        };
                        script.next_session += 1;
                        let seq = script.ready.seq;
                        *seen.lock().expect("the login") = Some((request.authenticate, ok, seq));
                        let ready = ReadyFrames::split(script.ready.clone())
                            .expect("the snapshot of the script fits its frames");
                        Admission::admit(ok, ready)
                    }
                }
            };
            // A handshake that fails is the client's to report: a refusal,
            // a rejected key, a deadline.
            let Ok(session) = incoming.accept().handshake(&info, &mut policy).await else {
                return;
            };
            let Some((authenticate, ok, seq)) = seen.lock().expect("the login").take() else {
                return;
            };
            let _ = admitted
                .send(Peer {
                    connection: session.connection,
                    tx: session.control_tx,
                    rx: session.control_rx,
                    hello: session.hello,
                    authenticate,
                    session_id: ok.session_id,
                    seq,
                    microphone_requests: Vec::new(),
                })
                .await;
        });
    }
}

/// One admitted session, from the server's side.
pub struct Peer {
    pub connection: Connection,
    tx: FrameWriter<ServerFrame>,
    rx: FrameReader<ClientFrame>,
    /// What the client said about itself.
    pub hello: Hello,
    /// The login the server admitted.
    pub authenticate: Authenticate,
    /// The session id the server gave the connection.
    pub session_id: u64,
    /// The sequence number of the last event sent, or of the snapshot.
    seq: u64,
    /// The ids of the requests for the microphone's track that
    /// [`Peer::request`] put aside.
    pub microphone_requests: Vec<u32>,
}

impl Peer {
    /// The next request of the client that a test's script is about.
    ///
    /// A session that is in a voice room asks for the track of its
    /// microphone by itself (`PublishTrack` of kind voice). That request
    /// is nobody's script: it is put aside, unanswered, in
    /// [`Peer::microphone_requests`], and the next request is returned.
    /// A session without that track listens and does not send, which is
    /// all the control-plane tests need. The voice tests run against
    /// `room::RoomServer`, which answers it.
    pub async fn request(&mut self) -> ClientFrame {
        loop {
            let frame = soon(self.rx.next())
                .await
                .expect("the control stream is good")
                .expect("the client sends a request");
            match &frame.body {
                Some(v2::client_frame::Body::PublishTrack(publish))
                    if publish.kind == v2::TrackKind::Voice as i32 =>
                {
                    self.microphone_requests.push(frame.request_id);
                }
                _ => return frame,
            }
        }
    }

    /// The next request, which must be the one `read` recognises.
    pub async fn expect<T>(
        &mut self,
        read: impl FnOnce(v2::client_frame::Body) -> Option<T>,
    ) -> (u32, T) {
        let frame = self.request().await;
        let body = frame.body.expect("a request has a body");
        let read = read(body.clone());
        match read {
            Some(request) => (frame.request_id, request),
            None => panic!("the client sent another request: {body:?}"),
        }
    }

    async fn send(&mut self, frame: ServerFrame) {
        soon(self.tx.send(&frame))
            .await
            .expect("the control stream takes a frame");
    }

    /// Answers a request with OK and its result.
    pub async fn ok(&mut self, request_id: u32, payload: Option<response::Payload>) {
        self.send(
            Response {
                request_id,
                status: None,
                payload,
            }
            .into(),
        )
        .await;
    }

    /// Answers a request with a status.
    pub async fn status(&mut self, request_id: u32, status: Status) {
        self.send(
            Response {
                request_id,
                status: Some(status),
                payload: None,
            }
            .into(),
        )
        .await;
    }

    /// Answers a request with a status code and nothing else.
    pub async fn refuse(&mut self, request_id: u32, code: StatusCode) {
        self.status(
            request_id,
            Status {
                code: code as i32,
                ..Status::default()
            },
        )
        .await;
    }

    /// Pushes an event with the next sequence number.
    pub async fn event(&mut self, body: event::Body) {
        self.seq += 1;
        self.event_at(self.seq, body).await;
    }

    /// Pushes an event with a sequence number of the test's choice.
    pub async fn event_at(&mut self, seq: u64, body: event::Body) {
        self.send(
            Event {
                seq,
                body: Some(body),
            }
            .into(),
        )
        .await;
    }

    /// The next bulk stream the client opens, with its request read.
    pub async fn bulk(&mut self) -> BulkStream {
        let incoming = soon(self.connection.accept_stream())
            .await
            .expect("the connection is good");
        let (stream_type, send, recv) = soon(incoming.accept())
            .await
            .expect("the stream has a type");
        assert_eq!(stream_type, StreamType::Bulk);
        let mut reader = FrameReader::<ClientFrame>::new(recv, FrameCodec::BULK);
        let request = soon(reader.next())
            .await
            .expect("the bulk stream is good")
            .expect("the client sends its request");
        BulkStream {
            request,
            writer: FrameWriter::new(send, FrameCodec::BULK),
        }
    }

    /// Reads the client's control stream to its end, and says whether the
    /// client finished it (a leave) rather than the stream failing.
    /// Requests on the way are not answered.
    pub async fn control_ended(&mut self) -> bool {
        loop {
            match soon(self.rx.next()).await {
                Ok(Some(_)) => {}
                Ok(None) => return true,
                Err(_) => return false,
            }
        }
    }

    /// Closes the connection with a close code.
    pub fn close(&self, code: CloseCode) {
        self.connection.close(code);
    }

    /// Waits until the client has closed the connection, and says how.
    pub async fn closed(&self) -> parties_transport::ConnectionLost {
        soon(self.connection.closed()).await
    }
}

/// A bulk stream on the server, after its request.
pub struct BulkStream {
    pub request: ClientFrame,
    writer: FrameWriter<Response>,
}

impl BulkStream {
    /// Writes frames of the result.
    pub async fn send(&mut self, frames: &[Response]) {
        for frame in frames {
            soon(self.writer.send(frame))
                .await
                .expect("the bulk stream takes a frame");
        }
    }

    /// Ends the result.
    pub fn finish(mut self) {
        self.writer
            .stream_mut()
            .finish()
            .expect("the bulk stream ends once");
    }
}

/// The user's side: an engine with an identity, a database in memory and a
/// keystore in memory.
pub struct Client {
    pub engine: Engine,
}

/// A reconnect policy with waits short enough for a test and no flap
/// guard in the way.
pub fn quick_reconnect() -> ReconnectPolicy {
    ReconnectPolicy {
        first_delay: Duration::from_millis(20),
        backoff_base: Duration::from_millis(20),
        max_delay: Duration::from_millis(200),
        flap_window: Duration::ZERO,
        max_flaps: 4,
        rate_limited_delay: Duration::from_millis(100),
    }
}

pub fn config() -> EngineConfig {
    EngineConfig {
        transport: ClientConfig {
            handshake_timeout: Duration::from_secs(5),
            ..ClientConfig::default()
        },
        reconnect: quick_reconnect(),
        ..EngineConfig::default()
    }
}

impl Client {
    /// A client whose identity depends only on `seed`.
    pub fn new(seed: u8) -> Self {
        Self::with_config(seed, config())
    }

    pub fn with_config(seed: u8, config: EngineConfig) -> Self {
        Self::build(seed, config, None, None, None)
    }

    /// A client with a video host of the test's: other sources than the
    /// test patterns, or a capture of the sound of a share.
    pub fn with_video(seed: u8, video: VideoHost) -> Self {
        Self::build(seed, config(), None, None, Some(video))
    }

    /// A client with synthetic audio devices: the test keeps a clone of
    /// `audio` to feed the microphone and to read what was played.
    pub fn with_audio(seed: u8, config: EngineConfig, audio: VirtualBackend) -> Self {
        Self::build(seed, config, Some(audio), None, None)
    }

    /// A client with synthetic audio devices whose database holds audio
    /// settings from an earlier run.
    pub fn with_saved_audio(seed: u8, audio: VirtualBackend, saved: &VoiceSettings) -> Self {
        Self::build(seed, config(), Some(audio), Some(saved), None)
    }

    /// A client with synthetic audio devices and a video host of the
    /// test's: one that shares a screen with its sound, or plays the
    /// sound of a stream it watches.
    pub fn with_audio_and_video(seed: u8, audio: VirtualBackend, video: VideoHost) -> Self {
        Self::build(seed, config(), Some(audio), None, Some(video))
    }

    fn build(
        seed: u8,
        config: EngineConfig,
        audio: Option<VirtualBackend>,
        saved: Option<&VoiceSettings>,
        video: Option<VideoHost>,
    ) -> Self {
        let keystore = Arc::new(MemoryKeystore::new());
        let mut store = Store::open_in_memory().expect("a database in memory");
        if let Some(saved) = saved {
            store
                .set_voice_settings(saved)
                .expect("the settings are stored");
        }
        let phrase = PhraseV2::from_entropy(&[seed; 16]).expect("a phrase");
        let secret = IdentitySecret::from_phrase(phrase);
        store
            .add_key(
                &*keystore,
                NewKey::Device {
                    secret: &secret,
                    label: "This device",
                },
                Timestamp::from_unix_millis(1_760_000_000_000),
            )
            .expect("the identity is stored");
        let keystore: Arc<dyn Keystore> = keystore;
        let mut platform = HeadlessPlatform::new(
            keystore,
            ClientInfo {
                name: "parties-core tests".to_owned(),
                version: "0".to_owned(),
                platform: "test".to_owned(),
            },
        );
        if let Some(audio) = audio {
            platform = platform.with_audio(audio);
        }
        if let Some(video) = video {
            platform = platform.with_video(video);
        }
        let engine =
            Engine::with_config(Arc::new(platform), store, config).expect("inside a runtime");
        Self { engine }
    }

    /// Connects through a join link: the key is vouched for, nobody is
    /// asked.
    pub async fn join(&self, server: &TestServer) -> SessionId {
        self.join_link(&server.link(None)).await
    }

    /// Connects through `link`.
    pub async fn join_link(&self, link: &JoinLink) -> SessionId {
        match soon(self.engine.connect(ServerRef::link(link).expect("a link")))
            .await
            .expect("the server admits the session")
        {
            Connect::Connected(session) => session,
            Connect::TrustNeeded(_) => panic!("a link vouches for the key"),
        }
    }

    pub fn reader(&self, session: SessionId) -> SessionReader {
        self.engine
            .state()
            .session(session)
            .expect("the session exists")
    }

    pub fn state(&self, session: SessionId) -> Arc<SessionState> {
        self.reader(session).snapshot()
    }

    /// Runs `read` on the client database.
    pub async fn store<R: Send + 'static>(
        &self,
        read: impl FnOnce(&mut Store) -> R + Send + 'static,
    ) -> R {
        soon(self.engine.with_store(read))
            .await
            .expect("the runtime is running")
    }
}

/// The changes of the next batch.
pub async fn next_changes(changes: &mut ChangeStream) -> Vec<Change> {
    match soon(changes.next()).await {
        Some(Update::Batch(batch)) => batch.changes.to_vec(),
        other => panic!("a batch of changes was expected, not {other:?}"),
    }
}

/// Waits until the state of a session satisfies `wanted`.
pub async fn wait_for(
    reader: &mut SessionReader,
    wanted: impl FnMut(&SessionState) -> bool,
) -> Arc<SessionState> {
    soon(reader.wait_for(wanted))
        .await
        .expect("the session is alive")
}
