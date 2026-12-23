//! Headless tests of mentions: the list of names the composer shows while
//! one is written, driven with the keys a person presses; the mark of a
//! message that names the user; the count on a channel row. And of the
//! picture of an image in a message.

mod common;

use common::{Harness, close};
use parties_ui::{
    Command,
    fixtures::{self, ATTACHMENT_SCOREBOARD, Pictures},
    model::{
        Attachment, ChatItem, MentionPicker, MentionQuery, MentionTarget, ShellState, Transfer,
    },
};

/// Presses and releases a key, as a keyboard does.
fn press(shell: &mut Harness, key: &str) {
    shell
        .tree
        .key_down(key.to_owned(), key.to_owned(), false, false, false);
    shell
        .tree
        .key_up(key.to_owned(), key.to_owned(), false, false, false);
    shell.pass();
}

/// Types `text` into whatever has the keyboard, a key at a time.
fn type_text(shell: &mut Harness, text: &str) {
    for key in text.chars() {
        press(shell, &key.to_string());
    }
}

fn state(shell: &Harness) -> ShellState {
    shell.model.snapshot()
}

/// The names the list shows, in its order.
fn listed(shell: &Harness) -> Vec<String> {
    state(shell)
        .mention
        .map(|picker| picker.rows)
        .unwrap_or_default()
        .into_iter()
        .map(|row| row.name)
        .collect()
}

fn last_message(shell: &Harness) -> String {
    state(shell)
        .chat
        .items
        .iter()
        .rev()
        .find_map(|item| match item {
            ChatItem::Message(message) => Some(message.text.clone()),
            _ => None,
        })
        .expect("the chat has messages")
}

/// The window on the chat with the keyboard in the composer.
fn writing() -> Harness {
    let mut shell = Harness::new();
    // The frame of the design has a draft: these tests write their own.
    shell.model.draft_signal().set(String::new());
    shell.pass();
    shell.click("composer-input");
    shell
}

#[test]
fn an_at_sign_opens_the_list_and_what_is_typed_narrows_it() {
    let mut shell = writing();
    assert!(!shell.exists("mention-list"));
    // Text that is no mention asks nobody anything.
    type_text(&mut shell, "hi ");
    assert_eq!(state(&shell).mention, None);

    type_text(&mut shell, "@");
    assert_eq!(state(&shell).draft, "hi @");
    // As many names as the list has room for, by name; not the user.
    let names = listed(&shell);
    assert_eq!(names.len(), MentionPicker::MAX_ROWS);
    assert_eq!(names[0], "IceTroll");
    assert!(!names.contains(&state(&shell).me.name));
    assert!(shell.exists("mention-list"));
    assert!(shell.has_class("mention-row-0", "chosen"));
    assert_eq!(shell.text("mention-row-0-name"), "IceTroll");

    // The list stands over the messages, its bottom edge a little above
    // the composer, at the composer's left edge: nothing moved for it.
    let (list, field) = (shell.bounds("mention-list"), shell.bounds("composer"));
    assert_eq!(list.2, 320.0);
    assert!(close(list.0, field.0));
    assert!(close(list.1 + list.3, field.1 - 4.0), "{list:?} {field:?}");
    assert!(close(list.3, 8.0 * 36.0 + 12.0));
    assert_eq!(field.1 + field.3, 900.0 - 12.0 - 16.0);

    // What is typed narrows it, whatever its case.
    type_text(&mut shell, "MA");
    assert_eq!(listed(&shell), ["Maks", "Maya"]);
    let list = shell.bounds("mention-list");
    assert!(close(list.3, 2.0 * 36.0 + 12.0));
    assert!(close(list.1 + list.3, field.1 - 4.0));
    // A text that finds nobody: no list, and typing on asks no more.
    type_text(&mut shell, "q");
    assert!(listed(&shell).is_empty());
    assert!(!shell.exists("mention-list"));
    let asked = state(&shell).mention.expect("what was asked");
    type_text(&mut shell, "rs");
    assert_eq!(state(&shell).mention, Some(asked));
    assert_eq!(state(&shell).draft, "hi @MAqrs");
    // Taking the letters back finds them again.
    for _ in 0..3 {
        press(&mut shell, "Backspace");
    }
    assert_eq!(listed(&shell), ["Maks", "Maya"]);
    // A space after the sign is no mention, and neither is no sign.
    for _ in 0..2 {
        press(&mut shell, "Backspace");
    }
    assert_eq!(listed(&shell).len(), MentionPicker::MAX_ROWS);
    press(&mut shell, "Backspace");
    assert_eq!(state(&shell).mention, None);
    assert!(!shell.exists("mention-list"));
}

#[test]
fn the_arrow_keys_move_the_choice_and_enter_or_tab_take_it() {
    let mut shell = writing();
    let before = state(&shell).chat.items.len();
    type_text(&mut shell, "@ma");
    press(&mut shell, "ArrowDown");
    assert_eq!(state(&shell).mention.map(|picker| picker.selected), Some(1));
    assert!(shell.has_class("mention-row-1", "chosen"));
    assert!(!shell.has_class("mention-row-0", "chosen"));
    // Past the last row is the first again, and before the first the
    // last.
    press(&mut shell, "ArrowDown");
    assert!(shell.has_class("mention-row-0", "chosen"));
    press(&mut shell, "ArrowUp");
    assert!(shell.has_class("mention-row-1", "chosen"));

    // Enter takes the name: it does not send the message.
    press(&mut shell, "Enter");
    assert_eq!(state(&shell).draft, "@Maya ");
    assert!(listed(&shell).is_empty());
    assert!(!shell.exists("mention-list"));
    assert_eq!(state(&shell).chat.items.len(), before);

    // The caret stands behind the name: typing goes on there, and the
    // list does not come back for it.
    type_text(&mut shell, "and @");
    type_text(&mut shell, "sa");
    assert_eq!(listed(&shell), ["Sara"]);
    press(&mut shell, "Tab");
    assert_eq!(state(&shell).draft, "@Maya and @Sara ");
    type_text(&mut shell, "look");
    assert_eq!(state(&shell).draft, "@Maya and @Sara look");
    assert!(!shell.exists("mention-list"));

    // Now Enter sends.
    press(&mut shell, "Enter");
    assert_eq!(state(&shell).draft, "");
    assert_eq!(last_message(&shell), "@Maya and @Sara look");
    assert_eq!(state(&shell).chat.items.len(), before + 1);
}

#[test]
fn a_name_is_put_where_the_mention_is_written_in_the_middle_of_a_text() {
    let mut shell = writing();
    type_text(&mut shell, "hello world");
    for _ in 0.." world".len() {
        press(&mut shell, "ArrowLeft");
    }
    // The caret is behind "hello": the mention is written there.
    type_text(&mut shell, " @sa");
    assert_eq!(state(&shell).draft, "hello @sa world");
    assert_eq!(
        state(&shell).mention.map(|picker| picker.query),
        Some(MentionQuery {
            start: 6,
            text: "sa".to_owned()
        })
    );
    press(&mut shell, "Tab");
    assert_eq!(state(&shell).draft, "hello @Sara world");
    // The caret is behind the name, before what followed.
    type_text(&mut shell, "x");
    assert_eq!(state(&shell).draft, "hello @Sara xworld");
    // Moving the caret away from a mention closes its list, and back
    // into one opens it.
    type_text(&mut shell, " @k");
    assert_eq!(listed(&shell), ["Kai", "Maks"]);
    press(&mut shell, "Home");
    assert_eq!(state(&shell).mention, None);
    press(&mut shell, "End");
    assert!(listed(&shell).is_empty(), "nobody is called \"kworld\"");
    assert!(!shell.exists("mention-list"));
}

#[test]
fn escape_closes_the_list_and_the_text_stays() {
    let mut shell = writing();
    type_text(&mut shell, "@ma");
    assert!(shell.exists("mention-list"));
    press(&mut shell, "Escape");
    assert!(!shell.exists("mention-list"));
    assert_eq!(state(&shell).draft, "@ma");
    // The keyboard is still the composer's, and the list stays closed for
    // this mention.
    type_text(&mut shell, "k");
    assert_eq!(state(&shell).draft, "@mak");
    assert!(!shell.exists("mention-list"));
    // Another mention has its list.
    type_text(&mut shell, " @li");
    assert_eq!(listed(&shell), ["Liam"]);
    // A press in the text moves the caret: at the start of the text no
    // mention is being written. A press elsewhere takes the keyboard
    // away, and the list with it.
    let field = shell.bounds("composer-input");
    shell
        .tree
        .mouse_move(field.0 + 1.0, field.1 + field.3 / 2.0);
    shell.tree.mouse_down(
        field.0 + 1.0,
        field.1 + field.3 / 2.0,
        lurq::app::events::MouseButton::Left,
    );
    shell.tree.mouse_up(
        field.0 + 1.0,
        field.1 + field.3 / 2.0,
        lurq::app::events::MouseButton::Left,
    );
    shell.pass();
    assert_eq!(state(&shell).mention, None);
    assert!(!shell.exists("mention-list"));
    press(&mut shell, "End");
    assert_eq!(listed(&shell), ["Liam"]);
    shell.click("chat-title");
    assert_eq!(state(&shell).mention, None);
    assert!(!shell.exists("mention-list"));
    shell.click("composer-input");
    press(&mut shell, "End");
    assert_eq!(listed(&shell), ["Liam"]);
    // Sending closes it, and so does leaving the channel.
    shell.model.dispatch(Command::SendDraft);
    shell.pass();
    assert_eq!(state(&shell).mention, None);
    type_text(&mut shell, "@");
    assert!(shell.exists("mention-list"));
    shell.click("channel-1");
    assert_eq!(state(&shell).mention, None);
    assert!(!shell.exists("mention-list"));
}

#[test]
fn a_press_on_a_row_takes_it() {
    let mut shell = writing();
    let messages = state(&shell).chat.items.len();
    type_text(&mut shell, "@");
    shell.click("mention-row-2");
    assert_eq!(state(&shell).draft, "@Kai ");
    assert!(listed(&shell).is_empty());
    assert!(!shell.exists("mention-list"));
    // The press was the list's: no message under it took it, and nothing
    // was sent.
    assert_eq!(state(&shell).chat.menu, None);
    assert_eq!(state(&shell).chat.items.len(), messages);
    // The keyboard stayed in the composer, with the caret behind the name.
    type_text(&mut shell, "ok");
    assert_eq!(state(&shell).draft, "@Kai ok");
    // Everyone is offered where the user may mention everyone.
    shell.model.draft_signal().set("@every".to_owned());
    shell
        .model
        .dispatch(Command::SetMentionQuery(MentionQuery::at("@every", 6)));
    shell.pass();
    let rows = state(&shell).mention.expect("the list").rows;
    assert_eq!(
        rows.iter()
            .map(|row| (row.target, row.detail.as_str()))
            .collect::<Vec<_>>(),
        [(MentionTarget::Everyone, "Everyone in this channel")]
    );
    shell.click("mention-row-0");
    assert_eq!(state(&shell).draft, "@everyone ");
}

#[test]
fn a_message_that_names_the_user_is_marked_and_a_channel_counts_its_mentions() {
    let mut fixture = fixtures::glass_shell(&Pictures::none());
    let plain = fixture.text_channels[2].id;
    let named = fixture.text_channels[0].id;
    fixture.text_channels[0].unread = true;
    fixture.text_channels[0].mentions = 3;
    let mut marked = 0;
    for item in &mut fixture.chat.items {
        if let ChatItem::Message(message) = item
            && message.author == "Maks"
        {
            message.mentions_me = true;
            marked = message.id.0;
        }
    }
    let mut shell = Harness::with(fixture);

    // The count stands where the dot stands, in place of it.
    let badge = format!("channel-{}-mentions", named.0);
    let number = format!("{badge}-count");
    assert_eq!(shell.text(&number), "3");
    assert!(!shell.exists(&format!("channel-{}-unread", named.0)));
    let (row, count) = (
        shell.bounds(&format!("channel-{}", named.0)),
        shell.bounds(&badge),
    );
    assert_eq!((count.2, count.3), (18.0, 18.0));
    assert!(close(count.0 + count.2, row.0 + row.2 - 8.0));
    assert!(close(count.1 + count.3 / 2.0, row.1 + row.3 / 2.0));
    // A channel that is only unread keeps its dot.
    assert!(shell.exists(&format!("channel-{}-unread", plain.0)));
    assert!(!shell.exists(&format!("channel-{}-mentions", plain.0)));

    // The message is marked, and no other is.
    assert!(shell.has_class(&format!("message-{marked}"), "mentions-me"));
    assert!(!shell.has_class("message-3", "mentions-me"));

    // Many mentions are "99+", in a badge that grew with its text.
    let mut many = state(&shell);
    many.text_channels[0].mentions = 250;
    shell.model.apply(many);
    shell.pass();
    assert_eq!(shell.text(&number), "99+");
    assert!(shell.bounds(&badge).2 > 18.0);
}

#[test]
fn the_picture_of_an_image_saves_its_file_on_a_press() {
    let mut shell = Harness::new();
    let frame = format!("attachment-{ATTACHMENT_SCOREBOARD}");
    let detail = format!("attachment-{ATTACHMENT_SCOREBOARD}-detail");
    // The frame of the design: 248 by 140.
    let bounds = shell.bounds(&frame);
    assert_eq!((bounds.2, bounds.3), (248.0, 140.0));
    assert_eq!(shell.text(&detail), "1.4 MB");
    let saved = |shell: &Harness| {
        state(shell)
            .chat
            .items
            .iter()
            .find_map(|item| match item {
                ChatItem::Message(message) => {
                    message.attachments.iter().find_map(|file| match file {
                        Attachment::Image { id, download, .. } if *id == ATTACHMENT_SCOREBOARD => {
                            Some(*download)
                        }
                        _ => None,
                    })
                }
                _ => None,
            })
            .expect("the picture")
    };
    assert_eq!(saved(&shell), Transfer::Idle);
    shell.click(&frame);
    assert_eq!(saved(&shell), Transfer::Done);
    assert_eq!(shell.text(&detail), "1.4 MB \u{b7} on this device");
    assert!(shell.has_class(&frame, "done"));
}
