//! What the wiring tests share: a real server in this process, a second
//! member on the wire, a shell on fakes, and bounded waits.
//!
//! The server is `parties_server::net::Server` over a database in a
//! temporary directory, on a port the system picks, as
//! `crates/parties-server/tests/wire` starts it. Its first member (the
//! owner) signs in with the transport's own client and the first join code
//! of the server; the client under test joins with a join code the owner
//! creates.
//!
//! Every wait is bounded ([`STEP`]), so a defect fails a test instead of
//! hanging it.

// Every test binary uses a different part of this module.
#![allow(dead_code)]

pub mod releases;
pub mod scripted;

use core::future::Future;
use core::net::SocketAddr;
use core::time::Duration;
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};

use parties_core::{EngineConfig, QueryPolicy, ReconnectPolicy};
use parties_desktop::paths::DataDir;
use parties_desktop::platform::{AudioChoice, KeystoreChoice, VideoChoice};
use parties_desktop::policy::Start;
use parties_desktop::services::fake::Fakes;
use parties_desktop::shell::{Setup, Shell};
use parties_identity::{Host, JoinCode, JoinLink, SigningKey};
use parties_proto::v2::{self, client_frame::Body, response::Payload, server_frame::Kind};
use parties_server::net::limits::NetLimits;
use parties_server::net::{NetConfig, Server, server_transport, wall_clock};
use parties_server::settings::{PublicAddress, WorldConfig};
use parties_server::{Storage, World};
use parties_transport::handshake::client::{
    Authentication, ClientInfo, JoinCredential, Login, ServerCheck,
};
use parties_transport::{ClientConfig, ClientEndpoint, ClientSession, ServerTrust};
use parties_ui::model::{Onboarding, PartyId, ShellState, View};
use parties_ui::{Command, ShellModel};

/// The longest any step of a test may take. Far above what loopback needs,
/// so that a slow machine does not fail a test, and far below forever.
pub const STEP: Duration = Duration::from_secs(20);

/// How often a test looks again while it waits.
pub const POLL: Duration = Duration::from_millis(5);

/// Awaits `future`, and fails the test when it does not finish in time.
pub async fn soon<T>(future: impl Future<Output = T>) -> T {
    tokio::time::timeout(STEP, future)
        .await
        .expect("the step finishes in time")
}

/// Waits until `wanted` holds.
pub async fn until(what: &str, wanted: impl Fn() -> bool) {
    let deadline = tokio::time::Instant::now() + STEP;
    while !wanted() {
        assert!(
            tokio::time::Instant::now() < deadline,
            "it never happened: {what}"
        );
        tokio::time::sleep(POLL).await;
    }
}

/// Waits until the window's state satisfies `wanted`, and returns it.
pub async fn shows(
    model: &ShellModel,
    what: &str,
    wanted: impl Fn(&ShellState) -> bool,
) -> ShellState {
    let deadline = tokio::time::Instant::now() + STEP;
    loop {
        let state = model.snapshot();
        if wanted(&state) {
            return state;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "the window never showed: {what}"
        );
        tokio::time::sleep(POLL).await;
    }
}

/// Goes through the first start: a new identity, whose phrase was written down.
pub async fn make_identity(shell: &Shell) {
    let model = shell.model();
    model.onboarding_name_signal().set("Mila".to_owned());
    model.dispatch(Command::CreateIdentity);
    shows(&model, "the recovery phrase", |state| {
        matches!(state.onboarding, Some(Onboarding::Backup(_)))
    })
    .await;
    model.dispatch(Command::SetPhraseWritten(true));
    model.dispatch(Command::FinishBackup);
}

/// Joins the party of `code` through the join dialog, and returns its id
/// once it is in front.
pub async fn join_party(shell: &Shell, code: String) -> PartyId {
    let model = shell.model();
    let before = model.snapshot().switcher.view;
    model.dispatch(Command::JoinWithCode);
    model.join_code_dialog_signal().set(code);
    model.dispatch(Command::ContinueJoin);
    let state = shows(&model, "the party", |state| {
        // A party is in the list a moment before it comes to the front.
        matches!(state.switcher.view, View::Party(_))
            && state.switcher.view != before
            && !state.voice_rooms.is_empty()
    })
    .await;
    let View::Party(party) = state.switcher.view else {
        unreachable!();
    };
    party
}

/// Waits until every effect the commands so far asked for has run.
pub async fn settled(shell: &Shell) {
    let core = shell.core().expect("the shell is running");
    until("the effects finish", || core.is_idle()).await;
}

/// The log of this test binary: every event of every crate, at the most
/// verbose level. Set up once. It lives in the build directory's folder
/// for tests, under the name of the test binary, and the one of the run
/// before is removed first: nothing is left in the user's folders.
pub fn log_dir() -> &'static Path {
    static DIR: OnceLock<PathBuf> = OnceLock::new();
    DIR.get_or_init(|| {
        let binary = std::env::current_exe()
            .ok()
            .and_then(|path| {
                path.file_stem()
                    .map(|stem| stem.to_string_lossy().into_owned())
            })
            .unwrap_or_else(|| "tests".to_owned());
        let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("log-{binary}"));
        let _ = std::fs::remove_dir_all(&dir);
        parties_desktop::logging::init(&dir, tracing::Level::TRACE)
            .expect("the log of the test binary");
        dir
    })
}

/// Everything the log files of [`log_dir`] hold.
pub fn log_text() -> Vec<u8> {
    let mut text = Vec::new();
    for entry in std::fs::read_dir(log_dir()).expect("the log folder") {
        let path = entry.expect("an entry").path();
        text.extend(std::fs::read(path).expect("a readable log file"));
    }
    text
}

/// How often a saved party is asked how it is in these tests. The server
/// answers one address twice a second, so not more often than that.
pub const QUERY_PERIOD: Duration = Duration::from_millis(700);

/// How long a server query waits for its answer in these tests.
pub const QUERY_TIMEOUT: Duration = Duration::from_millis(400);

/// How long the answer to a server query is held in these tests.
pub const QUERY_LIFETIME: Duration = Duration::from_millis(2100);

/// A reconnect policy and the times of the server query, with waits short
/// enough for a test.
fn quick_engine() -> EngineConfig {
    EngineConfig {
        transport: ClientConfig {
            handshake_timeout: Duration::from_secs(5),
            ..ClientConfig::default()
        },
        reconnect: ReconnectPolicy {
            first_delay: Duration::from_millis(20),
            backoff_base: Duration::from_millis(20),
            max_delay: Duration::from_millis(200),
            flap_window: Duration::ZERO,
            max_flaps: 4,
            rate_limited_delay: Duration::from_millis(100),
        },
        queries: QueryPolicy {
            period: QUERY_PERIOD,
            backoff_max: 4 * QUERY_PERIOD,
            timeout: QUERY_TIMEOUT,
            answer_lifetime: QUERY_LIFETIME,
            silence_lifetime: 4 * QUERY_PERIOD + QUERY_LIFETIME,
            ..QueryPolicy::DEFAULT
        },
        ..EngineConfig::default()
    }
}

/// What a trial start is made of: a data directory of its own, keys in a
/// file there, silent audio, and test patterns in place of the screen and
/// the camera. With `may_register` the fake autostart entry
/// and link handler are written, as the installed client writes the real
/// ones.
pub fn setup(data: &Path, may_register: bool) -> Setup {
    Setup {
        data: DataDir::custom(data.to_owned()),
        keystore: KeystoreChoice::File,
        audio: AudioChoice::Silent,
        video: VideoChoice::Synthetic,
        start: Start::default(),
        may_register,
        start_with_system: false,
        updates: None,
        engine: quick_engine(),
    }
}

/// Starts a shell on fakes, in a zone one hour behind UTC.
pub async fn start(setup: Setup, fakes: &Fakes) -> Shell {
    soon(Shell::start(setup, fakes.services(-3600)))
        .await
        .expect("the shell starts")
}

/// A real server on the loopback interface.
pub struct TestServer {
    pub server: Server,
    pub address: SocketAddr,
    pub key: Arc<SigningKey>,
    /// The secret of the first join code of a new server: whoever joins
    /// with it becomes the owner.
    pub claim: JoinCode,
}

impl TestServer {
    /// Starts a new server over the data in `dir`.
    pub fn start(dir: &Path) -> Self {
        Self::start_with_key(dir, 200)
    }

    /// Starts a new server over the data in `dir`, with a key of its own
    /// made from `seed`: two servers of one test are two parties.
    pub fn start_with_key(dir: &Path, seed: u8) -> Self {
        Self::start_at(dir, seed, wall_clock().0)
    }

    /// The same as if at `now_ms` of the wall clock. The ids of what a server makes come from
    /// its clock: two servers of one moment have channels with the same
    /// ids.
    pub fn start_at(dir: &Path, seed: u8, now_ms: u64) -> Self {
        let mut now = wall_clock();
        now.0 = now_ms;
        let key = Arc::new(SigningKey::from_seed(&[seed; 32]));
        let mut storage = Storage::open(&dir.join("parties.db")).expect("the database opens");
        storage.migrate().expect("the database migrates");
        // The address the server puts into its join codes: the loopback
        // interface, at the port it listens on.
        let mut config = WorldConfig::new(key.public_key());
        config.public_address = Some(PublicAddress {
            host: Host::parse("127.0.0.1").expect("a host"),
            port: None,
        });
        let mut world = World::open(storage, config, now).expect("the world opens");
        let (claim, _) = world.issue_owner_code(wall_clock());
        let claim = claim.expect("a new server has a first join code");
        let server = Server::start(
            world,
            Arc::clone(&key),
            NetConfig {
                listen: vec!["127.0.0.1:0".parse().expect("an address")],
                transport: server_transport(parties_transport::CongestionControl::default()),
                limits: NetLimits {
                    auth_backoff_base: Duration::from_millis(1),
                    auth_backoff_max: Duration::from_millis(1),
                    ..NetLimits::default()
                },
                files_dir: dir.join("files"),
                uploads_dir: dir.join("tmp"),
                owner_code_file: None,
            },
        )
        .expect("the server starts");
        let address = server.local_addrs()[0];
        Self {
            server,
            address,
            key,
            claim,
        }
    }

    /// The link that is the other spelling of `code`, a join code this
    /// server made.
    pub fn link(&self, code: &str) -> String {
        let code = JoinLink::read(code).expect("a join code");
        assert_eq!(code.port(), self.address.port());
        assert!(code.key_hash().matches(&self.key.public_key()));
        code.to_uri().as_str().to_owned()
    }

    /// How many server queries reached the server, answered or not.
    pub fn queries(&self) -> u64 {
        let probe = self.server.probe();
        probe.queries_answered + probe.queries_refused + probe.queries_dropped
    }

    pub async fn shutdown(self) {
        soon(self.server.shutdown()).await.expect("stopped");
    }
}

/// A member on the wire, through the transport's own client.
pub struct Wire {
    /// Kept: dropping the endpoint ends the connection.
    pub endpoint: ClientEndpoint,
    pub session: ClientSession,
    next_request: u32,
}

impl Wire {
    /// The owner: signs in with the first join code of the server.
    pub async fn claim(server: &TestServer, seed: u8) -> Self {
        let endpoint = ClientEndpoint::bind(
            "127.0.0.1:0".parse().expect("an address"),
            ClientConfig::default(),
        )
        .expect("a client socket");
        let check = soon(endpoint.connect(
            server.address,
            &ServerTrust::pinned(server.key.public_key()),
        ))
        .await
        .expect("connected");
        let ServerCheck::Trusted(trusted) = check else {
            panic!("the key is pinned");
        };
        let info = ClientInfo {
            name: "parties-desktop tests".to_owned(),
            version: "0".to_owned(),
            platform: "loopback".to_owned(),
        };
        let greeted = soon(trusted.hello(&info)).await.expect("greeted");
        let login = Login {
            display_name: "Owner".to_owned(),
            join: Some(JoinCredential::Code(server.claim.clone())),
            ..Login::default()
        };
        let key = SigningKey::from_seed(&[seed; 32]);
        match soon(greeted.authenticate(&key, &login))
            .await
            .expect("an answer")
        {
            Authentication::Accepted(session) => Self {
                endpoint,
                session: *session,
                next_request: 1,
            },
            Authentication::Refused(refused) => panic!("the code admits: {:?}", refused.refusal),
        }
    }

    /// Sends a request that must succeed, and reads until its response;
    /// events on the way are dropped.
    pub async fn ok(&mut self, body: Body) -> Option<Payload> {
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
            if let Some(Kind::Response(response)) = frame.kind
                && response.request_id == request_id
            {
                assert!(
                    response.status.is_none(),
                    "the request succeeds: {:?}",
                    response.status
                );
                return response.payload;
            }
        }
    }

    /// Reads until an event that `wanted` takes, and returns what it made
    /// of it; responses and other events on the way are dropped.
    pub async fn event<T>(
        &mut self,
        what: &str,
        wanted: impl Fn(&v2::event::Body) -> Option<T>,
    ) -> T {
        let deadline = tokio::time::Instant::now() + STEP;
        loop {
            let frame = tokio::time::timeout_at(deadline, self.session.control_rx.next())
                .await
                .unwrap_or_else(|_| panic!("the event never came: {what}"))
                .expect("a frame")
                .expect("the stream is open");
            if let Some(Kind::Event(event)) = frame.kind
                && let Some(found) = event.body.as_ref().and_then(&wanted)
            {
                return found;
            }
        }
    }

    /// Creates a join code.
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

    /// The id of the voice channel of a new server.
    pub fn voice_room(&self) -> u64 {
        self.session
            .ready
            .channels
            .iter()
            .find(|channel| channel.kind == v2::ChannelKind::Voice as i32)
            .expect("a new server has a voice room")
            .id
    }
}
