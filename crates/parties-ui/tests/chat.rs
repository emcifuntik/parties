//! Headless tests of what a person does with the messages of a chat.

mod common;

use common::{Harness, close};
use lurq::app::events::MouseButton;
use parties_ui::{
    Command,
    fixtures::{ATTACHMENT_CAPTURE, MESSAGE_SARA},
    model::{
        Attachment, Chat, ChatDrawer, ChatItem, ConfirmAction, Delivery, Message, MessageId,
        Prompt, Reaction, ToastKind, Transfer,
    },
    view_model::ComposerMode,
};

fn chat(shell: &Harness) -> Chat {
    shell.model.snapshot().chat
}

fn message(shell: &Harness, id: MessageId) -> Message {
    chat(shell)
        .message(id)
        .unwrap_or_else(|| panic!("message {} is in the chat", id.0))
        .clone()
}

fn messages(shell: &Harness) -> Vec<MessageId> {
    chat(shell)
        .items
        .iter()
        .filter_map(|item| match item {
            ChatItem::Message(entry) => Some(entry.id),
            _ => None,
        })
        .collect()
}

/// Writes `text` into the composer and sends it. Gives the id of the
/// newest message.
fn send(shell: &mut Harness, text: &str) -> MessageId {
    shell.model.draft_signal().set(text.to_owned());
    shell.model.dispatch(Command::SendDraft);
    shell.pass();
    *messages(shell).last().expect("the chat has messages")
}

fn right_press(shell: &mut Harness, id: &str) {
    let (x, y, width, height) = shell.bounds(id);
    let (x, y) = (x + width / 2.0, y + height / 2.0);
    shell.tree.mouse_move(x, y);
    shell.tree.mouse_down(x, y, MouseButton::Right);
    shell.tree.mouse_up(x, y, MouseButton::Right);
    shell.pass();
}

#[test]
fn a_right_press_opens_the_menu_of_a_message() {
    let mut shell = Harness::new();
    assert!(!shell.exists("message-menu"));
    right_press(&mut shell, "message-3");
    assert_eq!(chat(&shell).menu, Some(MESSAGE_SARA));

    // Someone else's message, in a party the user moderates: no "Edit",
    // but it can be pinned and deleted.
    let menu = shell.bounds("message-menu");
    assert_eq!(menu.2, 224.0);
    // Six rows, a rule and "Delete": "Add reaction" is one of them.
    assert!(close(menu.3, 12.0 + 6.0 * 34.0 + 9.0 + 34.0));
    assert!(shell.exists("message-menu-react"));
    assert!(!shell.exists("message-menu-edit"));
    assert!(shell.exists("message-menu-pin"));
    assert!(shell.exists("message-menu-delete"));
    // It hangs from the text of the message, under it or above it.
    let row = shell.bounds("message-3");
    assert!(close(menu.0, row.0 + 48.0));
    assert!(
        close(menu.1, row.1 + row.3 + 4.0) || close(menu.1 + menu.3 + 4.0, row.1),
        "the menu is at {menu:?}, the message at {row:?}"
    );

    // A press elsewhere closes it and does nothing else.
    shell.tree.mouse_down(700.0, 30.0, MouseButton::Left);
    shell.tree.mouse_up(700.0, 30.0, MouseButton::Left);
    shell.pass();
    assert_eq!(chat(&shell).menu, None);
    assert!(!shell.exists("message-menu"));

    // The user's own message has "Edit" as well.
    let own = send(&mut shell, "Mine");
    right_press(&mut shell, &format!("message-{}", own.0));
    assert!(shell.exists("message-menu-edit"));
}

#[test]
fn a_reply_refers_to_the_message_it_answers() {
    let mut shell = Harness::new();
    right_press(&mut shell, "message-3");
    shell.click("message-menu-reply");
    assert_eq!(chat(&shell).menu, None);
    let ComposerMode::Replying(reply) = shell.model.composer_mode() else {
        panic!("the composer answers a message");
    };
    assert_eq!(
        (reply.message, reply.author.as_str()),
        (MESSAGE_SARA, "Sara")
    );
    assert_eq!(shell.text("composer-mode-label"), "Replying to Sara");
    // The bar is above the field, and the field kept its place at the
    // bottom of the panel.
    let (bar, field) = (shell.bounds("composer-mode"), shell.bounds("composer"));
    assert!(close(bar.1 + bar.3, field.1));
    assert_eq!(field.1 + field.3, 900.0 - 12.0 - 16.0);

    let sent = send(&mut shell, "On it");
    let answer = message(&shell, sent);
    assert!(answer.mine);
    assert_eq!(
        answer.reply_to.map(|reference| reference.author),
        Some("Sara".to_owned())
    );
    assert_eq!(shell.model.composer_mode(), ComposerMode::Writing);
    assert!(!shell.exists("composer-mode"));

    // The cross gives the answer up and keeps what was written.
    shell.model.dispatch(Command::ReplyTo(MESSAGE_SARA));
    shell.model.draft_signal().set("half a thought".to_owned());
    shell.pass();
    shell.click("composer-mode-cancel");
    assert_eq!(shell.model.composer_mode(), ComposerMode::Writing);
    assert_eq!(shell.model.snapshot().draft, "half a thought");
    let plain = send(&mut shell, "No reference");
    assert_eq!(message(&shell, plain).reply_to, None);

    // A message that is not there cannot be answered.
    shell.model.dispatch(Command::ReplyTo(MessageId(424_242)));
    assert_eq!(shell.model.composer_mode(), ComposerMode::Writing);
}

#[test]
fn the_users_own_message_is_changed_in_the_composer() {
    let mut shell = Harness::new();
    let own = send(&mut shell, "frist");
    let count = messages(&shell).len();
    assert!(!message(&shell, own).edited);

    right_press(&mut shell, &format!("message-{}", own.0));
    shell.click("message-menu-edit");
    assert_eq!(shell.model.composer_mode(), ComposerMode::Editing);
    assert_eq!(shell.model.snapshot().draft, "frist");
    assert_eq!(shell.text("composer-mode-label"), "Editing your message");

    // Sending now changes the message; no new one appears.
    assert_eq!(send(&mut shell, "first"), own);
    let edited = message(&shell, own);
    assert_eq!((edited.text.as_str(), edited.edited), ("first", true));
    assert_eq!(messages(&shell).len(), count);
    assert!(shell.exists(&format!("message-{}-edited", own.0)));
    assert_eq!(shell.model.composer_mode(), ComposerMode::Writing);

    // Giving up keeps the message and empties the composer.
    shell.model.dispatch(Command::EditMessage(own));
    shell.model.draft_signal().set("something else".to_owned());
    shell.model.dispatch(Command::CancelEdit);
    assert_eq!(message(&shell, own).text, "first");
    assert_eq!(shell.model.snapshot().draft, "");

    // Sending the same text again is not an edit.
    let untouched = send(&mut shell, "as it is");
    shell.model.dispatch(Command::EditMessage(untouched));
    shell.model.dispatch(Command::SendDraft);
    assert!(!message(&shell, untouched).edited);

    // Nobody edits what someone else wrote.
    shell.model.dispatch(Command::EditMessage(MESSAGE_SARA));
    assert_eq!(shell.model.composer_mode(), ComposerMode::Writing);
    assert_eq!(shell.model.snapshot().draft, "");
}

#[test]
fn a_reaction_is_added_and_taken_away() {
    let mut shell = Harness::new();
    let fire = |shell: &Harness| {
        message(shell, MESSAGE_SARA)
            .reactions
            .into_iter()
            .find(|reaction| reaction.emoji == Reaction::FIRE)
            .map(|reaction| (reaction.count, reaction.mine))
    };
    assert_eq!(fire(&shell), Some((2, false)));
    right_press(&mut shell, "message-3");
    shell.click("message-menu-fire");
    assert_eq!(fire(&shell), Some((3, true)));
    shell.model.dispatch(Command::React {
        message: MESSAGE_SARA,
        emoji: Reaction::FIRE.to_owned(),
    });
    assert_eq!(fire(&shell), Some((2, false)));

    // The first reaction of its kind starts a chip; taking it away again
    // leaves none.
    let first = MessageId(1);
    assert!(message(&shell, first).reactions.is_empty());
    let thumbs_up = Command::React {
        message: first,
        emoji: Reaction::THUMBS_UP.to_owned(),
    };
    shell.model.dispatch(thumbs_up.clone());
    let reactions = message(&shell, first).reactions;
    assert_eq!(reactions.len(), 1);
    assert_eq!((reactions[0].count, reactions[0].mine), (1, true));
    shell.model.dispatch(thumbs_up);
    assert!(message(&shell, first).reactions.is_empty());
}

#[test]
fn a_message_is_pinned_where_the_user_may() {
    let mut shell = Harness::new();
    right_press(&mut shell, "message-4");
    shell.click("message-menu-pin");
    assert!(message(&shell, MessageId(4)).pinned);
    assert!(shell.exists("message-4-pinned"));
    let state = shell.model.snapshot();
    let toast = state.toasts.last().expect("a notice of the pin");
    assert_eq!(
        (&toast.kind, toast.text.as_str()),
        (&ToastKind::Done, "Message pinned")
    );
    shell.model.dispatch(Command::TogglePin(MessageId(4)));
    assert!(!message(&shell, MessageId(4)).pinned);

    // Without the permission nothing is pinned, and the menu has no row
    // for it.
    let mut state = shell.model.snapshot();
    state.chat.can_moderate = false;
    shell.model.apply(state);
    shell.model.dispatch(Command::TogglePin(MessageId(4)));
    assert!(!message(&shell, MessageId(4)).pinned);
    shell.pass();
    right_press(&mut shell, "message-4");
    assert!(!shell.exists("message-menu-pin"));
    assert!(!shell.exists("message-menu-delete"));
    assert!(close(shell.bounds("message-menu").3, 12.0 + 5.0 * 34.0));
}

#[test]
fn deleting_a_message_asks_first() {
    let mut shell = Harness::new();
    let before = messages(&shell);
    right_press(&mut shell, "message-4");
    shell.click("message-menu-delete");
    let Some(Prompt::Confirm(confirm)) = shell.model.snapshot().prompt else {
        panic!("deleting asks first");
    };
    assert_eq!(confirm.action, ConfirmAction::DeleteMessage(MessageId(4)));
    assert_eq!(messages(&shell), before);
    shell.click("prompt-cancel");
    assert_eq!(messages(&shell), before);

    // An answer that was being written to it has nothing to refer to
    // once it is gone.
    shell.model.dispatch(Command::ReplyTo(MessageId(4)));
    shell
        .model
        .dispatch(Command::AskDeleteMessage(MessageId(4)));
    shell.pass();
    shell.click("prompt-accept");
    assert!(!messages(&shell).contains(&MessageId(4)));
    assert!(!shell.exists("message-4"));
    assert_eq!(shell.model.composer_mode(), ComposerMode::Writing);

    // Someone else's message is not the user's to delete where they do
    // not moderate; their own always is.
    let own = send(&mut shell, "Mine to delete");
    let mut state = shell.model.snapshot();
    state.chat.can_moderate = false;
    shell.model.apply(state);
    shell
        .model
        .dispatch(Command::AskDeleteMessage(MessageId(5)));
    assert_eq!(shell.model.snapshot().prompt, None);
    shell.model.dispatch(Command::AskDeleteMessage(own));
    shell.model.dispatch(Command::AcceptPrompt);
    assert!(!messages(&shell).contains(&own));
    assert!(messages(&shell).contains(&MessageId(5)));
}

#[test]
fn older_messages_are_loaded_above_the_first() {
    let mut shell = Harness::new();
    let before = messages(&shell);
    assert!(chat(&shell).has_older);
    shell.model.dispatch(Command::LoadOlderMessages);
    shell.pass();
    let after = messages(&shell);
    assert_eq!(after.len(), before.len() + 2);
    assert_eq!(after[2..], before[..]);
    // The start of the channel: nothing more to load, and no row for it.
    assert!(!chat(&shell).has_older);
    assert!(!shell.exists("chat-load-older"));
    shell.model.dispatch(Command::LoadOlderMessages);
    assert_eq!(messages(&shell).len(), after.len());
}

#[test]
fn the_line_under_the_messages_says_who_is_typing() {
    let mut shell = Harness::new();
    assert!(!shell.exists("chat-typing"));
    let field = shell.bounds("composer");

    for (typing, line) in [
        (vec!["Sara"], "Sara is typing\u{2026}"),
        (vec!["Sara", "ivan"], "Sara and ivan are typing\u{2026}"),
        (
            vec!["Sara", "ivan", "Maks"],
            "Several people are typing\u{2026}",
        ),
    ] {
        let mut state = shell.model.snapshot();
        state.chat.typing = typing.into_iter().map(str::to_owned).collect();
        shell.model.apply(state);
        shell.pass();
        assert_eq!(shell.text("chat-typing"), line);
        // The composer does not move for it.
        assert_eq!(shell.bounds("composer"), field);
    }
}

#[test]
fn a_message_the_party_did_not_take_can_be_sent_again() {
    let mut shell = Harness::new();
    let own = send(&mut shell, "Through a tunnel");
    let retry = format!("message-{}-retry", own.0);
    assert!(!shell.exists(&retry));

    let mut state = shell.model.snapshot();
    state
        .chat
        .message_mut(own)
        .expect("the message was sent")
        .delivery = Delivery::Failed;
    shell.model.apply(state.clone());
    shell.pass();
    assert!(shell.exists(&retry));
    // Nothing was said about why: the row says that much.
    let failure = format!("message-{}-failure", own.0);
    assert_eq!(shell.text(&failure), "Not sent");
    // What the party said is on the row itself, behind "Not sent".
    state
        .chat
        .message_mut(own)
        .expect("the message was sent")
        .failure = "This channel is in slow mode. You can write again in 4 s.".to_owned();
    shell.model.apply(state);
    shell.pass();
    assert_eq!(
        shell.text(&failure),
        "Not sent. This channel is in slow mode. You can write again in 4 s."
    );
    shell.click(&retry);
    assert_eq!(message(&shell, own).delivery, Delivery::Sent);
    assert!(!shell.exists(&retry));
}

#[test]
fn copying_a_message_says_so() {
    let mut shell = Harness::new();
    right_press(&mut shell, "message-2");
    shell.click("message-menu-copy");
    let state = shell.model.snapshot();
    assert_eq!(
        state.toasts.last().map(|toast| toast.text.as_str()),
        Some("Message copied")
    );
    assert_eq!(state.chat.menu, None);
}

/// How far saving the fixture's file got.
fn capture(shell: &Harness) -> Transfer {
    message(shell, MessageId(2))
        .attachments
        .into_iter()
        .find_map(|attachment| match attachment {
            Attachment::File { id, download, .. } if id == ATTACHMENT_CAPTURE => Some(download),
            _ => None,
        })
        .expect("the message has the file")
}

#[test]
fn a_file_of_a_message_is_saved_with_its_button() {
    let mut shell = Harness::new();
    assert_eq!(capture(&shell), Transfer::Idle);
    assert_eq!(shell.text("attachment-1-detail"), "4.2 KB");

    shell.click("attachment-1-download");
    assert_eq!(capture(&shell), Transfer::Done);
    assert_eq!(
        shell.text("attachment-1-detail"),
        "4.2 KB \u{b7} on this device"
    );
    assert!(shell.has_class("attachment-1-download", "done"));
    assert_eq!(
        shell
            .model
            .snapshot()
            .toasts
            .last()
            .map(|toast| toast.text.clone()),
        Some("Saved to Downloads".to_owned())
    );
    // It is there: another press asks for nothing.
    let toasts = shell.model.snapshot().toasts.len();
    shell.click("attachment-1-download");
    assert_eq!(shell.model.snapshot().toasts.len(), toasts);

    // On its way the card says how far, and a press stops it.
    let set = |shell: &mut Harness, transfer: Transfer| {
        let mut state = shell.model.snapshot();
        for attachment in &mut state
            .chat
            .message_mut(MessageId(2))
            .expect("the message is there")
            .attachments
        {
            if let Attachment::File { download, .. } = attachment {
                *download = transfer;
            }
        }
        shell.model.apply(state);
        shell.pass();
    };
    set(&mut shell, Transfer::Running(35));
    assert_eq!(shell.text("attachment-1-detail"), "4.2 KB \u{b7} 35%");
    assert!(shell.has_class("attachment-1-download", "running"));
    shell.click("attachment-1-download");
    assert_eq!(capture(&shell), Transfer::Idle);

    // Broken off, it can be asked for again.
    set(&mut shell, Transfer::Failed);
    assert_eq!(shell.text("attachment-1-detail"), "4.2 KB \u{b7} not saved");
    shell.click("attachment-1-download");
    assert_eq!(capture(&shell), Transfer::Done);
}

#[test]
fn files_are_attached_to_the_message_being_written() {
    let mut shell = Harness::new();
    let field = shell.bounds("composer");
    assert!(!shell.exists("composer-uploads"));

    shell.click("composer-attach");
    let uploads = chat(&shell).uploads;
    assert_eq!(uploads.len(), 1);
    assert_eq!(uploads[0].state, Transfer::Done);
    let first = uploads[0].id;
    // The files stand above the field, which stays where it was.
    let row = shell.bounds("composer-uploads");
    assert!(close(row.1 + row.3 + 8.0, field.1));
    assert_eq!(shell.bounds("composer"), field);
    assert_eq!(
        shell.text(&format!("upload-{first}-detail")),
        uploads[0].size
    );
    assert!(shell.has_class("composer-send", "ready"));

    // A file still on its way holds the message back.
    shell.click("composer-attach");
    let uploads = chat(&shell).uploads;
    let second = uploads[1].id;
    assert_eq!(uploads[1].state, Transfer::Running(40));
    assert_eq!(shell.text(&format!("upload-{second}-detail")), "40%");
    assert!(shell.has_class("composer-send", "inert"));
    let count = messages(&shell).len();
    shell.model.draft_signal().set("Two files".to_owned());
    shell.model.dispatch(Command::SendDraft);
    assert_eq!(messages(&shell).len(), count);
    assert_eq!(shell.model.snapshot().draft, "Two files");

    // Taken off, the rest goes out with the text.
    shell.click(&format!("upload-{second}-remove"));
    assert_eq!(chat(&shell).uploads.len(), 1);
    let sent = send(&mut shell, "One file");
    let entry = message(&shell, sent);
    assert_eq!(entry.attachments.len(), 1);
    assert!(matches!(
        &entry.attachments[0],
        Attachment::File { id, download: Transfer::Done, .. } if *id == first
    ));
    assert!(chat(&shell).uploads.is_empty());
    assert!(!shell.exists("composer-uploads"));

    // A file alone is a message.
    shell.click("composer-attach");
    let count = messages(&shell).len();
    shell.model.dispatch(Command::SendDraft);
    assert_eq!(messages(&shell).len(), count + 1);
    let last = *messages(&shell).last().unwrap();
    assert_eq!(message(&shell, last).text, "");
    assert_eq!(message(&shell, last).attachments.len(), 1);
}

#[test]
fn a_message_takes_ten_files_at_most() {
    let shell = Harness::new();
    for _ in 0..Chat::MAX_UPLOADS {
        shell.model.dispatch(Command::AttachFile);
    }
    assert_eq!(chat(&shell).uploads.len(), Chat::MAX_UPLOADS);
    let toasts = shell.model.snapshot().toasts.len();
    shell.model.dispatch(Command::AttachFile);
    assert_eq!(chat(&shell).uploads.len(), Chat::MAX_UPLOADS);
    let state = shell.model.snapshot();
    assert_eq!(state.toasts.len().min(3), (toasts + 1).min(3));
    assert_eq!(
        state.toasts.last().map(|toast| &toast.kind),
        Some(&ToastKind::Failed)
    );
    // Every file got an id of its own.
    let mut ids: Vec<_> = state.chat.uploads.iter().map(|upload| upload.id).collect();
    ids.dedup();
    assert_eq!(ids.len(), Chat::MAX_UPLOADS);
}

#[test]
fn the_pin_of_the_header_lists_the_pinned_messages() {
    let mut shell = Harness::new();
    assert!(!shell.exists("chat-drawer"));
    shell.click("chat-pinned");
    let Some(ChatDrawer::Pinned(pinned)) = chat(&shell).drawer else {
        panic!("the pinned messages are listed");
    };
    // The two messages of the fixture that are pinned, newest first.
    let ids: Vec<_> = pinned.iter().map(|entry| entry.message).collect();
    assert_eq!(ids, [MessageId(2), MessageId(1)]);
    assert!(shell.has_class("chat-pinned", "on"));
    assert_eq!(shell.text("chat-drawer-title"), "Pinned messages");

    // The panel hangs under the header at the right edge of the chat.
    let (panel, drawer) = (shell.bounds("chat-panel"), shell.bounds("chat-drawer"));
    assert_eq!(drawer.2, 380.0);
    assert!(close(drawer.0 + drawer.2, panel.0 + panel.2 - 10.0));
    assert!(close(drawer.1, panel.1 + 52.0 + 6.0));
    assert!(close(drawer.3, 24.0 + 20.0 + 8.0 + 2.0 * 52.0));

    // A press on a message goes to it: the list closes and the message is
    // lit in the chat.
    shell.click("chat-drawer-message-1");
    assert_eq!(chat(&shell).drawer, None);
    assert_eq!(chat(&shell).highlighted, Some(MessageId(1)));
    assert!(shell.has_class("message-1", "highlighted"));
    assert!(!shell.has_class("message-2", "highlighted"));
    assert!(!shell.has_class("chat-pinned", "on"));

    // The button closes its list, and a press beside the panel does too.
    shell.click("chat-pinned");
    shell.click("chat-pinned");
    assert_eq!(chat(&shell).drawer, None);
    shell.click("chat-pinned");
    let composer = shell.bounds("composer");
    shell.tree.mouse_move(composer.0 + 40.0, composer.1 - 40.0);
    shell
        .tree
        .mouse_down(composer.0 + 40.0, composer.1 - 40.0, MouseButton::Left);
    shell
        .tree
        .mouse_up(composer.0 + 40.0, composer.1 - 40.0, MouseButton::Left);
    shell.pass();
    assert_eq!(chat(&shell).drawer, None);

    // What is unpinned leaves the list; with nothing pinned it says so.
    shell.model.dispatch(Command::TogglePin(MessageId(1)));
    shell.model.dispatch(Command::TogglePin(MessageId(2)));
    shell.click("chat-pinned");
    assert_eq!(chat(&shell).drawer, Some(ChatDrawer::Pinned(Vec::new())));
    assert!(shell.exists("chat-drawer-empty"));
}

#[test]
fn the_search_finds_messages_by_their_text() {
    let mut shell = Harness::new();
    shell.click("chat-search");
    let Some(ChatDrawer::Search(search)) = chat(&shell).drawer else {
        panic!("the search is open");
    };
    assert_eq!((search.query.as_str(), search.results), ("", None));
    assert!(shell.has_class("chat-search", "on"));
    // Before the first search the panel is its field.
    assert!(close(shell.bounds("chat-drawer").3, 24.0 + 36.0));
    assert!(!shell.exists("chat-drawer-empty"));

    // Any case, anywhere in the text; newest first.
    shell.model.chat_search_signal().set("  NADIA ".to_owned());
    shell.model.dispatch(Command::RunSearch);
    shell.pass();
    let Some(ChatDrawer::Search(search)) = chat(&shell).drawer else {
        panic!("the search stays open");
    };
    assert_eq!(search.query, "NADIA");
    let found: Vec<_> = search
        .results
        .expect("something was searched")
        .into_iter()
        .map(|entry| entry.message)
        .collect();
    assert_eq!(found, [MessageId(4)]);
    assert!(shell.exists("chat-drawer-message-4"));
    assert!(close(
        shell.bounds("chat-drawer").3,
        24.0 + 36.0 + 8.0 + 52.0
    ));

    // Nothing found says so; an empty field forgets what was found.
    shell
        .model
        .chat_search_signal()
        .set("no such words".to_owned());
    shell.model.dispatch(Command::RunSearch);
    shell.pass();
    assert!(shell.exists("chat-drawer-empty"));
    shell.model.chat_search_signal().set("   ".to_owned());
    shell.model.dispatch(Command::RunSearch);
    shell.pass();
    assert!(!shell.exists("chat-drawer-empty"));
    assert!(matches!(
        chat(&shell).drawer,
        Some(ChatDrawer::Search(search)) if search.results.is_none()
    ));

    // A result leads to its message.
    shell.model.chat_search_signal().set("settings".to_owned());
    shell.model.dispatch(Command::RunSearch);
    shell.pass();
    shell.click("chat-drawer-message-2");
    assert_eq!(chat(&shell).drawer, None);
    assert!(shell.has_class("message-2", "highlighted"));

    // The pin's list takes the place of the search, and the other way
    // round: one list at a time.
    shell.click("chat-search");
    shell.click("chat-pinned");
    assert!(matches!(chat(&shell).drawer, Some(ChatDrawer::Pinned(_))));
    shell.click("chat-search");
    assert!(matches!(chat(&shell).drawer, Some(ChatDrawer::Search(_))));
    // It opens empty each time.
    assert_eq!(shell.model.chat_search_signal().get_untracked(), "");
}
