//! Headless tests of where the list of messages is: it follows the newest
//! message while its end is in view, and does not move what the user reads
//! while they are further up.

mod common;

use common::{Harness, close};
use lurq::app::events::ScrollPhase;
use parties_ui::{
    Command, ShellModel,
    fixtures::{self, FixtureCore, Pictures},
    model::{
        Attachment, ChannelId, ChatItem, FileKind, Message, MessageId, Reaction, ShellState,
        Transfer, View,
    },
};

/// The first message of the long chat, and how many it has. The fixture
/// gives no message of its own such a number.
const FIRST: u64 = 5000;
const MANY: u64 = 40;
const LAST: u64 = FIRST + MANY - 1;

/// A message of somebody else. Some are higher than others.
fn message(state: &ShellState, id: u64) -> ChatItem {
    let template = state.chat.items.iter().find_map(|item| match item {
        ChatItem::Message(entry) => Some(entry),
        _ => None,
    });
    let template = template.expect("the chat of the fixture has messages");
    ChatItem::from(Message {
        id: MessageId(id),
        text: "The next round starts in ten minutes. ".repeat(1 + (id % 4) as usize * 5),
        attachments: Vec::new(),
        reactions: Vec::new(),
        reply_to: None,
        pinned: false,
        mine: false,
        ..(**template).clone()
    })
}

/// The window on a chat of many messages, still or moving.
fn long_state() -> ShellState {
    let mut state = fixtures::glass_shell(&Pictures::none());
    state.chat.items = (FIRST..=LAST).map(|id| message(&state, id)).collect();
    state
}

fn long_chat() -> Harness {
    Harness::with(long_state())
}

/// Changes the chat the way the core does, and draws one frame.
fn change(shell: &mut Harness, edit: impl FnOnce(&mut ShellState)) {
    let mut state = shell.model.snapshot();
    edit(&mut state);
    shell.model.apply(state);
    shell.pass();
}

fn comes(shell: &mut Harness, id: u64) {
    change(shell, |state| {
        let item = message(state, id);
        state.chat.items.push(item);
    });
}

fn top(shell: &mut Harness, id: u64) -> f32 {
    shell.bounds(&format!("message-{id}")).1
}

/// Turns the wheel over the messages: up for a positive `by`.
fn wheel(shell: &mut Harness, by: f32) {
    let (x, y, width, _) = shell.bounds("chat");
    let (x, y) = (x + width / 2.0, y + 300.0);
    shell.tree.scroll(x, y, 0.0, by, ScrollPhase::Scroll);
    shell.pass();
}

/// Puts a text into the composer.
fn writes(shell: &mut Harness, text: &str) {
    shell.model.draft_signal().set(text.to_owned());
    shell.pass();
}

/// How far under the last message the composer is, or the line that says
/// who is typing.
fn under(shell: &mut Harness, last: u64) -> f32 {
    let (_, y, _, height) = shell.bounds(&format!("message-{last}"));
    let next = if shell.exists("chat-typing") {
        "chat-typing"
    } else {
        "composer"
    };
    shell.bounds(next).1 - (y + height)
}

/// The end of the chat is in view, with `last` as its last message.
fn at_end(shell: &mut Harness, last: u64) -> bool {
    let gap = under(shell, last);
    (0.0..24.0).contains(&gap)
}

/// The window, further up: a message in view and where it is.
fn further_up() -> (Harness, u64, f32) {
    let mut shell = long_chat();
    wheel(&mut shell, 900.0);
    assert!(!at_end(&mut shell, LAST));
    let read = in_view(&mut shell);
    let place = top(&mut shell, read);
    (shell, read, place)
}

/// The second message that begins under the header: with the first above
/// the edge there is something over it to change.
fn in_view(shell: &mut Harness) -> u64 {
    let header = shell.bounds("chat").1 + 52.0;
    let ids: Vec<u64> = shell
        .model
        .snapshot()
        .chat
        .items
        .iter()
        .filter_map(|item| match item {
            ChatItem::Message(entry) => Some(entry.id.0),
            _ => None,
        })
        .collect();
    let first = ids.into_iter().find(|id| top(shell, *id) >= header);
    first.expect("a message in view")
}

#[track_caller]
fn stays(shell: &mut Harness, read: u64, place: f32, what: &str) {
    let now = top(shell, read);
    assert!(
        (now - place).abs() < 0.1,
        "{what}: message {read} was at {place} and is at {now}"
    );
    // And stays: nothing is left for the frames after.
    for _ in 0..3 {
        shell.pass();
    }
    assert!((top(shell, read) - place).abs() < 0.1, "{what}, later");
}

#[test]
fn a_chat_opens_at_its_end_and_follows_what_comes() {
    let mut shell = long_chat();
    assert!(at_end(&mut shell, LAST));
    comes(&mut shell, LAST + 1);
    assert!(at_end(&mut shell, LAST + 1), "in the frame it came in");
    // The engine's window is full: a row leaves at the top as one comes,
    // and the number of rows is the same.
    change(&mut shell, |state| {
        state.chat.items.remove(0);
        let item = message(state, LAST + 2);
        state.chat.items.push(item);
    });
    assert!(at_end(&mut shell, LAST + 2));
}

#[test]
fn a_new_message_does_not_move_what_is_read_further_up() {
    let (mut shell, read, place) = further_up();
    comes(&mut shell, LAST + 1);
    stays(&mut shell, read, place, "a message came");
    // A full window of the engine.
    change(&mut shell, |state| {
        state.chat.items.remove(0);
        let item = message(state, LAST + 2);
        state.chat.items.push(item);
    });
    stays(&mut shell, read, place, "one came and one left");
}

/// With the motion a real window has: the wheel glides, and so does a
/// message that comes in.
#[test]
fn a_new_message_does_not_move_what_is_read_in_a_window_that_moves() {
    let mut shell = Harness::moving(long_state());
    wheel(&mut shell, 900.0);
    shell.settle();
    let read = in_view(&mut shell);
    let place = top(&mut shell, read);
    comes(&mut shell, LAST + 1);
    for _ in 0..20 {
        let now = top(&mut shell, read);
        assert!((now - place).abs() < 0.1, "{place} is {now}");
        shell.advance(30);
    }
    // At the end, the new row is followed in the same frame.
    wheel(&mut shell, -5000.0);
    shell.settle();
    assert!(at_end(&mut shell, LAST + 1));
    comes(&mut shell, LAST + 2);
    shell.settle();
    assert!(at_end(&mut shell, LAST + 2));
}

#[test]
fn older_messages_come_in_above_what_is_read() {
    let mut shell = long_chat();
    wheel(&mut shell, 100_000.0);
    let place = top(&mut shell, FIRST);
    shell.click("chat-load-older");
    assert!(!shell.exists("chat-load-older"), "they came");
    stays(&mut shell, FIRST, place, "older messages");

    // At the end of a chat they move nothing either.
    let mut shell = long_chat();
    let place = top(&mut shell, LAST);
    shell.model.dispatch(Command::LoadOlderMessages);
    shell.pass();
    stays(&mut shell, LAST, place, "older messages, at the end");
}

#[test]
fn rows_that_leave_edits_and_deletions_do_not_move_what_is_read() {
    let (mut shell, read, place) = further_up();
    change(&mut shell, |state| drop(state.chat.items.drain(..7)));
    stays(&mut shell, read, place, "seven left at the top");

    let above = MessageId(read - 2);
    change(&mut shell, |state| {
        let entry = state.chat.message_mut(above).expect("the message above");
        entry.text = "It got longer. ".repeat(60);
    });
    stays(&mut shell, read, place, "one above was edited");

    let gone =
        |id: u64| move |item: &ChatItem| !matches!(item, ChatItem::Message(m) if m.id.0 == id);
    change(&mut shell, |state| state.chat.items.retain(gone(read - 1)));
    stays(&mut shell, read, place, "one above was deleted");
    change(&mut shell, |state| state.chat.items.retain(gone(LAST)));
    stays(&mut shell, read, place, "the last was deleted");

    // The first one in view is deleted: the one under it stays.
    let next = top(&mut shell, read + 1);
    change(&mut shell, |state| state.chat.items.retain(gone(read)));
    stays(
        &mut shell,
        read + 1,
        next,
        "the one that is read was deleted",
    );
}

const SHOT: &str = "shot.png";

/// An image that is still a card.
fn card() -> Attachment {
    Attachment::File {
        id: 500,
        name: SHOT.to_owned(),
        size: "1.4 MB".to_owned(),
        download: Transfer::Idle,
        kind: FileKind::of(SHOT, ""),
        can_show: true,
    }
}

/// The same image in its frame, which is higher than the card.
fn image() -> Attachment {
    Attachment::Image {
        id: 500,
        name: SHOT.to_owned(),
        size: "1.4 MB".to_owned(),
        picture: None,
        download: Transfer::Idle,
    }
}

#[test]
fn a_picture_that_arrives_and_a_reaction_do_not_move_what_is_read() {
    let mut state = long_state();
    let count = state.chat.items.len();
    for at in [count / 2, count - 1] {
        if let ChatItem::Message(entry) = &mut state.chat.items[at] {
            entry.attachments = vec![card()];
        }
    }
    let arrives = |state: &mut ShellState, at: usize| {
        if let ChatItem::Message(entry) = &mut state.chat.items[at] {
            entry.attachments = vec![image()];
        }
    };
    let reacted = |state: &mut ShellState, at: usize| {
        if let ChatItem::Message(entry) = &mut state.chat.items[at] {
            entry.reactions = vec![Reaction {
                emoji: "\u{1f44d}".to_owned(),
                count: 1,
                mine: false,
            }];
        }
    };

    // At the end, with the picture in the last message.
    let mut shell = Harness::with(state.clone());
    let before = shell.bounds(&format!("message-{LAST}")).3;
    change(&mut shell, |state| arrives(state, count - 1));
    let after = shell.bounds(&format!("message-{LAST}")).3;
    assert!(!close(before, after), "the row changed its height");
    assert!(at_end(&mut shell, LAST), "a picture");
    change(&mut shell, |state| reacted(state, count - 1));
    assert!(at_end(&mut shell, LAST), "a reaction");

    // Further up than the end, and under the picture.
    let mut shell = Harness::with(state);
    let above = FIRST + count as u64 / 2;
    while in_view(&mut shell) > above + 1 {
        wheel(&mut shell, 30.0);
    }
    let read = in_view(&mut shell);
    assert_eq!(read, above + 1);
    assert!(!at_end(&mut shell, LAST));
    let place = top(&mut shell, read);
    change(&mut shell, |state| arrives(state, count / 2));
    stays(&mut shell, read, place, "a picture above");
    change(&mut shell, |state| reacted(state, count / 2));
    stays(&mut shell, read, place, "a reaction above");
}

#[test]
fn the_composer_and_the_typing_line_leave_the_last_message_in_view() {
    let mut shell = long_chat();
    let typing = |state: &mut ShellState| state.chat.typing = vec!["Sara".to_owned()];
    change(&mut shell, typing);
    assert!(shell.exists("chat-typing"));
    assert!(at_end(&mut shell, LAST), "somebody types");
    let height = shell.bounds("composer").3;
    writes(&mut shell, "one\ntwo\nthree\nfour\nfive");
    assert!(shell.bounds("composer").3 > height, "the composer grew");
    assert!(at_end(&mut shell, LAST), "a long draft");

    // Further up neither moves anything.
    let (mut shell, read, place) = further_up();
    change(&mut shell, typing);
    stays(&mut shell, read, place, "somebody types");
    writes(&mut shell, "one\ntwo\nthree\nfour\nfive");
    stays(&mut shell, read, place, "a long draft");
}

/// A touch of the wheel that leaves the last message in view is no reading
/// further up.
#[test]
fn a_little_above_the_end_is_the_end() {
    let mut shell = long_chat();
    let end = under(&mut shell, LAST);
    wheel(&mut shell, 15.0);
    let above = under(&mut shell, LAST);
    assert!(close(above, end - 15.0), "it scrolls: {end} {above}");
    for _ in 0..3 {
        shell.pass();
    }
    assert!(close(under(&mut shell, LAST), above), "nothing pulls back");
    assert!(shell.model.snapshot().chat.end.in_view);
    comes(&mut shell, LAST + 1);
    assert!(close(under(&mut shell, LAST + 1), end), "to the very end");

    wheel(&mut shell, 60.0);
    assert!(!shell.model.snapshot().chat.end.in_view);
    let place = top(&mut shell, LAST);
    comes(&mut shell, LAST + 2);
    stays(&mut shell, LAST, place, "further up than that");
}

#[test]
fn ones_own_message_and_the_channel_pressed_again_go_to_the_end() {
    let (mut shell, ..) = further_up();
    writes(&mut shell, "On my way.");
    shell.model.dispatch(Command::SendDraft);
    shell.pass();
    let sent = shell.model.snapshot().chat.items;
    let Some(ChatItem::Message(own)) = sent.last() else {
        panic!("the message is the last row");
    };
    let own = own.id.0;
    assert!(at_end(&mut shell, own), "sent");

    wheel(&mut shell, 900.0);
    assert!(!at_end(&mut shell, own));
    let channel = shell.model.snapshot().selected_channel;
    shell.click(&format!("channel-{}", channel.0));
    assert!(at_end(&mut shell, own), "the channel again");
}

#[test]
fn another_channel_and_the_way_back_open_at_the_end() {
    let (mut shell, ..) = further_up();
    let here = shell.model.snapshot().selected_channel;
    shell.model.dispatch(Command::SelectChannel(ChannelId(3)));
    shell.pass();
    assert!(shell.model.snapshot().chat.end.in_view);
    shell.model.dispatch(Command::SelectChannel(here));
    shell.pass();
    assert!(at_end(&mut shell, LAST));
    assert!(shell.model.snapshot().chat.end.in_view);

    // And from Home, where the panel was gone.
    wheel(&mut shell, 900.0);
    assert!(!shell.model.snapshot().chat.end.in_view);
    let party = shell.model.snapshot().switcher.view;
    shell.model.dispatch(Command::ShowView(View::Home));
    shell.pass();
    shell.model.dispatch(Command::ShowView(party));
    shell.pass();
    assert!(at_end(&mut shell, LAST));
    assert!(shell.model.snapshot().chat.end.in_view);
}

/// The panel tells the core when its end comes into view and when it
/// leaves it, and no more often.
#[test]
fn the_core_is_told_when_the_end_comes_into_view_and_leaves_it() {
    use std::sync::{Arc, Mutex};
    let told: Arc<Mutex<Vec<bool>>> = Arc::default();
    let core = Mutex::new(FixtureCore::new());
    let heard = Arc::clone(&told);
    let handler = move |model: &ShellModel, command: Command| {
        if let Command::ChatEndInView { in_view, .. } = command {
            heard.lock().unwrap().push(in_view);
        }
        let mut state = model.snapshot();
        core.lock().unwrap().handle(&mut state, command);
        model.apply(state);
    };
    let model = ShellModel::with_handler(long_state(), Arc::new(handler));
    let mut shell = Harness::on_model(model, false);
    let told = || std::mem::take(&mut *told.lock().unwrap());
    assert!(told().is_empty(), "a chat opens at its end");
    comes(&mut shell, LAST + 1);
    assert!(told().is_empty());
    for _ in 0..4 {
        wheel(&mut shell, 200.0);
    }
    assert_eq!(told(), [false]);
    comes(&mut shell, LAST + 2);
    assert!(told().is_empty(), "still further up");
    wheel(&mut shell, -100_000.0);
    assert_eq!(told(), [true]);

    // Further up in a chat that gets shorter: its end comes to the user.
    wheel(&mut shell, 120.0);
    assert_eq!(told(), [false]);
    change(&mut shell, |state| state.chat.items.truncate(2));
    assert_eq!(told(), [true]);
}
