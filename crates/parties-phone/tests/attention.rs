//! What the client does while nobody sees its window: against a real server
//! in this process, told the way an application tells it.
#![cfg(not(target_os = "android"))]

mod common;

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use common::{
    STEP, create_identity, heedless, join, new_client, server, shows, signed_in, tempdir,
};
use parties_phone::call::CallNotice;
use parties_phone::call_watch::CallDisplay;
use parties_phone::client::{Client, Displays, Services};
use parties_phone::notices::{Kind, Notice, NoticeDisplay};
use parties_phone::orders::{Attention, Line};
use parties_ui::Command;
use parties_ui::model::{AppSwitch, ChannelId, Prompt, ShellState};
use tokio::runtime::Runtime;

/// Nobody enters a room here.
struct NoCall;

impl CallDisplay for NoCall {
    fn show(&self, notice: Option<&CallNotice>) {
        panic!("nobody is in a room: {notice:?}");
    }
}

/// The diagnostics are read off the engine only for a window on the screen,
/// as the pictures of a stream are decoded only for one.
#[test]
fn a_window_off_the_screen_shows_nothing_until_it_is_back() {
    let runtime = Runtime::new().expect("a runtime");
    let (data, server_data) = (tempdir(), tempdir());
    let (server, link) = server(&runtime, server_data.path(), 200);
    let client = signed_in(data.path(), Arc::new(NoCall), Services::default(), &link);
    client
        .model()
        .dispatch(Command::SetAppSwitch(AppSwitch::DiagnosticsOverlay, true));
    shows(&client, "the overlay", |state| state.diagnostics.any());

    // Locked before the client answers.
    let line = Line::new();
    line.attend(Attention::of(false, false));
    line.answer(client.orders(), client.attention());
    shows(&client, "nothing behind the lock", |state| {
        !state.diagnostics.any()
    });
    line.attend(Attention::of(true, false));
    shows(&client, "the overlay again", |state| {
        state.diagnostics.any()
    });

    client.stop();
    runtime.block_on(server.shutdown()).expect("it stops");
}

#[test]
fn a_message_is_read_when_the_user_is_back_at_the_window() {
    let runtime = Runtime::new().expect("a runtime");
    let (data, server_data, others) = (tempdir(), tempdir(), tempdir());
    let (server, link) = server(&runtime, server_data.path(), 200);
    let owner = signed_in(others.path(), Arc::new(NoCall), Services::default(), &link);
    let channel = text_channel(&owner, "kitchen");
    let client = signed_in(
        data.path(),
        Arc::new(NoCall),
        Services::default(),
        &invitation(&owner),
    );
    for client in [&owner, &client] {
        client.model().dispatch(Command::SelectChannel(channel));
        shows(client, "the channel", |state| state.chat.channel == channel);
    }

    let line = Line::new();
    line.answer(client.orders(), client.attention());
    // Another application has the focus, beside this one.
    line.attend(Attention::of(true, false));
    // The word reaches the client on a thread of its own, and nothing shows
    // when: a message that comes before it would be read at once.
    std::thread::sleep(Duration::from_millis(500));
    say(&owner, "anybody?");
    shows(&client, "a message nobody read", |state| {
        unread(state, channel)
    });
    line.attend(Attention::of(true, true));
    shows(&client, "that it was read", |state| !unread(state, channel));

    for client in [owner, client] {
        client.stop();
    }
    runtime.block_on(server.shutdown()).expect("it stops");
}

/// What the call is told is of no interest.
struct AnyCall;

impl CallDisplay for AnyCall {
    fn show(&self, _notice: Option<&CallNotice>) {}
}

/// Waits until `look` finds something.
#[track_caller]
fn within_a_step<T>(mut look: impl FnMut() -> Option<T>) -> T {
    let deadline = Instant::now() + STEP;
    loop {
        if let Some(found) = look() {
            return found;
        }
        assert!(Instant::now() < deadline, "it never came");
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// The notifications on a phone: the last of each party and kind.
#[derive(Default)]
struct Shade(Mutex<Vec<Notice>>);

impl NoticeDisplay for Shade {
    fn show(&self, notice: &Notice) {
        let mut shown = self.0.lock().expect("no test panics");
        shown.retain(|it| (it.session, it.kind) != (notice.session, notice.kind));
        shown.push(notice.clone());
    }

    fn clear(&self) {
        self.0.lock().expect("no test panics").clear();
    }
}

fn in_room(state: &ShellState) -> bool {
    state.me.room.is_some()
}

#[test]
fn somebody_who_joins_the_room_is_told_while_the_user_is_away() {
    let runtime = Runtime::new().expect("a runtime");
    let (data, others, server_data) = (tempdir(), tempdir(), tempdir());
    let (server, link) = server(&runtime, server_data.path(), 200);
    let shade = Arc::new(Shade::default());
    let displays_here = Displays {
        notices: Some(shade.clone()),
        ..heedless(Arc::new(AnyCall))
    };
    let client = new_client(data.path(), displays_here, Services::default());
    create_identity(&client);
    let state = join(&client, &link);
    let model = client.model();
    let notices = [
        AppSwitch::NoticeMentions,
        AppSwitch::NoticeRoom,
        AppSwitch::NoticeStreams,
    ];
    let app = model.app();
    assert!(
        !notices.into_iter().any(|which| app.is_on(which)),
        "all off"
    );
    model.dispatch(Command::SetAppSwitch(AppSwitch::NoticeRoom, true));
    model.dispatch(Command::JoinRoom(state.voice_rooms[0].id));
    shows(&client, "the room", in_room);

    let line = Line::new();
    line.answer(client.orders(), client.attention());
    line.attend(Attention::of(false, false));

    let link = invitation(&client);
    let other = signed_in(others.path(), Arc::new(AnyCall), Services::default(), &link);
    let room = other.model().snapshot().voice_rooms[0].id;
    other.model().dispatch(Command::JoinRoom(room));
    let shown = || shade.0.lock().expect("no test panics").clone();
    let notice = within_a_step(|| shown().into_iter().next());
    assert_eq!(notice.kind, Kind::Joined);
    assert_eq!(notice.title, state.party.name);
    assert!(notice.text.starts_with("Mila joined"), "{}", notice.text);

    // Back at the window: it goes. That none comes then is shown in
    // `notices`: here nothing says when one was held back.
    line.attend(Attention::of(true, true));
    within_a_step(|| shown().is_empty().then_some(()));
    for client in [client, other] {
        client.stop();
    }
    runtime.block_on(server.shutdown()).expect("it stops");
}

fn unread(state: &ShellState, channel: ChannelId) -> bool {
    let mut channels = state.text_channels.iter();
    channels.any(|listed| listed.id == channel && listed.unread)
}

/// Makes a text channel through its dialog.
fn text_channel(owner: &Client, name: &str) -> ChannelId {
    let model = owner.model();
    model.dispatch(Command::AskCreateChannel { voice: false });
    model.prompt_name_signal().set(name.to_owned());
    model.dispatch(Command::AcceptPrompt);
    let id_in = |state: &ShellState| {
        let mut channels = state.text_channels.iter();
        channels.find(|listed| listed.name == name).map(|it| it.id)
    };
    let state = shows(owner, "the new channel", |state| id_in(state).is_some());
    id_in(&state).expect("it is listed")
}

/// A join code of the owner, as a link.
fn invitation(owner: &Client) -> String {
    let asks = |made: bool| move |state: &ShellState| matches!(&state.prompt, Some(Prompt::JoinCode(code)) if code.is_made() == made);
    owner.model().dispatch(Command::CreatePartyJoinCode);
    shows(owner, "the dialog of a new join code", asks(false));
    owner.model().dispatch(Command::AcceptPrompt);
    let state = shows(owner, "the new join code", asks(true));
    owner.model().dispatch(Command::CancelPrompt);
    match state.prompt {
        Some(Prompt::JoinCode(code)) => code.link.into_inner(),
        other => panic!("the dialog shows no code: {other:?}"),
    }
}

/// Sends `text`. A chat that was opened a moment ago takes nothing before its
/// first page is there: the draft stays in the composer then.
fn say(client: &Client, text: &str) {
    let deadline = Instant::now() + STEP;
    let model = client.model();
    loop {
        model.draft_signal().set(text.to_owned());
        model.dispatch(Command::SendDraft);
        if model.snapshot().draft.is_empty() {
            return;
        }
        assert!(Instant::now() < deadline, "the chat takes no message");
        std::thread::sleep(Duration::from_millis(5));
    }
}
