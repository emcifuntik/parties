//! What the shells share, on a client without a window: a live core over an
//! engine with a database and a keystore in memory, on silent devices, and
//! a real server in this process.

use std::future::Future;
use std::net::Ipv4Addr;
use std::ops::ControlFlow;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use parties_core::{Engine, HeadlessPlatform, PlatformServices, StateReader};
use parties_identity::{Host, JoinLink, SigningKey};
use parties_server::net::limits::NetLimits;
use parties_server::net::{NetConfig, Server, server_transport, wall_clock};
use parties_server::settings::WorldConfig;
use parties_server::{Storage, World};
use parties_shell::facts::Happening;
use parties_shell::follow;
use parties_shell::links::OutsideLink;
use parties_store::{MemoryKeystore, Store};
use parties_transport::CongestionControl;
use parties_transport::handshake::client::ClientInfo;
use parties_ui::Command;
use parties_ui::live::{LiveCore, LiveOptions};
use parties_ui::model::{JoinServer, Onboarding, ShellState};
use tokio::sync::mpsc;

/// The longest a step may take: far above what loopback needs.
const STEP: Duration = Duration::from_secs(20);

async fn soon<T>(what: &str, future: impl Future<Output = T>) -> T {
    match tokio::time::timeout(STEP, future).await {
        Ok(done) => done,
        Err(_) => panic!("it never happened: {what}"),
    }
}

async fn shows(core: &LiveCore, what: &str, wanted: impl Fn(&ShellState) -> bool) -> ShellState {
    let model = core.model();
    soon(what, async {
        loop {
            let state = model.snapshot();
            if wanted(&state) {
                return state;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
}

/// A client on its first run.
async fn client() -> (LiveCore, StateReader) {
    let platform: Arc<dyn PlatformServices> = Arc::new(HeadlessPlatform::new(
        Arc::new(MemoryKeystore::new()),
        ClientInfo {
            name: "parties-shell tests".to_owned(),
            version: "0".to_owned(),
            platform: "loopback".to_owned(),
        },
    ));
    let store = Store::open_in_memory().expect("a database in memory");
    let engine = Engine::new(Arc::clone(&platform), store).expect("the engine starts");
    let state = engine.state();
    let core = LiveCore::start(engine, platform, LiveOptions::default())
        .await
        .expect("the window is fed");
    (core, state)
}

/// Goes through the first run.
async fn make_identity(core: &LiveCore) {
    let model = core.model();
    model.onboarding_name_signal().set("Mila".to_owned());
    model.dispatch(Command::CreateIdentity);
    shows(core, "the recovery phrase", |state| {
        matches!(state.onboarding, Some(Onboarding::Backup(_)))
    })
    .await;
    model.dispatch(Command::SetPhraseWritten(true));
    model.dispatch(Command::FinishBackup);
    shows(core, "Home", |state| state.onboarding.is_none()).await;
}

/// A link to the party on `port` of this machine, whose key is made from
/// `seed`.
fn link(port: u16, seed: u8, code: Option<parties_identity::JoinCode>) -> String {
    let key = SigningKey::from_seed(&[seed; 32]).public_key();
    let host = Host::parse("127.0.0.1").expect("a host");
    let link = JoinLink::new(host, port, code, key).expect("a join link");
    link.to_uri().as_str().to_owned()
}

/// A new server, and the link its owner joins with.
fn server(dir: &Path) -> (Server, String) {
    const SEED: u8 = 200;
    let key = Arc::new(SigningKey::from_seed(&[SEED; 32]));
    let mut storage = Storage::open(&dir.join("parties.db")).expect("the database opens");
    storage.migrate().expect("the database migrates");
    let config = WorldConfig::new(key.public_key());
    let mut world = World::open(storage, config, wall_clock()).expect("the world opens");
    let (code, _) = world.issue_owner_code(wall_clock());
    let code = code.expect("a new server has a join code");
    let config = NetConfig {
        listen: vec![(Ipv4Addr::LOCALHOST, 0).into()],
        transport: server_transport(CongestionControl::default()),
        limits: NetLimits::default(),
        files_dir: dir.join("files"),
        uploads_dir: dir.join("tmp"),
        owner_code_file: None,
    };
    let server = Server::start(world, key, config).expect("the server starts");
    let link = link(server.local_addrs()[0].port(), SEED, Some(code));
    (server, link)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_link_waits_for_the_end_of_the_first_run() {
    let (core, _) = client().await;
    let model = core.model();
    let outside = OutsideLink::default();
    outside.open(&core);
    assert!(!outside.waits());

    let newest = link(7801, 2, None);
    outside.arrived(link(7800, 1, None));
    outside.arrived(newest.clone());
    outside.open(&core);
    assert!(outside.waits());
    assert!(model.snapshot().join.is_none(), "no dialog in a first run");

    make_identity(&core).await;
    assert!(model.snapshot().join.is_none(), "the shell opens it");
    outside.open(&core);
    assert!(!outside.waits());
    assert_eq!(model.join_code_dialog_signal().get_untracked(), newest);
    // The host is its author's choice: it is not asked anything.
    shows(&core, "that nobody was asked", |state| {
        let dialog = state.join.as_ref();
        dialog.is_some_and(|dialog| dialog.server == JoinServer::NotAsked)
    })
    .await;

    // It is opened once.
    model.dispatch(Command::CancelJoin);
    outside.open(&core);
    assert!(model.snapshot().join.is_none());
    core.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_shell_is_told_what_happens_until_it_is_gone() {
    let data = tempfile::tempdir().expect("a directory");
    let (server, link) = server(data.path());
    let (core, state) = client().await;
    let model = core.model();
    make_identity(&core).await;

    let gone = Arc::new(AtomicBool::new(false));
    let (tell, mut told) = mpsc::unbounded_channel();
    let task = tokio::spawn(follow(state, || None, {
        let gone = Arc::clone(&gone);
        move |happenings: &[Happening]| {
            if gone.load(Ordering::Acquire) {
                return ControlFlow::Break(());
            }
            for happening in happenings {
                tell.send(happening.clone()).expect("the test listens");
            }
            ControlFlow::Continue(())
        }
    }));
    let mut next = async |what| soon(what, told.recv()).await.expect("the task runs");

    model.dispatch(Command::JoinWithCode);
    model.join_code_dialog_signal().set(link);
    model.dispatch(Command::ContinueJoin);
    assert_eq!(next("the sign-in").await, Happening::Connected);
    let state = shows(&core, "the voice rooms", |state| {
        !state.voice_rooms.is_empty()
    })
    .await;
    model.dispatch(Command::JoinRoom(state.voice_rooms[0].id));
    assert_eq!(next("the room").await, Happening::JoinedRoom);
    model.dispatch(Command::ToggleMute);
    assert_eq!(next("the mute").await, Happening::Muted(true));
    soon("the end of the server", server.shutdown())
        .await
        .expect("it stops");
    assert_eq!(next("the loss").await, Happening::Disconnected);

    // The shell went: the next change of the engine ends the task.
    gone.store(true, Ordering::Release);
    model.dispatch(Command::ToggleMute);
    soon("the end of the task", task).await.expect("no panic");
    assert_eq!(told.recv().await, None);
    core.stop().await;
}
