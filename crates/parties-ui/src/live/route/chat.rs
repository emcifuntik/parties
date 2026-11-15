//! The chat: what its commands ask of the engine, what the window does
//! about the answers, and what follows the chat on show without a command.
//!
//! # Which chat is open
//!
//! The window shows one chat: the text channel selected in the party in
//! front ([`wanted_chat`]). That one is open in the engine and no other:
//! the driver opens it when it comes on show and closes the one that was.
//! A chat that is closed costs nothing, its unread marker stays current
//! from the events of the party, and opening it again fetches one page. A
//! draft belongs to the channel it was typed in, so leaving a channel drops
//! the uploads of its draft with its text.
//!
//! # What "read" means
//!
//! The window is not told how far the list of messages is scrolled. The
//! panel follows the newest message whenever a row is added, so what is on
//! show is the newest end of the window. A chat is therefore read up to its
//! newest message when all of this holds ([`in_view`]): the window is on
//! the party, on its chat and not on its settings or a room; somebody looks
//! at the window (the shell says so, `LiveCore::set_attended`); the first
//! page is there; and the window reaches the newest message of the channel,
//! which it does not after paging far back or after a jump to an old
//! message.
//!
//! The "new messages" rule lies under the message the user had read when
//! the chat came into view, until they write or leave: reading on does not
//! move it away from under their eyes.

use parties_core::limits::MAX_UNSENT_MESSAGES;
use parties_core::{ChatError, Delivery, RequestError, TransferKind, TransferStatus};
use parties_perm::Permissions;
use parties_proto::v2;

use super::super::effect::{ChatAsk, ChatCall, ChatDone, ChatKey, Effect};
use super::super::project::{
    chat_permissions, download_of, emoji_of, reply_draft, selected_channel, shown_reactions,
    shown_text,
};
use super::super::source::{ChatData, PartyData, SessionSource, Sources};
use super::super::text;
use super::super::view::{ChatSeen, Drawer, ViewState};
use super::{confirm, copy, front};
use crate::commands::Command;
use crate::model::{CenterView, Chat, ConfirmAction, MessageId, PartyId, ReactionKind, View};

/// The chat the window shows: the text channel selected in the party in
/// front. It is the one chat the engine has open.
pub fn wanted_chat(view: &ViewState, sources: &Sources) -> Option<ChatKey> {
    let (party, session) = front(view, sources)?;
    let channel = selected_channel(sources, view, party, &session.data)?;
    Some(ChatKey {
        session: session.key,
        party,
        channel,
    })
}

/// The chat on show with its session, and its window once the engine has
/// opened it.
fn shown<'a>(
    view: &ViewState,
    sources: &'a Sources,
) -> Option<(ChatKey, &'a SessionSource, Option<&'a ChatData>)> {
    let chat = wanted_chat(view, sources)?;
    let (_, session) = front(view, sources)?;
    Some((chat, session, session.data.chats.get(&chat.channel)))
}

fn call(chat: ChatKey, call: ChatCall) -> Effect {
    Effect::Chat(Box::new(ChatAsk { chat, call }))
}

/// Whether the chat of the party in front is what the user looks at: the
/// window is on the party, on its chat and not on its settings or a room,
/// and somebody looks at the window. See "Chat, files and pictures" in the
/// documentation of [`crate::live`].
pub fn in_view(view: &ViewState, data: &PartyData) -> bool {
    view.attended
        && view.onboarding.is_none()
        && view.party_settings.is_none()
        // A room is in the middle only while the user is in one.
        && (view.center == CenterView::Chat || data.own_room().is_none())
        && view
            .front
            .is_some_and(|party| view.view == View::Party(PartyId(party)))
}

/// Follows the chat on show after every turn: forgets what belonged to the
/// chat that was left, decides where the "new messages" rule goes when the
/// chat comes into view, and tells the engine how far the user has read.
pub fn chat_upkeep(view: &mut ViewState, sources: &Sources) -> Vec<Effect> {
    let wanted = wanted_chat(view, sources);
    if view.chat_seen.map(|seen| seen.chat) != wanted {
        if view.chat_seen.is_some() {
            view.leave_chat();
        }
        view.chat_seen = wanted.map(|chat| ChatSeen {
            chat,
            arrived: false,
            read_line: None,
            marked: 0,
        });
    }
    let Some((chat, session, window)) = shown(view, sources) else {
        return Vec::new();
    };
    let looked_at = in_view(view, &session.data);
    let Some(seen) = &mut view.chat_seen else {
        return Vec::new();
    };
    if !looked_at {
        // What arrives now is new when the user comes back.
        seen.arrived = false;
        return Vec::new();
    }
    let Some(window) = window.filter(|window| window.loaded) else {
        return Vec::new();
    };
    let read = session
        .data
        .read_states
        .get(chat.channel)
        .map_or(0, |marker| marker.last_read_id);
    let newest = window.newest_id().unwrap_or(0);
    if !seen.arrived {
        seen.arrived = true;
        // A channel the user never read has no place for the rule: all of
        // it is new.
        seen.read_line = (read != 0 && newest > read).then_some(read);
    }
    if window.has_newer || newest <= read || newest <= seen.marked {
        return Vec::new();
    }
    seen.marked = newest;
    vec![call(chat, ChatCall::MarkRead(newest))]
}

/// What a change of the sessions makes the window say about the chat and
/// its files: a message that was not delivered, a file that did not get
/// through, a file that was saved. Each is said once, when it happens, not
/// with every projection of the row.
pub fn chat_changed(view: &mut ViewState, before: &[SessionSource], after: &Sources, now_ms: i64) {
    let Some((_, session)) = front(view, after) else {
        return;
    };
    let old = before.iter().find(|old| old.key == session.key);
    for chat in session.data.chats.values() {
        let old = old.and_then(|old| old.data.chats.get(&chat.channel_id));
        // The messages that were not delivered are the last rows.
        for row in chat.newest_first().take(MAX_UNSENT_MESSAGES) {
            let Delivery::Failed(error) = &row.delivery else {
                continue;
            };
            let failed_before = old
                .and_then(|old| old.message(row.key.get()))
                .is_some_and(|old| matches!(old.delivery, Delivery::Failed(_)));
            if !failed_before {
                view.failed(
                    format!(
                        "Your message was not sent. {}",
                        text::chat_error_text(error)
                    ),
                    now_ms,
                );
            }
        }
    }
    for transfer in session.data.transfers.values() {
        let was = old
            .and_then(|old| old.data.transfers.get(&transfer.id))
            .map(|old| &old.status);
        if was == Some(&transfer.status) {
            continue;
        }
        let upload = matches!(transfer.kind, TransferKind::Upload { .. });
        match &transfer.status {
            TransferStatus::Failed(error) => view.failed(
                format!(
                    "{} {}",
                    if upload {
                        "A file was not uploaded."
                    } else {
                        "A file was not saved."
                    },
                    text::transfer_error_text(error)
                ),
                now_ms,
            ),
            TransferStatus::Done if !upload => view.done("File saved", now_ms),
            _ => {}
        }
    }
}

/// The mentions an edited message keeps: those it had whose place is still
/// in the text. The composer cannot write a new mention, so none is added;
/// one whose `<@id>` the user took out no longer notifies.
pub fn kept_mentions(text: &str, had: &v2::Mentions) -> v2::Mentions {
    v2::Mentions {
        user_ids: had
            .user_ids
            .iter()
            .copied()
            .filter(|id| text.contains(&format!("<@{id}>")))
            .collect(),
        role_ids: had
            .role_ids
            .iter()
            .copied()
            .filter(|id| text.contains(&format!("<@&{id}>")))
            .collect(),
        everyone: had.everyone,
    }
}

/// What the composer holds goes out: as the new text of the message being
/// edited, or as a new message, which answers another when the composer
/// says so.
fn send(view: &mut ViewState, chat: ChatKey, data: &PartyData, window: &ChatData) -> Vec<Effect> {
    let text = view.draft.trim().to_owned();
    if let Some(message) = view.editing {
        if text.is_empty() {
            // A message cannot be edited into nothing: deleting it is
            // another command.
            return Vec::new();
        }
        view.editing = None;
        view.draft.clear();
        return match window.message(message) {
            Some(row) if row.text == text => Vec::new(),
            row => {
                let mentions = row.map_or_else(v2::Mentions::default, |row| {
                    kept_mentions(&text, &row.mentions)
                });
                vec![call(
                    chat,
                    ChatCall::Edit {
                        message,
                        text,
                        mentions,
                    },
                )]
            }
        };
    }
    // Files alone are a message; a file still on its way holds it back.
    let with_files = !window.uploads.is_empty();
    let ready = window.uploads.iter().all(|id| {
        data.transfers
            .get(id)
            .is_some_and(|transfer| transfer.status == TransferStatus::Done)
    });
    if (text.is_empty() && !with_files) || !ready {
        return Vec::new();
    }
    view.draft.clear();
    let reply_to = view.replying.take().map(|reply| reply.message.0);
    view.highlighted = None;
    if let Some(seen) = &mut view.chat_seen {
        // Who writes has read.
        seen.read_line = None;
    }
    vec![call(
        chat,
        ChatCall::Send {
            text,
            reply_to,
            uploads: window.uploads.clone(),
            // The user's message belongs at the end of the chat: a window
            // that was moved back in time goes there first.
            latest_first: window.has_newer,
        },
    )]
}

/// The user's reaction of a kind on a message: added, or taken back when
/// it is there.
fn react(chat: ChatKey, window: &ChatData, message: u64, kind: ReactionKind) -> Vec<Effect> {
    let Some(row) = window
        .message(message)
        .filter(|row| row.key.server_id().is_some())
    else {
        return Vec::new();
    };
    let emoji = emoji_of(kind);
    let mine = row
        .reactions
        .iter()
        .any(|reaction| reaction.emoji == emoji && reaction.me);
    vec![call(
        chat,
        ChatCall::React {
            message,
            emoji,
            add: !mine,
        },
    )]
}

/// The lists that hang from the header, which need the chat and not its
/// window.
fn drawer(view: &mut ViewState, chat: ChatKey, command: &Command) -> Vec<Effect> {
    match command {
        Command::TogglePinned => {
            view.message_menu = None;
            if view.chat_drawer == Some(Drawer::Pinned) {
                view.chat_drawer = None;
                return Vec::new();
            }
            view.chat_drawer = Some(Drawer::Pinned);
            // The party lists its pins: the window holds only a part of
            // the channel.
            view.chat_pins = None;
            vec![call(chat, ChatCall::Pinned)]
        }
        Command::ToggleSearch => {
            view.message_menu = None;
            view.chat_drawer = match view.chat_drawer {
                Some(Drawer::Search) => None,
                _ => {
                    view.chat_search.clear();
                    view.chat_found = None;
                    Some(Drawer::Search)
                }
            };
            Vec::new()
        }
        Command::RunSearch => {
            if view.chat_drawer != Some(Drawer::Search) {
                return Vec::new();
            }
            view.chat_search = view.chat_search.trim().to_owned();
            if view.chat_search.is_empty() {
                // An empty field finds nothing and forgets what was found.
                view.chat_found = None;
                return Vec::new();
            }
            vec![call(chat, ChatCall::Search(view.chat_search.clone()))]
        }
        _ => {
            view.chat_drawer = None;
            Vec::new()
        }
    }
}

/// A command of the chat.
pub(super) fn route(
    view: &mut ViewState,
    sources: &Sources,
    command: Command,
    now_ms: i64,
) -> Vec<Effect> {
    let Some((chat, session, window)) = shown(view, sources) else {
        return Vec::new();
    };
    if matches!(
        command,
        Command::TogglePinned
            | Command::ToggleSearch
            | Command::RunSearch
            | Command::CloseChatDrawer
    ) {
        return drawer(view, chat, &command);
    }
    // Everything else is about a message or about the draft: it needs the
    // window.
    let Some(window) = window else {
        return Vec::new();
    };
    let data = &session.data;
    let may = |permission| chat_permissions(data, chat.channel, now_ms).contains(permission);
    match command {
        Command::OpenMessageMenu(MessageId(message)) => {
            if window.message(message).is_some() {
                // Never together with another menu.
                view.close_menus();
                view.message_menu = Some(message);
            }
            Vec::new()
        }
        Command::ReplyTo(MessageId(message)) => {
            view.message_menu = None;
            // Only a message the party holds can be answered.
            if let Some(row) = window
                .message(message)
                .filter(|row| row.key.server_id().is_some() && row.system.is_none())
            {
                // Answering ends an edit: the composer does one thing at a
                // time.
                if view.editing.take().is_some() {
                    view.draft.clear();
                }
                view.replying = Some(reply_draft(data, row));
            }
            Vec::new()
        }
        Command::CancelReply => {
            view.replying = None;
            Vec::new()
        }
        Command::EditMessage(MessageId(message)) => {
            view.message_menu = None;
            if let Some(row) = window.message(message).filter(|row| {
                row.author_id == data.user_id
                    && row.key.server_id().is_some()
                    && row.system.is_none()
            }) {
                // The text as it was written: it is what goes back.
                view.draft.clone_from(&row.text);
                view.editing = Some(message);
                view.replying = None;
            }
            Vec::new()
        }
        Command::CancelEdit => {
            if view.editing.take().is_some() {
                view.draft.clear();
            }
            Vec::new()
        }
        Command::SendDraft => send(view, chat, data, window),
        Command::RetryMessage(MessageId(message)) => match window.message(message) {
            Some(row) if matches!(row.delivery, Delivery::Failed(_)) => {
                vec![call(chat, ChatCall::Retry(message))]
            }
            _ => Vec::new(),
        },
        Command::React {
            message: MessageId(message),
            kind,
        } => {
            view.message_menu = None;
            react(chat, window, message, kind)
        }
        // The place is the one among the reactions the window draws.
        Command::ToggleReaction {
            message: MessageId(message),
            index,
        } => window
            .message(message)
            .and_then(|row| shown_reactions(row).nth(index))
            .map(|(kind, _)| react(chat, window, message, kind))
            .unwrap_or_default(),
        Command::TogglePin(MessageId(message)) => {
            view.message_menu = None;
            match window.message(message) {
                Some(row) if row.key.server_id().is_some() && may(Permissions::PIN_MESSAGES) => {
                    vec![call(
                        chat,
                        ChatCall::Pin {
                            message,
                            pinned: !row.pinned,
                        },
                    )]
                }
                _ => Vec::new(),
            }
        }
        Command::CopyMessage(MessageId(message)) => {
            view.message_menu = None;
            window
                .message(message)
                .map(|row| copy(shown_text(&row.text, data), "Message copied"))
                .unwrap_or_default()
        }
        // The user's own, or any where they may delete those of others.
        Command::AskDeleteMessage(MessageId(message)) => {
            view.message_menu = None;
            if window.message(message).is_some_and(|row| {
                row.system.is_none()
                    && (row.author_id == data.user_id || may(Permissions::MANAGE_MESSAGES))
            }) {
                view.prompt = Some(confirm(
                    ConfirmAction::DeleteMessage(MessageId(message)),
                    "Delete this message?".to_owned(),
                    "It is deleted for everyone in the channel. This cannot be undone.",
                    "Delete",
                ));
            }
            Vec::new()
        }
        Command::LoadOlderMessages => {
            if window.has_older && !window.loading {
                vec![call(chat, ChatCall::LoadOlder)]
            } else {
                Vec::new()
            }
        }
        Command::JumpToMessage(MessageId(message)) => {
            view.chat_drawer = None;
            if window.message(message).is_some() {
                // It is on show already: nothing to fetch.
                view.highlighted = Some(message);
                Vec::new()
            } else {
                vec![call(chat, ChatCall::JumpTo(message))]
            }
        }
        Command::AttachFile => {
            let room = Chat::MAX_UPLOADS.saturating_sub(window.uploads.len());
            if room == 0 {
                view.failed("A message takes ten files at most.", now_ms);
                Vec::new()
            } else {
                vec![call(chat, ChatCall::Attach { room })]
            }
        }
        Command::RemoveUpload(upload) => {
            if window.uploads.contains(&upload) {
                vec![call(chat, ChatCall::CancelTransfer(upload))]
            } else {
                Vec::new()
            }
        }
        Command::DownloadAttachment(attachment) => {
            let Some(file) = window
                .messages
                .values()
                .flat_map(|row| &row.attachments)
                .find(|file| file.id == attachment)
            else {
                return Vec::new();
            };
            let earlier = download_of(data, attachment);
            // One that is under way is not asked for twice.
            if earlier.is_some_and(|transfer| {
                !matches!(
                    transfer.status,
                    TransferStatus::Done | TransferStatus::Failed(_)
                )
            }) {
                return Vec::new();
            }
            vec![call(
                chat,
                ChatCall::Download {
                    attachment: Box::new(file.clone()),
                    again: earlier.map(|transfer| transfer.id),
                },
            )]
        }
        Command::CancelDownload(attachment) => download_of(data, attachment)
            .filter(|transfer| transfer.status != TransferStatus::Done)
            .map(|transfer| vec![call(chat, ChatCall::CancelTransfer(transfer.id))])
            .unwrap_or_default(),
        _ => Vec::new(),
    }
}

/// Deletes a message for good, once the user has said so: one the party
/// holds is deleted there, one that was never delivered is dropped. What
/// the composer was doing with it ends.
pub(super) fn delete(view: &mut ViewState, sources: &Sources, message: u64) -> Vec<Effect> {
    let Some((chat, _, Some(window))) = shown(view, sources) else {
        return Vec::new();
    };
    let Some(row) = window.message(message) else {
        return Vec::new();
    };
    if view
        .replying
        .as_ref()
        .is_some_and(|reply| reply.message.0 == message)
    {
        view.replying = None;
    }
    if view.editing == Some(message) {
        view.editing = None;
        view.draft.clear();
    }
    match row.key.server_id() {
        Some(id) => vec![call(chat, ChatCall::Delete(id))],
        None => vec![call(chat, ChatCall::Discard(message))],
    }
}

/// The channel that is selected was pressed again: a window that was moved
/// back in time returns to the newest messages.
pub(super) fn reselected(view: &mut ViewState, sources: &Sources) -> Vec<Effect> {
    view.highlighted = None;
    match shown(view, sources) {
        Some((chat, _, Some(window))) if window.has_newer && !window.loading => {
            vec![call(chat, ChatCall::JumpToLatest)]
        }
        _ => Vec::new(),
    }
}

/// What a call of the chat led to.
pub(super) fn settle(
    view: &mut ViewState,
    sources: &Sources,
    chat: ChatKey,
    done: ChatDone,
    now_ms: i64,
) -> Vec<Effect> {
    // An answer about a chat the window has left changes nothing there.
    let on_show = view.chat_seen.is_some_and(|seen| seen.chat == chat);
    // The composer is free: nothing was typed since.
    let idle = on_show && view.draft.is_empty() && view.editing.is_none();
    match done {
        ChatDone::Opened(Ok(())) => {}
        // A connection that was lost says so itself, and the engine fetches
        // the page again once it is back: only a refusal is news here.
        ChatDone::Opened(Err(ChatError::Request(
            RequestError::Disconnected | RequestError::NotConnected | RequestError::NoSuchSession,
        ))) => {}
        ChatDone::Opened(Err(error)) => {
            if on_show {
                view.failed(text::chat_refused("load the messages", &error), now_ms);
            }
        }
        ChatDone::Refused { doing, error } => {
            view.failed(text::chat_refused(&doing, &error), now_ms);
        }
        ChatDone::NotSent {
            text: written,
            reply_to,
            error,
        } => {
            view.failed(
                format!(
                    "Your message was not sent. {}",
                    text::chat_error_text(&error)
                ),
                now_ms,
            );
            // What was written is not lost: it goes back to the composer,
            // unless the user has written something else meanwhile.
            if idle {
                view.draft = written;
                if view.replying.is_none()
                    && let Some((_, session, Some(window))) = shown(view, sources)
                    && let Some(row) = reply_to.and_then(|id| window.message(id))
                {
                    view.replying = Some(reply_draft(&session.data, row));
                }
            }
        }
        ChatDone::NotEdited {
            message,
            text: written,
            error,
        } => {
            view.failed(text::chat_refused("change the message", &error), now_ms);
            if idle {
                view.draft = written;
                view.editing = Some(message);
                view.replying = None;
            }
        }
        ChatDone::Jumped { message, result } => match result {
            Ok(()) => {
                if on_show {
                    view.highlighted = Some(message);
                }
            }
            Err(error) => view.failed(text::chat_refused("go to the message", &error), now_ms),
        },
        ChatDone::Pins(result) => {
            if on_show && view.chat_drawer == Some(Drawer::Pinned) {
                match result {
                    Ok(pins) => view.chat_pins = Some(pins),
                    Err(error) => view.failed(
                        text::chat_refused("list the pinned messages", &error),
                        now_ms,
                    ),
                }
            }
        }
        ChatDone::Found { query, result } => {
            // What was found is for the text that is still in the field.
            if on_show
                && view.chat_drawer == Some(Drawer::Search)
                && view.chat_search.trim() == query
            {
                match result {
                    Ok(found) => {
                        if found.is_empty() {
                            // The party matches whole words: "hel" does
                            // not find "hello". The empty list alone would
                            // not say so.
                            view.done("Nothing found. The search looks for whole words.", now_ms);
                        }
                        view.chat_found = Some(found);
                    }
                    Err(error) => {
                        view.failed(text::chat_refused("search the channel", &error), now_ms);
                    }
                }
            }
        }
        ChatDone::PinSet { pinned } => {
            view.done(
                if pinned {
                    "Message pinned"
                } else {
                    "Message unpinned"
                },
                now_ms,
            );
            // The list of the pins that is open is no longer the party's.
            if on_show && view.chat_drawer == Some(Drawer::Pinned) {
                return vec![call(chat, ChatCall::Pinned)];
            }
        }
        ChatDone::FileRefused { upload, error } => view.failed(
            format!(
                "{} {}",
                if upload {
                    "The file was not attached."
                } else {
                    "The file was not saved."
                },
                text::transfer_error_text(&error)
            ),
            now_ms,
        ),
    }
    Vec::new()
}
