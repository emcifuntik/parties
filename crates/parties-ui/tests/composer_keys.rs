//! Headless tests of the keyboard in the composer: Enter sends and
//! Shift+Enter makes a line, and the caret is in the field wherever a
//! person would go on typing: after "Edit" and "Reply" of a message's
//! menu, after a name was picked, a file attached, a message sent, the
//! channel changed.

mod common;

use common::Harness;
use lurq::app::events::MouseButton;
use parties_ui::{
    Command,
    fixtures::{CHANNEL_GENERAL, MESSAGE_SARA},
    model::{ChatItem, MessageId, ShellState},
};

fn key(shell: &mut Harness, name: &str, shift: bool) {
    shell
        .tree
        .key_down(name.to_owned(), name.to_owned(), shift, false, false);
    shell
        .tree
        .key_up(name.to_owned(), name.to_owned(), shift, false, false);
    shell.pass();
    shell.pass();
}

fn type_text(shell: &mut Harness, text: &str) {
    for letter in text.chars() {
        key(shell, &letter.to_string(), false);
    }
}

fn state(shell: &Harness) -> ShellState {
    shell.model.snapshot()
}

fn focused(shell: &Harness) -> Option<String> {
    shell
        .tree
        .focused_element()
        .and_then(|element| element.id().map(str::to_owned))
}

fn in_composer(shell: &Harness) -> bool {
    focused(shell).as_deref() == Some("composer-input")
}

fn right_press(shell: &mut Harness, id: &str) {
    let (x, y, width, height) = shell.bounds(id);
    let (x, y) = (x + width / 2.0, y + height / 2.0);
    shell.tree.mouse_move(x, y);
    shell.tree.mouse_down(x, y, MouseButton::Right);
    shell.tree.mouse_up(x, y, MouseButton::Right);
    shell.pass();
}

fn last_message(shell: &Harness) -> (MessageId, String) {
    state(shell)
        .chat
        .items
        .iter()
        .rev()
        .find_map(|item| match item {
            ChatItem::Message(message) => Some((message.id, message.text.clone())),
            _ => None,
        })
        .expect("the chat has messages")
}

/// A window on the chat with an empty draft and the keyboard nowhere.
fn fresh() -> Harness {
    let mut shell = Harness::new();
    shell.model.draft_signal().set(String::new());
    shell.pass();
    shell
}

#[test]
fn the_chat_opens_with_the_caret_in_the_composer() {
    let shell = Harness::new();
    assert!(in_composer(&shell));
}

#[test]
fn shift_enter_makes_a_line_and_enter_sends_all_of_them() {
    let mut shell = fresh();
    shell.click("composer-input");
    type_text(&mut shell, "one");
    key(&mut shell, "Enter", true);
    assert_eq!(state(&shell).draft, "one\n", "Shift+Enter makes a line");
    assert!(in_composer(&shell), "and the caret stays in the field");
    type_text(&mut shell, "two");
    assert_eq!(state(&shell).draft, "one\ntwo");

    // The field grows with its lines, up to a bound, and the composer
    // stays inside the chat.
    let one_line = {
        let mut other = fresh();
        other.bounds("composer-input").3
    };
    let two_lines = shell.bounds("composer-input").3;
    assert!(two_lines > one_line, "{two_lines} > {one_line}");
    for _ in 0..12 {
        key(&mut shell, "Enter", true);
    }
    let many = shell.bounds("composer");
    let chat = shell.bounds("chat-panel");
    assert!(many.3 <= 8.0 * one_line, "the field is bounded: {many:?}");
    assert!(many.1 >= chat.1 && many.1 + many.3 <= chat.1 + chat.3);

    // Enter sends the message with its lines and empties the field.
    let mut shell = fresh();
    shell.click("composer-input");
    type_text(&mut shell, "one");
    key(&mut shell, "Enter", true);
    type_text(&mut shell, "two");
    key(&mut shell, "Enter", false);
    assert_eq!(last_message(&shell).1, "one\ntwo");
    assert_eq!(state(&shell).draft, "");
    assert!(in_composer(&shell), "the next message is typed at once");
    type_text(&mut shell, "three");
    assert_eq!(state(&shell).draft, "three");
}

#[test]
fn the_send_button_leaves_the_caret_in_the_field() {
    let mut shell = fresh();
    shell.click("composer-input");
    type_text(&mut shell, "hello");
    shell.click("composer-send");
    assert_eq!(last_message(&shell).1, "hello");
    assert!(in_composer(&shell));
    type_text(&mut shell, "again");
    assert_eq!(state(&shell).draft, "again");
}

#[test]
fn reply_and_edit_of_the_menu_put_the_caret_in_the_field() {
    // Reply.
    let mut shell = fresh();
    right_press(&mut shell, "message-3");
    assert!(shell.exists("message-menu"));
    shell.click("message-menu-reply");
    shell.pass();
    assert_eq!(
        state(&shell).chat.replying.map(|reply| reply.message),
        Some(MESSAGE_SARA)
    );
    assert!(in_composer(&shell), "Reply: the answer is typed at once");
    type_text(&mut shell, "yes");
    assert_eq!(state(&shell).draft, "yes");

    // Edit, of a message of one's own.
    let mut shell = fresh();
    shell.click("composer-input");
    type_text(&mut shell, "first");
    key(&mut shell, "Enter", false);
    let (mine, _) = last_message(&shell);
    right_press(&mut shell, &format!("message-{}", mine.0));
    assert!(shell.exists("message-menu"));
    shell.click("message-menu-edit");
    shell.pass();
    assert_eq!(state(&shell).chat.editing, Some(mine));
    assert!(in_composer(&shell), "Edit: the text is changed at once");
    assert_eq!(state(&shell).draft, "first");
    type_text(&mut shell, "!");
    assert_eq!(state(&shell).draft, "first!");
    key(&mut shell, "Enter", false);
    assert_eq!(last_message(&shell).1, "first!");
    assert!(in_composer(&shell));
}

#[test]
fn a_picked_name_and_an_attached_file_leave_the_caret_in_the_field() {
    let mut shell = fresh();
    shell.click("composer-input");
    type_text(&mut shell, "@sa");
    assert!(state(&shell).mention.is_some(), "the list of names is open");
    // A press on a row of the list, which takes the keyboard for itself.
    shell.click("mention-row-0");
    shell.pass();
    assert_eq!(state(&shell).draft, "@Sara ", "the name was picked");
    assert!(in_composer(&shell), "the sentence goes on after the name");
    let draft = state(&shell).draft;
    type_text(&mut shell, "hi");
    assert_eq!(state(&shell).draft, format!("{draft}hi"));

    // The button of the files.
    let uploads = state(&shell).chat.uploads.len();
    shell.click("composer-attach");
    shell.pass();
    assert!(
        state(&shell).chat.uploads.len() > uploads,
        "a file was attached"
    );
    assert!(in_composer(&shell), "what the file is about is typed next");
}

#[test]
fn another_channel_has_the_caret_in_its_composer() {
    let mut shell = fresh();
    shell.model.dispatch(Command::ToggleSearch);
    shell.pass();
    shell.click("chat-search-input");
    assert!(!in_composer(&shell));
    assert_ne!(state(&shell).selected_channel, CHANNEL_GENERAL);
    shell.click(&format!("channel-{}", CHANNEL_GENERAL.0));
    shell.pass();
    assert_eq!(state(&shell).selected_channel, CHANNEL_GENERAL);
    assert!(in_composer(&shell));
}

#[test]
fn escape_in_the_composer_ends_an_edit_and_keeps_the_caret() {
    let mut shell = fresh();
    shell.model.dispatch(Command::ReplyTo(MESSAGE_SARA));
    shell.pass();
    shell.pass();
    assert!(in_composer(&shell));
    key(&mut shell, "Escape", false);
    assert_eq!(state(&shell).chat.replying, None);
    assert!(in_composer(&shell), "the caret is not lost with the answer");
}
