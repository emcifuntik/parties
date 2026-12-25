//! The call of the phone against a real server in this process: what the
//! notification shows of a voice room, and what its buttons do.
#![cfg(not(target_os = "android"))]

mod common;

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use common::{STEP, join, server, shows, signed_in, started, tempdir};
use parties_phone::call::CallNotice;
use parties_phone::call_watch::CallDisplay;
use parties_phone::client::Services;
use parties_phone::orders::Order;
use parties_ui::Command;
use parties_ui::commands::AdminCommand;
use parties_ui::model::{PartySettingsPage, ShellState};
use tokio::runtime::Runtime;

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

#[test]
fn the_phone_follows_the_room_and_its_buttons_act_on_it() {
    let runtime = Runtime::new().expect("a runtime");
    let (data, server_data) = (tempdir(), tempdir());
    let (server, link) = server(&runtime, server_data.path(), 200);
    let phone = Arc::new(Phone::default());
    let client = signed_in(data.path(), phone.clone(), Services::default(), &link);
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

/// A phone that notes when it is to expect a call, and when it is shown one.
#[derive(Default)]
struct Expecting(Mutex<Vec<&'static str>>);

impl CallDisplay for Expecting {
    fn show(&self, notice: Option<&CallNotice>) {
        let told = if notice.is_some() { "room" } else { "none" };
        self.0.lock().expect("no test panics with it").push(told);
    }

    fn expect(&self, coming: bool) {
        let told = if coming { "coming" } else { "not coming" };
        self.0.lock().expect("no test panics with it").push(told);
    }
}

#[test]
fn the_phone_expects_the_call_from_the_press_on() {
    let runtime = Runtime::new().expect("a runtime");
    let (data, server_data) = (tempdir(), tempdir());
    let (server, link) = server(&runtime, server_data.path(), 200);
    let phone = Arc::new(Expecting::default());
    let client = signed_in(data.path(), phone.clone(), Services::default(), &link);
    let room = client.model().snapshot().voice_rooms[0].id;
    client.model().dispatch(Command::JoinRoom(room));

    let deadline = Instant::now() + STEP;
    while phone.0.lock().expect("no test panics with it").len() < 3 {
        assert!(Instant::now() < deadline, "the phone was told too little");
        std::thread::sleep(Duration::from_millis(5));
    }
    let told = phone.0.lock().expect("no test panics with it").clone();
    assert_eq!(told, ["coming", "room", "not coming"]);

    client.stop();
    runtime.block_on(server.shutdown()).expect("it stops");
}

#[test]
fn leave_the_moment_the_server_is_back_ends_the_call_for_good() {
    let runtime = Runtime::new().expect("a runtime");
    let (data, server_data) = (tempdir(), tempdir());
    let (server, link) = server(&runtime, server_data.path(), 200);
    let port = server.local_addrs()[0].port();
    let phone = Arc::new(Phone::default());
    let client = signed_in(data.path(), phone.clone(), Services::default(), &link);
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
    let client = signed_in(data.path(), phone.clone(), Services::default(), &link_a);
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
    let client = signed_in(data.path(), phone.clone(), Services::default(), &link);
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
