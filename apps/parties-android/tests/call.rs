//! The call of the phone against a real server in this process: what the
//! notification shows of a voice room, and what its buttons do.
#![cfg(not(target_os = "android"))]

use std::net::Ipv4Addr;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use parties_android::call::CallNotice;
use parties_android::call_watch::CallDisplay;
use parties_android::client::Client;
use parties_android::orders::Order;
use parties_core::audio::AudioHost;
use parties_identity::{Host, JoinCode, JoinLink, SigningKey};
use parties_server::net::limits::NetLimits;
use parties_server::net::{NetConfig, Server, server_transport, wall_clock};
use parties_server::settings::WorldConfig;
use parties_server::{Storage, World};
use parties_store::MemoryKeystore;
use parties_transport::CongestionControl;
use parties_ui::Command;
use parties_ui::commands::AdminCommand;
use parties_ui::model::{Onboarding, PartySettingsPage, ShellState};
use tokio::runtime::Runtime;

/// The longest a step may take: far above what loopback needs.
const STEP: Duration = Duration::from_secs(20);

/// A phone that notes the title, the text and the buttons it is told to
/// show, and nothing for the end of the call.
#[derive(Default)]
struct Phone(Mutex<Vec<Option<Vec<String>>>>);

impl CallDisplay for Phone {
    fn show(&self, notice: Option<&CallNotice>) {
        let told = notice.map(|notice| {
            [&notice.title, &notice.text]
                .into_iter()
                .chain(notice.microphone.as_ref().map(|button| &button.label))
                .chain([&notice.leave.label])
                .cloned()
                .collect()
        });
        self.0.lock().expect("no test panics with it").push(told);
    }
}

impl Phone {
    /// All it was told since this was last asked, once there is something.
    #[track_caller]
    fn next(&self) -> Vec<Option<Vec<String>>> {
        let deadline = Instant::now() + STEP;
        loop {
            let told = core::mem::take(&mut *self.0.lock().expect("no test panics with it"));
            if !told.is_empty() {
                return told;
            }
            assert!(Instant::now() < deadline, "the phone was told nothing");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn is_told_nothing_more(&self) -> bool {
        self.0.lock().expect("no test panics with it").is_empty()
    }
}

/// What the phone is told once: a notice of these lines.
fn once<const N: usize>(lines: [&str; N]) -> Vec<Option<Vec<String>>> {
    vec![Some(lines.map(str::to_owned).to_vec())]
}

/// A new server on the loopback interface with the key of `seed`, and the join
/// code of its owner.
fn server(runtime: &Runtime, dir: &Path, seed: u8) -> (Server, String) {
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
fn started(runtime: &Runtime, dir: &Path, seed: u8, port: u16) -> (Server, Option<JoinCode>) {
    let _entered = runtime.enter();
    let key = Arc::new(SigningKey::from_seed(&[seed; 32]));
    let mut storage = Storage::open(&dir.join("parties.db")).expect("the database opens");
    storage.migrate().expect("the database migrates");
    let config = WorldConfig::new(key.public_key());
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
fn shows(client: &Client, what: &str, wanted: impl Fn(&ShellState) -> bool) -> ShellState {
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
fn signed_in(data: &Path, phone: &Arc<Phone>, link: &str) -> Client {
    let display = Arc::clone(phone) as Arc<dyn CallDisplay>;
    let keystore = Arc::new(MemoryKeystore::new());
    let client = Client::start(data, keystore, Arc::new(AudioHost::silent), display)
        .expect("the client starts");
    let model = client.model();
    model.onboarding_name_signal().set("Mila".to_owned());
    model.dispatch(Command::CreateIdentity);
    shows(&client, "the recovery phrase", |state| {
        matches!(state.onboarding, Some(Onboarding::Backup(_)))
    });
    model.dispatch(Command::SetPhraseWritten(true));
    model.dispatch(Command::FinishBackup);
    shows(&client, "Home", |state| state.onboarding.is_none());

    join(&client, link);
    client
}

/// Joins the party of `link` and brings it to the front: what the window
/// shows then.
fn join(client: &Client, link: &str) -> ShellState {
    let model = client.model();
    let before = model.snapshot().switcher.view;
    model.dispatch(Command::JoinWithCode);
    model.join_code_dialog_signal().set(link.to_owned());
    model.dispatch(Command::ContinueJoin);
    shows(client, "the voice rooms of the party", |state| {
        state.switcher.view != before && !state.voice_rooms.is_empty()
    })
}

#[test]
fn the_phone_follows_the_room_and_its_buttons_act_on_it() {
    let runtime = Runtime::new().expect("a runtime");
    let (data, server_data) = (tempdir(), tempdir());
    let (server, link) = server(&runtime, server_data.path(), 200);
    let phone = Arc::new(Phone::default());
    let client = signed_in(data.path(), &phone, &link);
    let press = |order| client.orders().try_send(order).expect("it is heard");

    let state = client.model().snapshot();
    let room = &state.voice_rooms[0];
    let (name, party) = (room.name.as_str(), state.party.name.as_str());
    let enter = || client.model().dispatch(Command::JoinRoom(room.id));
    enter();
    assert_eq!(phone.next(), once([name, party, "Mute", "Leave"]));

    // Whatever the window shows, the buttons act on the room.
    client
        .model()
        .dispatch(Command::ShowView(parties_ui::model::View::Home));
    press(Order::Mute);
    assert_eq!(phone.next(), once([name, party, "Unmute", "Leave"]));
    assert!(client.model().snapshot().me.muted);
    press(Order::Unmute);
    assert_eq!(phone.next(), once([name, party, "Mute", "Leave"]));
    // The window hears of the room from the server, a moment after the phone.
    shows(&client, "the user in the room", |state| {
        state.me.room.is_some()
    });
    press(Order::Leave);
    assert_eq!(phone.next(), [None]);
    shows(&client, "nobody in the room", |state| {
        state.me.room.is_none()
    });

    // The server goes away: the call waits for it, and can be left.
    client
        .model()
        .dispatch(Command::ShowView(state.switcher.view));
    enter();
    phone.next();
    runtime.block_on(server.shutdown()).expect("it stops");
    assert_eq!(phone.next(), once([name, "Reconnecting…", "Mute", "Leave"]));
    press(Order::Leave);
    assert_eq!(phone.next(), [None]);

    let stopping = Instant::now();
    client.stop();
    assert!(stopping.elapsed() < Duration::from_secs(4));
}

#[test]
fn leave_the_moment_the_server_is_back_ends_the_call_for_good() {
    let runtime = Runtime::new().expect("a runtime");
    let (data, server_data) = (tempdir(), tempdir());
    let (server, link) = server(&runtime, server_data.path(), 200);
    let port = server.local_addrs()[0].port();
    let phone = Arc::new(Phone::default());
    let client = signed_in(data.path(), &phone, &link);
    let state = client.model().snapshot();
    let room = &state.voice_rooms[0];
    let (name, party) = (room.name.as_str(), state.party.name.as_str());
    client.model().dispatch(Command::JoinRoom(room.id));
    let in_the_room = once([name, party, "Mute", "Leave"]);
    assert_eq!(phone.next(), in_the_room);

    runtime.block_on(server.shutdown()).expect("it stops");
    assert_eq!(phone.next(), once([name, "Reconnecting…", "Mute", "Leave"]));
    let (server, _) = started(&runtime, server_data.path(), 200, port);
    assert_eq!(phone.next(), in_the_room);
    // The server has not answered the join yet, or it has, or the window
    // still takes it for lost: that depends on the moment, and the call ends
    // in each. The first alone is a test of the router.
    client.orders().try_send(Order::Leave).expect("it is heard");
    assert_eq!(phone.next(), [None]);
    // Long enough for a join that was not undone to be told.
    std::thread::sleep(Duration::from_millis(500));
    assert!(phone.is_told_nothing_more());

    client.stop();
    runtime.block_on(server.shutdown()).expect("it stops");
}

/// How often the user moves from one party to the other. Telling the phone of
/// the session with the microphone alone, whatever it says of its room, ended
/// the call in at least nine moves of ten.
const MOVES: usize = 6;

/// Between two moves: a server allows one join or leave a second.
const BETWEEN_MOVES: Duration = Duration::from_millis(1_050);

#[test]
fn from_a_room_of_one_party_into_one_of_another_the_call_goes_on() {
    let runtime = Runtime::new().expect("a runtime");
    let (data, data_a, data_b) = (tempdir(), tempdir(), tempdir());
    let (server_a, link_a) = server(&runtime, data_a.path(), 200);
    let (server_b, link_b) = server(&runtime, data_b.path(), 201);
    let phone = Arc::new(Phone::default());
    let client = signed_in(data.path(), &phone, &link_a);
    let model = client.model();

    // The user owns both, and gives the first a name of its own.
    let named = "Night Owls";
    model.dispatch(Command::ShowPartySettings(PartySettingsPage::Overview));
    model.admin_texts().name.set(named.to_owned());
    model.dispatch(Command::Admin(AdminCommand::CommitPartyProfile));
    let first = shows(&client, "the new name", |state| state.party.name == named);
    model.dispatch(Command::ClosePartySettings);
    let second = join(&client, &link_b);
    assert_ne!(second.party.name, named);

    let enter = |party: &ShellState| {
        model.dispatch(Command::ShowView(party.switcher.view));
        shows(&client, "the party without the user", |state| {
            state.switcher.view == party.switcher.view && state.voice_rooms[0].members.is_empty()
        });
        model.dispatch(Command::JoinRoom(party.voice_rooms[0].id));
        phone.next()
    };
    let shown = |party: &ShellState| {
        let room = party.voice_rooms[0].name.as_str();
        once([room, party.party.name.as_str(), "Mute", "Leave"])
    };
    assert_eq!(enter(&second), shown(&second));
    let mut ended = 0;
    for turn in 0..MOVES {
        let party = [&first, &second][turn % 2];
        let mut told = enter(party);
        if told == [None] {
            told.extend(phone.next());
        }
        ended += usize::from(told != shown(party));
        std::thread::sleep(BETWEEN_MOVES);
    }
    assert_eq!(ended, 0, "of {MOVES} moves, so many ended the call");

    // A room that is left ends the call, wherever the user was before.
    client.orders().try_send(Order::Leave).expect("it is heard");
    assert_eq!(phone.next(), [None]);
    client.stop();
    for server in [server_a, server_b] {
        runtime.block_on(server.shutdown()).expect("it stops");
    }
}

/// How often the user presses each button twice: a server allows ten changes
/// of the voice at once.
const DOUBLE_PRESSES: usize = 2;

#[test]
fn two_presses_of_mute_at_once_mute() {
    let runtime = Runtime::new().expect("a runtime");
    let (data, server_data) = (tempdir(), tempdir());
    let (server, link) = server(&runtime, server_data.path(), 200);
    let phone = Arc::new(Phone::default());
    let client = signed_in(data.path(), &phone, &link);
    let state = client.model().snapshot();
    let room = &state.voice_rooms[0];
    let party = state.party.name.as_str();
    client.model().dispatch(Command::JoinRoom(room.id));
    phone.next();

    for _ in 0..DOUBLE_PRESSES {
        for (order, label) in [(Order::Mute, "Unmute"), (Order::Unmute, "Mute")] {
            for _ in 0..2 {
                client.orders().try_send(order).expect("it is heard");
            }
            assert_eq!(phone.next(), once([&room.name, party, label, "Leave"]));
            // Long enough for the second press to be told, had it counted.
            std::thread::sleep(Duration::from_millis(30));
            assert!(phone.is_told_nothing_more());
        }
    }
    client.stop();
    runtime.block_on(server.shutdown()).expect("it stops");
}

fn tempdir() -> tempfile::TempDir {
    tempfile::tempdir().expect("a directory")
}
