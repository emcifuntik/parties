//! A scripted server, and a live core connected to a view model.
//!
//! The server is a copy of `crates/parties-core/tests/support/mod.rs`: the
//! transport's server endpoint and handshake with a script in place of a
//! world. It admits a session with the snapshot the test gave it, and hands
//! the test a [`Peer`] for every admitted session. Through the peer the
//! test reads the client's requests, answers them, pushes events and closes
//! the connection with a close code of its choice.
//!
//! [`room::RoomServer`] is the other server of the engine's tests, copied
//! as well: it keeps voice rooms, answers by itself and forwards audio.
//! [`sound`] makes tones for a virtual microphone. [`video`] has what the
//! tests of video share: clients on small test patterns, two of them in a
//! room of the real server, and the reading of what a window is about to
//! draw. [`real::RealServer`],
//! copied too, is the real server in process: its world carries out every
//! request, which is what the tests of the chat, of files, of pictures and
//! of the ownership claim run against. [`query::QueryPeer`], copied as
//! well, is a socket that is asked the server query and answers it the way
//! a test tells it.
//!
//! The client is a [`Live`]: an engine with a database and a keystore in
//! memory, behind a `LiveCore`. A test drives it through
//! `ShellModel::dispatch` and reads `ShellModel::snapshot`.
//!
//! Both ends run in one process over the loopback interface, on ports the
//! operating system picks. Every wait is bounded by [`soon`], so a defect
//! fails a test instead of hanging it.

// Every test binary uses a different part of this module.
#![allow(dead_code)]

pub mod query;
pub mod real;
pub mod room;
pub mod sound;
pub mod video;

use core::future::Future;
use core::net::SocketAddr;
use core::time::Duration;
use std::sync::{Arc, Mutex};

use parties_audio::device::virtual_device::VirtualBackend;
use parties_core::{
    Engine, EngineConfig, HeadlessPlatform, PlatformServices, ReconnectPolicy, StateReader,
    VideoHost,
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
use parties_store::{
    IdentitySecret, Keystore, MemoryKeystore, NewKey, PartyAddress, Store, Timestamp,
};
use parties_transport::handshake::client::ClientInfo;
use parties_transport::handshake::server::{Admission, AdmissionRequest, ServerInfo};
use parties_transport::{
    ClientConfig, Connection, FrameReader, FrameWriter, ReadyFrames, Refusal, ServerConfig,
    ServerEndpoint, ServerIdentity,
};
use parties_ui::live::{LiveCore, LiveOptions};
use parties_ui::model::ShellState;
use parties_ui::{Command, ShellModel};
use tokio::sync::mpsc;
use tokio::task::JoinHandle;

/// The longest any step of a test may take. Far above what loopback needs,
/// so that a slow machine does not fail a test, and far below forever.
///
/// A minute: the tests of a file run side by side, each with a server, an
/// engine and a runtime of four threads, and a build may run next to
/// them. A step that takes 50 ms alone was seen to take more than ten
/// seconds then, and nothing a test asserts is about how long a step
/// took: this only bounds a wait for something that has to happen.
pub const STEP: Duration = Duration::from_secs(60);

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
    /// [`Peer::microphone_requests`], and the next request is returned. A
    /// session without that track listens and does not send.
    ///
    /// The window also says by itself how far the user has read the chat
    /// on show (`AckRead`) and that they type (`Typing`). Neither is a
    /// test's script either: both are dropped, unanswered.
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
                Some(v2::client_frame::Body::AckRead(_) | v2::client_frame::Body::Typing(_)) => {}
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

    /// The next bulk stream the client opens, whatever it asks for, with
    /// its request read.
    pub async fn any_bulk(&mut self) -> BulkStream {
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

    /// The next bulk stream the client opens that a test's script is
    /// about, with its request read.
    ///
    /// The window opens the chat of the channel it shows by itself, which
    /// fetches a page of its history. That request is nobody's script: it
    /// is answered here with a channel that has no messages, and the next
    /// stream is returned. A script that never looks at a bulk stream
    /// leaves the page unanswered, and the chat stays empty. A test about
    /// the history takes its streams with [`Peer::any_bulk`].
    pub async fn bulk(&mut self) -> BulkStream {
        loop {
            let stream = self.any_bulk().await;
            if !matches!(
                stream.request.body,
                Some(v2::client_frame::Body::FetchHistory(_))
            ) {
                return stream;
            }
            stream.history(Vec::new(), true).await;
        }
    }

    /// Closes the connection with a close code.
    pub fn close(&self, code: CloseCode) {
        self.connection.close(code);
    }

    /// Closes the connection as the server does after an event it must
    /// deliver (a removal): the control stream is finished and
    /// acknowledged first, so the client has read everything sent on it.
    pub async fn close_after_delivery(mut self, code: CloseCode) {
        let stream = self.tx.stream_mut();
        stream.finish().expect("the control stream is open");
        soon(stream.acknowledged())
            .await
            .expect("the client reads the control stream");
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

    /// Answers a fetch of history with a page: `messages`, oldest first,
    /// which reach the newest message of the channel, and `reached_start`
    /// when nothing is older.
    pub async fn history(mut self, messages: Vec<v2::Message>, reached_start: bool) {
        let page = Response {
            request_id: self.request.request_id,
            status: None,
            payload: Some(response::Payload::FetchHistory(v2::HistoryPage {
                messages,
                reached_start,
                reached_end: true,
            })),
        };
        self.send(&[page]).await;
        self.finish();
    }

    /// Ends the result.
    pub fn finish(mut self) {
        self.writer
            .stream_mut()
            .finish()
            .expect("the bulk stream ends once");
    }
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

/// The words of the recovery phrase of the identity that depends on `seed`.
pub fn phrase_of(seed: u8) -> String {
    PhraseV2::from_entropy(&[seed; 16])
        .expect("a phrase")
        .expose()
        .as_str()
        .to_owned()
}

/// The user's side: a live core over an engine with a database in memory
/// and a keystore in memory.
pub struct Live {
    pub core: LiveCore,
    pub model: ShellModel,
    /// The engine's own state, read past the window: what a test compares
    /// the window against, such as the statistics of the video.
    pub reader: StateReader,
}

/// What a [`Live`] starts with.
pub struct Setup {
    /// The seed of the identity; `None` for a client on its first run.
    pub identity: Option<u8>,
    /// The display name on record.
    pub name: &'static str,
    /// Changes the database before the core starts.
    pub prepare: Box<dyn FnOnce(&mut Store) + Send>,
    pub options: LiveOptions,
    pub config: EngineConfig,
    /// Synthetic audio devices: the test keeps a clone to feed the
    /// microphone and to change the lists. Without them the client has a
    /// microphone that hears nothing and speakers nobody listens to.
    pub audio: Option<VirtualBackend>,
    /// The video host: other test patterns than the engine's own. Without
    /// it the client has the engine's default, which is test patterns and
    /// the software codecs too. No test opens a screen, a camera or a
    /// graphics card.
    pub video: Option<VideoHost>,
}

impl Default for Setup {
    fn default() -> Self {
        Self {
            identity: Some(9),
            name: "Mila",
            prepare: Box::new(|_| {}),
            options: LiveOptions::default(),
            config: config(),
            audio: None,
            video: None,
        }
    }
}

impl Live {
    /// A client with an identity and the display name "Mila".
    pub async fn start() -> Self {
        Self::with(Setup::default()).await
    }

    pub async fn with(setup: Setup) -> Self {
        let keystore = Arc::new(MemoryKeystore::new());
        let mut store = Store::open_in_memory().expect("a database in memory");
        if let Some(seed) = setup.identity {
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
            let mut account = store.account_settings().expect("the settings");
            account.display_name = setup.name.to_owned();
            store.set_account_settings(&account).expect("a name");
        }
        (setup.prepare)(&mut store);
        let keystore: Arc<dyn Keystore> = keystore;
        let mut headless = HeadlessPlatform::new(
            keystore,
            ClientInfo {
                name: "parties-ui tests".to_owned(),
                version: "0".to_owned(),
                platform: "test".to_owned(),
            },
        );
        if let Some(audio) = setup.audio {
            headless = headless.with_audio(audio);
        }
        if let Some(video) = setup.video {
            headless = headless.with_video(video);
        }
        let platform: Arc<dyn PlatformServices> = Arc::new(headless);
        let engine = Engine::with_config(Arc::clone(&platform), store, setup.config)
            .expect("inside a runtime");
        let reader = engine.state();
        let core = LiveCore::start(engine, platform, setup.options)
            .await
            .expect("the database is readable");
        let model = core.model();
        Self {
            core,
            model,
            reader,
        }
    }

    pub fn dispatch(&self, command: Command) {
        self.model.dispatch(command);
    }

    pub fn state(&self) -> ShellState {
        self.model.snapshot()
    }

    /// Waits until the window's state satisfies `wanted`, and returns it.
    pub async fn until(&self, what: &str, wanted: impl Fn(&ShellState) -> bool) -> ShellState {
        let deadline = tokio::time::Instant::now() + STEP;
        loop {
            let state = self.model.snapshot();
            if wanted(&state) {
                return state;
            }
            assert!(
                tokio::time::Instant::now() < deadline,
                "the window never showed: {what}; it shows the view {:?}, the join dialog \
                 {:?}, the trust dialog {:?}, the prompt {:?} and the notices {:?}",
                state.switcher.view,
                state.join,
                state.trust,
                state.prompt,
                state.toasts
            );
            tokio::time::sleep(POLL).await;
        }
    }

    /// Waits until every effect the commands so far asked for has run.
    pub async fn settled(&self) {
        let deadline = tokio::time::Instant::now() + STEP;
        while !self.core.is_idle() {
            assert!(
                tokio::time::Instant::now() < deadline,
                "the effects never finished"
            );
            tokio::time::sleep(POLL).await;
        }
    }

    /// Runs `read` on the client database.
    pub async fn store<R: Send + 'static>(
        &self,
        read: impl FnOnce(&mut Store) -> R + Send + 'static,
    ) -> R {
        soon(self.core.with_store(read))
            .await
            .expect("the core is running")
    }

    /// Joins `server` through a join link pasted into the join dialog, and
    /// waits until the window is on the party.
    pub async fn join(&self, server: &TestServer) -> ShellState {
        self.join_link(&server.link(None)).await
    }

    /// Joins the party of `link`, pasted into the join dialog, and waits
    /// until the window is on it.
    pub async fn join_link(&self, link: &JoinLink) -> ShellState {
        self.dispatch(Command::JoinWithCode);
        self.model
            .join_code_dialog_signal()
            .set(link.to_uri().as_str().to_owned());
        self.dispatch(Command::ContinueJoin);
        self.until("the party it joined", |state| {
            matches!(state.switcher.view, parties_ui::model::View::Party(_))
                && !state.party.name.is_empty()
        })
        .await
    }
}

/// How often a test looks at the window again while it waits.
pub const POLL: Duration = Duration::from_millis(5);
