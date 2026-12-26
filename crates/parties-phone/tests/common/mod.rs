//! A client without its window against a real server in this process.

use std::net::Ipv4Addr;
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use parties_core::audio::AudioHost;
use parties_core::video::VideoHost;
use parties_identity::{Host, JoinCode, JoinLink, SigningKey};
use parties_phone::call_watch::CallDisplay;
use parties_phone::client::{Application, Client, Displays, Services};
use parties_phone::notices::{Notice, NoticeDisplay};
use parties_phone::screen::{Screen, ScreenDisplay};
use parties_phone::secrets::{Secrecy, SecretDisplay};
use parties_server::net::limits::NetLimits;
use parties_server::net::{NetConfig, Server, server_transport, wall_clock};
use parties_server::settings::{PublicAddress, WorldConfig};
use parties_server::{Storage, World};
use parties_store::MemoryKeystore;
use parties_transport::CongestionControl;
use parties_ui::Command;
use parties_ui::model::{Onboarding, ShellState};
use tokio::runtime::Runtime;

/// The longest a step may take: far above what loopback needs.
pub const STEP: Duration = Duration::from_secs(20);

/// An application whose system waits for its end as long as Android does.
const APPLICATION: Application = Application {
    version: "0.0.0",
    stop: Duration::from_millis(2_500),
    runtime_shutdown: Duration::from_millis(500),
};

/// A phone whose screen is never told anything: nobody shares here.
struct NoStream;

impl ScreenDisplay for NoStream {
    fn set(&self, screen: Screen) {
        panic!("nobody watches a stream: {screen:?}");
    }
}

/// A phone that shows no notifications and lets pictures be taken.
struct Heedless;

impl NoticeDisplay for Heedless {
    fn show(&self, _notice: &Notice) {}

    fn clear(&self) {}
}

impl SecretDisplay for Heedless {
    fn keep(&self, _secrecy: Secrecy) {}
}

/// A new server on the loopback interface with the key of `seed`, and the join
/// code of its owner.
pub fn server(runtime: &Runtime, dir: &Path, seed: u8) -> (Server, String) {
    let (server, code) = started(runtime, dir, seed, 0);
    let link = JoinLink::new(
        Host::parse("127.0.0.1").expect("a host"),
        server.local_addrs()[0].port(),
        Some(code.expect("a new server has a join code")),
        SigningKey::from_seed(&[seed; 32]).public_key(),
    )
    .expect("a join code");
    (server, link.to_uri().as_str().to_owned())
}

/// The server of `dir` on `port`, 0 for one that is free; and the code of its
/// owner while it has none.
pub fn started(runtime: &Runtime, dir: &Path, seed: u8, port: u16) -> (Server, Option<JoinCode>) {
    let _entered = runtime.enter();
    let key = Arc::new(SigningKey::from_seed(&[seed; 32]));
    let mut storage = Storage::open(&dir.join("parties.db")).expect("the database opens");
    storage.migrate().expect("the database migrates");
    let mut config = WorldConfig::new(key.public_key());
    // What a join code of the party leads to.
    config.public_address = Some(PublicAddress {
        host: Host::parse("127.0.0.1").expect("a host"),
        port: None,
    });
    let mut world = World::open(storage, config, wall_clock()).expect("the world opens");
    let (code, _) = world.issue_owner_code(wall_clock());
    let server = Server::start(
        world,
        Arc::clone(&key),
        NetConfig {
            listen: vec![(Ipv4Addr::LOCALHOST, port).into()],
            transport: server_transport(CongestionControl::default()),
            limits: NetLimits::default(),
            files_dir: dir.join("files"),
            uploads_dir: dir.join("tmp"),
            owner_code_file: None,
        },
    )
    .expect("the server starts");
    (server, code.ok())
}

#[track_caller]
pub fn shows(client: &Client, what: &str, wanted: impl Fn(&ShellState) -> bool) -> ShellState {
    let deadline = Instant::now() + STEP;
    loop {
        let state = client.model().snapshot();
        if wanted(&state) {
            return state;
        }
        assert!(Instant::now() < deadline, "the window never showed {what}");
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// A client with a new identity, signed in to the server of `link`.
pub fn signed_in(
    data: &Path,
    call: Arc<dyn CallDisplay>,
    services: Services,
    link: &str,
) -> Client {
    let client = new_client(data, heedless(call), services);
    create_identity(&client);
    join(&client, link);
    client
}

/// Displays that show nothing but the call.
pub fn heedless(call: Arc<dyn CallDisplay>) -> Displays {
    Displays {
        call,
        screen: Some(Arc::new(NoStream)),
        notices: Some(Arc::new(Heedless)),
        secrets: Some(Arc::new(Heedless)),
    }
}

/// A client on the empty directory `data`, which asks for an identity.
pub fn new_client(data: &Path, displays: Displays, services: Services) -> Client {
    let keystore = Arc::new(MemoryKeystore::new());
    let (sound, video) = (Arc::new(AudioHost::silent), VideoHost::synthetic());
    Client::start(
        APPLICATION,
        data,
        keystore,
        sound,
        video,
        displays,
        services,
    )
    .expect("the client starts")
}

/// Goes through the first start.
pub fn create_identity(client: &Client) {
    let model = client.model();
    model.onboarding_name_signal().set("Mila".to_owned());
    model.dispatch(Command::CreateIdentity);
    shows(client, "the recovery phrase", |state| {
        matches!(state.onboarding, Some(Onboarding::Backup(_)))
    });
    model.dispatch(Command::SetPhraseWritten(true));
    model.dispatch(Command::FinishBackup);
    shows(client, "Home", |state| state.onboarding.is_none());
}

/// Joins the party of `link` and brings it to the front: what the window
/// shows then.
pub fn join(client: &Client, link: &str) -> ShellState {
    let model = client.model();
    let before = model.snapshot().switcher.view;
    model.dispatch(Command::JoinWithCode);
    model.join_code_dialog_signal().set(link.to_owned());
    model.dispatch(Command::ContinueJoin);
    shows(client, "the voice rooms of the party", |state| {
        state.switcher.view != before && !state.voice_rooms.is_empty()
    })
}

pub fn tempdir() -> tempfile::TempDir {
    tempfile::tempdir().expect("a directory")
}
