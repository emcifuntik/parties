//! Headless tests of what a person does with the messages of a chat.

mod common;

use common::{Harness, close};
use lurq::app::events::MouseButton;
use parties_ui::{
    Command,
    fixtures::MESSAGE_SARA,
    model::{
        Chat, ChatItem, ConfirmAction, Delivery, Message, MessageId, Prompt, ReactionKind,
        ToastKind,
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
    assert_eq!(menu.2, 208.0);
    assert!(close(menu.3, 12.0 + 5.0 * 34.0 + 9.0 + 34.0));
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
            .find(|reaction| reaction.kind == ReactionKind::Fire)
            .map(|reaction| (reaction.count, reaction.mine))
    };
    assert_eq!(fire(&shell), Some((2, false)));
    right_press(&mut shell, "message-3");
    shell.click("message-menu-fire");
    assert_eq!(fire(&shell), Some((3, true)));
    shell.model.dispatch(Command::React {
        message: MESSAGE_SARA,
        kind: ReactionKind::Fire,
    });
    assert_eq!(fire(&shell), Some((2, false)));

    // The first reaction of its kind starts a chip; taking it away again
    // leaves none.
    let first = MessageId(1);
    assert!(message(&shell, first).reactions.is_empty());
    let thumbs_up = Command::React {
        message: first,
        kind: ReactionKind::ThumbsUp,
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
    right_press(&mut shell, "message-1");
    shell.click("message-menu-pin");
    assert!(message(&shell, MessageId(1)).pinned);
    assert!(shell.exists("message-1-pinned"));
    let state = shell.model.snapshot();
    let toast = state.toasts.last().expect("a notice of the pin");
    assert_eq!(
        (&toast.kind, toast.text.as_str()),
        (&ToastKind::Done, "Message pinned")
    );
    shell.model.dispatch(Command::TogglePin(MessageId(1)));
    assert!(!message(&shell, MessageId(1)).pinned);

    // Without the permission nothing is pinned, and the menu has no row
    // for it.
    let mut state = shell.model.snapshot();
    state.chat.can_moderate = false;
    shell.model.apply(state);
    shell.model.dispatch(Command::TogglePin(MessageId(1)));
    assert!(!message(&shell, MessageId(1)).pinned);
    shell.pass();
    right_press(&mut shell, "message-1");
    assert!(!shell.exists("message-menu-pin"));
    assert!(!shell.exists("message-menu-delete"));
    assert!(close(shell.bounds("message-menu").3, 12.0 + 4.0 * 34.0));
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
    shell.model.apply(state);
    shell.pass();
    assert!(shell.exists(&retry));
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
