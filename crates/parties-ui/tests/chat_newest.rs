//! Headless tests of the button down to the newest message: when it is
//! there, what it says, and what a press on any part of it does.

mod common;

use common::{
    Harness,
    chat::{LAST, at_end, change, comes, long_state, wheel},
    close,
};
use lurq::{
    app::events::{MouseButton, ScrollPhase},
    node::CursorIcon,
};
use parties_ui::{
    Command,
    model::{ChannelId, Chat, MessageId, ReplyDraft, ShellState, Unseen},
};

const BUTTON: &str = "chat-to-newest-button";
const DISC: &str = "chat-to-newest-disc";
const COUNT: &str = "chat-to-newest-count";
const DOT: &str = "chat-to-newest-dot";

fn offered(shell: &mut Harness) -> bool {
    shell.exists("chat-to-newest")
}

/// Messages came that the user has not seen, as the core counted them.
fn unseen(shell: &mut Harness, unseen: Unseen) {
    change(shell, |state| state.chat.unseen = unseen);
}

/// The height of the list of messages, between the header and the
/// composer.
fn list(shell: &mut Harness) -> f32 {
    shell.bounds("composer").1 - shell.bounds("chat").1 - 52.0
}

/// A long chat, scrolled up so little that only a count offers the button.
fn a_little_up() -> Harness {
    let mut shell = Harness::with(long_state());
    wheel(&mut shell, 60.0);
    assert!(!shell.model.snapshot().chat.end.in_view);
    shell
}

/// The same with `count` messages the user has not seen.
fn with_count(count: u32) -> Harness {
    let mut shell = a_little_up();
    unseen(&mut shell, Unseen::Count(count));
    assert!(offered(&mut shell));
    shell
}

/// A window of the chat that does not reach its newest message.
fn back_in_time(unseen: Unseen) -> ShellState {
    let mut state = long_state();
    state.chat.has_newer = true;
    state.chat.unseen = unseen;
    state
}

#[test]
fn it_is_not_there_at_the_end_nor_in_a_short_chat() {
    let mut shell = Harness::with(long_state());
    assert!(!offered(&mut shell), "a chat opens at its end");
    comes(&mut shell, LAST + 1);
    assert!(!offered(&mut shell), "the chat followed the message");
    change(&mut shell, |state| state.chat.items.truncate(2));
    wheel(&mut shell, 900.0);
    assert!(!offered(&mut shell), "a chat shorter than its panel");
}

#[test]
fn with_nothing_new_it_comes_one_height_of_the_list_above_the_end() {
    let mut shell = Harness::with(long_state());
    let height = list(&mut shell);
    wheel(&mut shell, height - 5.0);
    assert!(!offered(&mut shell), "nearer the wheel is as quick");
    wheel(&mut shell, 10.0);
    assert!(offered(&mut shell));
    assert!(!shell.exists(COUNT) && !shell.exists(DOT), "nothing is new");

    // It does not come and go at that height, and goes at the end.
    wheel(&mut shell, -height / 2.0);
    assert!(offered(&mut shell), "once there it stays");
    wheel(&mut shell, -height);
    assert!(at_end(&mut shell, LAST));
    assert!(!offered(&mut shell));
    // The next time it takes the whole height again.
    wheel(&mut shell, height / 2.0);
    assert!(!offered(&mut shell));
}

#[test]
fn a_message_that_was_not_seen_offers_it_at_once() {
    let mut shell = a_little_up();
    assert!(!offered(&mut shell));
    unseen(&mut shell, Unseen::Count(1));
    assert!(offered(&mut shell));
    assert_eq!(shell.text("chat-to-newest-count-count"), "1");
    // It was deleted meanwhile: the way down stays, without a number.
    unseen(&mut shell, Unseen::Nothing);
    assert!(offered(&mut shell));
    assert!(!shell.exists(COUNT));
}

#[test]
fn the_number_ends_at_99() {
    for (count, said) in [(3, "3"), (12, "12"), (99, "99"), (100, "99+")] {
        let mut shell = with_count(count);
        assert_eq!(shell.text("chat-to-newest-count-count"), said);
        // It stands in the middle of the disc whatever its width.
        let (x, _, width, height) = shell.bounds(COUNT);
        let (disc, _, side, _) = shell.bounds(DISC);
        assert!(close(height, 18.0), "{height}");
        assert!(width > 17.99 && width < side + 0.1, "{said}: {width}");
        let aside = (x + width / 2.0) - (disc + side / 2.0);
        assert!(aside.abs() < 0.1, "{said}: {aside}");
    }
}

#[test]
fn a_window_that_does_not_reach_the_newest_message_always_offers_it() {
    let mut shell = Harness::with(back_in_time(Unseen::Nothing));
    assert!(at_end(&mut shell, LAST), "the end of what is loaded");
    assert!(offered(&mut shell));
    assert!(!shell.exists(DOT));
    unseen(&mut shell, Unseen::Unknown);
    let (x, y, width, height) = shell.bounds(DOT);
    let (disc_x, disc_y, side, _) = shell.bounds(DISC);
    assert!(close(width, 8.0) && close(height, 8.0));
    assert!(close(x + 4.0, disc_x + side / 2.0) && close(y, disc_y - 4.0));
    assert!(!shell.exists(COUNT), "nobody has counted");
}

/// Its place is the corner of the messages, whatever stands between them
/// and the lower edge of the panel.
#[test]
fn it_keeps_to_the_corner_of_the_messages() {
    let in_the_corner = |shell: &mut Harness, under: &str| {
        let (chat, top, width, height) = shell.bounds("chat-messages");
        let edge = top + height;
        assert!(edge <= shell.bounds(under).1, "over {under}");
        let (x, y, side, height) = shell.bounds(DISC);
        assert!(close(side, 32.0) && close(height, 32.0));
        assert!(close(x + side, chat + width - 20.0), "{under}");
        assert!(close(y + height, edge - 8.0), "{under}: {y} over {edge}");
        assert!(close(shell.bounds(COUNT).1, y - 12.0));
        y
    };
    let mut shell = with_count(3);
    let bare = in_the_corner(&mut shell, "composer");
    change(&mut shell, |state| {
        state.chat.replying = state.chat.message(MessageId(LAST)).map(ReplyDraft::of);
    });
    let reply = in_the_corner(&mut shell, "composer-mode");
    assert!(reply < bare, "the bar of an answer lifts it");
    shell.model.draft_signal().set("one\ntwo\nthree".to_owned());
    shell.pass();
    let draft = in_the_corner(&mut shell, "composer-mode");
    assert!(draft < reply, "and so does a long draft");
    change(&mut shell, |state| {
        state.chat.typing = vec!["Sara".to_owned()];
    });
    assert!(in_the_corner(&mut shell, "chat-typing") < draft);

    // As narrow as the panel gets.
    shell.tree.resize(1020, 640);
    shell.pass();
    in_the_corner(&mut shell, "chat-typing");
}

#[test]
fn a_press_on_any_part_of_it_goes_to_the_end_and_on_to_the_composer() {
    for part in [DISC, COUNT] {
        let mut shell = with_count(12);
        shell.model.draft_signal().set("half a word".to_owned());
        shell.pass();
        let (x, y, width, height) = shell.bounds(part);
        shell.tree.mouse_move(x + width / 2.0, y + height / 2.0);
        assert_eq!(shell.tree.cursor(), CursorIcon::Pointer, "{part}");
        shell.press(part, 0.5, MouseButton::Left);
        assert!(at_end(&mut shell, LAST), "{part}");
        assert!(!offered(&mut shell), "{part}");
        let state = shell.model.snapshot();
        assert_eq!(state.chat.unseen, Unseen::Nothing);
        assert_eq!(shell.focused().as_deref(), Some("composer-input"));
        assert_eq!(state.draft, "half a word");
    }
}

#[test]
fn the_pointer_over_the_count_lights_the_disc() {
    let mut shell = with_count(12);
    let lit = |shell: &mut Harness| shell.has_class("chat-to-newest-face", "lit");
    for part in [COUNT, DISC] {
        let (x, y, width, height) = shell.bounds(part);
        shell.tree.mouse_move(x + width / 2.0, y + height / 2.0);
        shell.pass();
        assert!(lit(&mut shell), "{part}");
        shell.tree.mouse_move(x - 100.0, y);
        shell.pass();
        assert!(!lit(&mut shell), "beside {part}");
    }
}

/// The button hangs over the messages: it must not hold up the wheel.
#[test]
fn the_wheel_over_it_turns_the_messages_and_a_press_beside_it_is_theirs() {
    let mut shell = with_count(3);
    let (x, y, _, _) = shell.bounds(DISC);
    let before = shell.bounds(&format!("message-{LAST}")).1;
    shell
        .tree
        .scroll(x + 16.0, y + 16.0, 0.0, 40.0, ScrollPhase::Scroll);
    shell.pass();
    let after = shell.bounds(&format!("message-{LAST}")).1;
    assert!(close(after, before + 40.0), "{before} is {after}");

    // Beside the button the pointer is on the messages.
    shell.tree.mouse_move(x - 8.0, y + 16.0);
    assert_ne!(shell.tree.cursor(), CursorIcon::Pointer);
}

#[test]
fn the_keyboard_finds_it_between_the_messages_and_the_paperclip() {
    let mut shell = with_count(3);
    shell.model.focus_composer();
    shell.pass();
    shell.keys("Tab", true);
    while shell.focused().as_deref() != Some("composer-attach") {
        shell.keys("Tab", true);
    }
    shell.keys("Tab", true);
    assert_eq!(shell.focused().as_deref(), Some(BUTTON));
    assert!(shell.ringed());
    shell.keys("Tab", true);
    let above = shell.focused().expect("the messages");
    assert!(above.starts_with("message-"), "{above}");
    // They come in at the newest one, which is the end.
    assert!(!offered(&mut shell));
    shell.key("Home");
    assert!(offered(&mut shell));
    shell.key("Tab");
    assert_eq!(shell.focused().as_deref(), Some(BUTTON));
    shell.key("Enter");
    assert!(at_end(&mut shell, LAST));
    assert_eq!(shell.focused().as_deref(), Some("composer-input"));
}

#[test]
fn a_button_that_goes_leaves_the_keyboard_to_the_composer() {
    let mut shell = with_count(3);
    shell.model.focus_composer();
    shell.pass();
    while shell.focused().as_deref() != Some(BUTTON) {
        shell.keys("Tab", true);
    }
    wheel(&mut shell, -5000.0);
    shell.pass();
    assert!(!offered(&mut shell));
    assert_eq!(shell.focused().as_deref(), Some("composer-input"));

    // One that did not have it leaves it where it is.
    unseen(&mut shell, Unseen::Nothing);
    wheel(&mut shell, 60.0);
    unseen(&mut shell, Unseen::Count(1));
    shell.model.focus_composer();
    shell.pass();
    shell.keys("Tab", true);
    let at = shell.focused();
    assert_ne!(at.as_deref(), Some(BUTTON));
    wheel(&mut shell, -5000.0);
    shell.pass();
    assert_eq!(shell.focused(), at);
}

#[test]
fn end_in_the_messages_takes_it_away() {
    let mut shell = with_count(3);
    shell.model.focus_composer();
    shell.pass();
    while !shell.focused().is_some_and(|id| id.starts_with("message-")) {
        shell.keys("Tab", true);
    }
    wheel(&mut shell, 2000.0);
    assert!(offered(&mut shell));
    shell.key("Home");
    shell.key("End");
    shell.pass();
    assert!(at_end(&mut shell, LAST));
    assert!(!offered(&mut shell));
}

/// The toolkit keeps names only for its tools.
#[cfg(feature = "mcp")]
#[test]
fn its_name_says_how_much_is_new() {
    let mut shell = with_count(3);
    let button = shell.tree.get_element_by_id_mut(BUTTON).expect("a button");
    assert_eq!(
        button.description("a11y_name").as_deref(),
        Some("3 new messages. Go to the newest")
    );
}

#[test]
fn it_fades_in_and_out_and_is_there_at_once_in_a_chat_that_opens() {
    let moves = |shell: &Harness| shell.tree.has_active_timeline();
    let mut shell = Harness::moving(long_state());
    wheel(&mut shell, 60.0);
    shell.settle();
    unseen(&mut shell, Unseen::Count(1));
    assert!(offered(&mut shell) && moves(&shell), "it fades in");
    shell.settle();
    assert!(!moves(&shell));
    // The number changes at once.
    unseen(&mut shell, Unseen::Count(2));
    assert_eq!(shell.text("chat-to-newest-count-count"), "2");
    assert!(!moves(&shell), "a number that changes");
    // The number that comes over a button that is there already fades in.
    unseen(&mut shell, Unseen::Nothing);
    shell.settle();
    unseen(&mut shell, Unseen::Count(1));
    assert!(moves(&shell));
    shell.settle();

    // While it goes it takes no press.
    let (x, y, ..) = shell.bounds(DISC);
    shell.tree.mouse_move(x + 16.0, y + 16.0);
    assert_eq!(shell.tree.cursor(), CursorIcon::Pointer);
    shell.model.dispatch(Command::ShowNewestMessages);
    shell.pass();
    shell.advance(30);
    assert!(moves(&shell), "it fades out");
    shell.tree.mouse_move(x + 17.0, y + 16.0);
    assert_ne!(shell.tree.cursor(), CursorIcon::Pointer);
    shell.settle();
    assert!(!offered(&mut shell));
}

#[test]
fn a_channel_that_opens_far_back_has_it_in_the_first_frame() {
    let mut shell = Harness::moving(long_state());
    let state = back_in_time(Unseen::Unknown);
    shell.model.apply(ShellState {
        chat: Chat {
            channel: ChannelId(3),
            ..state.chat.clone()
        },
        selected_channel: ChannelId(3),
        ..state
    });
    shell.pass();
    assert!(offered(&mut shell));
}

#[test]
fn another_channel_is_without_it_from_the_first_frame() {
    let mut shell = Harness::moving(long_state());
    wheel(&mut shell, 60.0);
    unseen(&mut shell, Unseen::Count(1));
    shell.settle();
    let here = shell.model.snapshot().selected_channel;
    shell.model.dispatch(Command::SelectChannel(ChannelId(3)));
    shell.pass();
    assert_ne!(here, ChannelId(3));
    assert!(!offered(&mut shell));
}
