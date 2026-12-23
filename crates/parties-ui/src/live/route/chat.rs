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
//!
//! # Mentions
//!
//! The composer tells which mention is being written
//! ([`Command::SetMentionQuery`]); the projection lists who it finds. A
//! row that is taken puts `@name` into the text and is remembered
//! ([`ViewState::picked`]): the text shows a name, and what goes out names
//! a member. [`written`] makes the second from the first when the message
//! is sent: each remembered name that still stands in the text becomes the
//! place the protocol writes, and its member is listed as mentioned. A
//! name the user typed by hand is text and notifies nobody.
//!
//! # The pictures of images
//!
//! Which images the window wants pictures of is a wish the driver follows
//! ([`wanted_previews`]): the newest images of the chat on show that the
//! party has a message for, and none while the window does not draw the
//! chat or is not on the screen. Asking for a picture makes the engine
//! fetch the file: nothing is fetched for a channel nobody looks at.
//!
//! With "Show images in chat" off the wish holds only the images the user
//! asked to see ([`Command::ShowImage`], [`ViewState::revealed`]): nothing
//! is fetched by itself, and the engine needs no word about the setting,
//! since it fetches a file only when it is asked for.

use parties_core::limits::MAX_UNSENT_MESSAGES;
use parties_core::{ChatError, ChatMessage, Delivery, RequestError, TransferKind, TransferStatus};
use parties_perm::Permissions;
use parties_proto::v2;

use super::super::effect::{ChatAsk, ChatCall, ChatDone, ChatKey, Draft, Effect, WantedPreview};
use super::super::limits::{MAX_PICKED_MENTIONS, MAX_REVEALED_IMAGES};
use super::super::project::{
    EVERYONE_TEXT, ImagePolicy, chat_permissions, composed, download_of, mention_rows,
    preview_candidate, preview_files, reply_draft, selected_channel, shown_reactions, shown_text,
    why_not_sent,
};
use super::super::source::{ChatData, PartyData, SessionSource, Sources};
use super::super::text;
use super::super::view::{ChatSeen, Drawer, MentionAsk, Picked, ViewState};
use super::{confirm, copy, front};
use crate::commands::Command;
use crate::l10n::sentences;
use crate::model::{
    CenterView, Chat, ConfirmAction, MentionPicker, MentionQuery, MentionTarget, MessageId,
    PartyId, RoleId, UserId, View,
};
use crate::msg;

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
    view.attended && drawn(view, data)
}

/// Whether the chat of the party in front is what the middle of the
/// window draws: the window is on the party, on its chat and not on its
/// settings or a room. Whether anybody looks is another question.
fn drawn(view: &ViewState, data: &PartyData) -> bool {
    view.onboarding.is_none()
        && view.party_settings.is_none()
        // A room is in the middle only while the user is in one.
        && (view.center == CenterView::Chat || data.own_room().is_none())
        && view
            .front
            .is_some_and(|party| view.view == View::Party(PartyId(party)))
}

/// The images whose pictures the window wants: the newest images of the
/// chat on show that a delivered message names, newest first, each file
/// once; with "Show images in chat" off, only those the user asked to see.
/// None while the chat is not what the window draws, or the window is not
/// on the screen (behind another one it is): nothing is fetched for what
/// nobody can see.
pub fn wanted_previews(view: &ViewState, sources: &Sources) -> Vec<WantedPreview> {
    let Some((chat, session, Some(window))) = shown(view, sources) else {
        return Vec::new();
    };
    if !view.shown || !drawn(view, &session.data) {
        return Vec::new();
    }
    preview_files(window, &ImagePolicy::of(sources, view, chat.party))
        .into_iter()
        .map(|(hash, file)| WantedPreview {
            session: session.key,
            hash,
            attachment: file.clone(),
        })
        .collect()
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
        if let Some(chat) = wanted {
            view.enter_chat(chat);
        }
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
                    sentences(
                        msg::message_not_sent(),
                        &why_not_sent(&session.data, chat.channel_id, error, now_ms),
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
                sentences(
                    if upload {
                        msg::file_not_uploaded()
                    } else {
                        msg::file_not_saved()
                    },
                    &text::transfer_error_text(error),
                ),
                now_ms,
            ),
            TransferStatus::Done if !upload => view.done(msg::file_saved(), now_ms),
            _ => {}
        }
    }
}

/// The mentions an edited message keeps of those it had: the ones whose
/// place is still in `text`, which is the text as it goes out. One whose
/// place the user took out no longer notifies. "Everyone" has no place of
/// its own: it is kept while the word the composer wrote for it is still
/// there, and for a message that never had the word.
pub fn kept_mentions(text: &str, row: &ChatMessage) -> v2::Mentions {
    let had = &row.mentions;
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
        everyone: had.everyone
            && (text.contains(EVERYONE_TEXT) || !row.text.contains(EVERYONE_TEXT)),
    }
}

/// What goes out for the text of the composer: each mention that was
/// taken from the list and still stands in the text, as a whole word,
/// becomes the place the protocol writes (`<@id>` for a member, `<@&id>`
/// for a role), and who it names is listed. "Everyone" stays the word it
/// is, and sets the flag.
///
/// Where two names could stand, the longer one does; of two members who
/// go by the same name, each takes a place in the order they were taken
/// from the list. A name that is in the text and was not taken from the
/// list is text.
pub fn written(draft: &str, picked: &[Picked]) -> (String, v2::Mentions) {
    let mut text = String::with_capacity(draft.len());
    let mut mentions = v2::Mentions::default();
    let mut placed = vec![false; picked.len()];
    let mut rest = draft;
    while let Some(at) = rest.find('@') {
        text.push_str(&rest[..at]);
        let here = &rest[at..];
        let stands = |pick: &Picked| {
            here.strip_prefix(pick.text.as_str())
                .is_some_and(|after| !after.starts_with(char::is_alphanumeric))
        };
        let longest = picked
            .iter()
            .filter(|pick| stands(pick))
            .map(|pick| pick.text.len())
            .max();
        let same = || {
            picked
                .iter()
                .enumerate()
                .filter(|(_, pick)| Some(pick.text.len()) == longest && stands(pick))
        };
        let chosen = same()
            .find(|(index, _)| !placed[*index])
            .or_else(|| same().next_back());
        let Some((index, pick)) = chosen else {
            text.push('@');
            rest = &here[1..];
            continue;
        };
        placed[index] = true;
        match pick.target {
            MentionTarget::Member(UserId(id)) => {
                text.push_str(&format!("<@{id}>"));
                if pick.notify && !mentions.user_ids.contains(&id) {
                    mentions.user_ids.push(id);
                }
            }
            MentionTarget::Role(RoleId(id)) => {
                text.push_str(&format!("<@&{id}>"));
                if pick.notify && !mentions.role_ids.contains(&id) {
                    mentions.role_ids.push(id);
                }
            }
            MentionTarget::Everyone => {
                text.push_str(&pick.text);
                mentions.everyone |= pick.notify;
            }
        }
        rest = &here[pick.text.len()..];
    }
    text.push_str(rest);
    (text, mentions)
}

/// The mentions of `more` added to `kept`, each member and role once.
fn with_mentions(mut kept: v2::Mentions, more: v2::Mentions) -> v2::Mentions {
    for id in more.user_ids {
        if !kept.user_ids.contains(&id) {
            kept.user_ids.push(id);
        }
    }
    for id in more.role_ids {
        if !kept.role_ids.contains(&id) {
            kept.role_ids.push(id);
        }
    }
    kept.everyone |= more.everyone;
    kept
}

/// The mention list of the composer: which mention is being written,
/// moving its choice, taking a row, closing it. They need the chat and
/// not its window.
fn mention(view: &mut ViewState, chat: ChatKey, data: &PartyData, command: Command, now_ms: i64) {
    match command {
        Command::SetMentionQuery(query) => {
            // The composer sends what stands before the caret: more than a
            // name is long is no mention, whoever sends it.
            view.mention = query
                .filter(|query| query.text.chars().count() <= MentionQuery::MAX_CHARS)
                .map(|query| MentionAsk {
                    query,
                    selected: 0,
                    closed: false,
                });
        }
        Command::MoveMention(by) => {
            if let Some(ask) = view.mention.as_mut().filter(|ask| !ask.closed) {
                let rows = mention_rows(data, chat.channel, &ask.query.text, now_ms);
                ask.selected = MentionPicker {
                    query: ask.query.clone(),
                    rows,
                    selected: ask.selected,
                }
                .stepped(by);
            }
        }
        Command::PickMention(place) => {
            let Some(ask) = view.mention.take().filter(|ask| !ask.closed) else {
                return;
            };
            let rows = mention_rows(data, chat.channel, &ask.query.text, now_ms);
            let place = place.unwrap_or_else(|| ask.selected.min(rows.len().saturating_sub(1)));
            let Some(row) = rows.get(place) else {
                return;
            };
            let pick = Picked {
                text: format!("@{}", row.name),
                target: row.target,
                notify: true,
            };
            // What is no longer in the text is not remembered either.
            let draft = &view.draft;
            view.picked.retain(|held| draft.contains(&held.text));
            let held = view
                .picked
                .iter()
                .position(|held| held.text == pick.text && held.target == pick.target);
            match held {
                Some(place) => view.picked[place].notify = true,
                None if view.picked.len() >= MAX_PICKED_MENTIONS => {
                    view.failed(msg::chat_error_mentions(), now_ms);
                    return;
                }
                None => view.picked.push(pick),
            }
            let (draft, caret) = ask.query.complete(&view.draft, &row.name);
            view.draft = draft;
            // The mention is written: what stands there now is the name,
            // and its list is closed.
            view.mention = Some(MentionAsk {
                query: MentionQuery::written(&row.name, caret),
                selected: 0,
                closed: true,
            });
        }
        Command::CloseMentions => {
            if let Some(ask) = &mut view.mention {
                ask.closed = true;
            }
        }
        _ => {}
    }
}

/// What the composer holds goes out: as the new text of the message being
/// edited, or as a new message, which answers another when the composer
/// says so.
fn send(view: &mut ViewState, chat: ChatKey, data: &PartyData, window: &ChatData) -> Vec<Effect> {
    let shown = view.draft.trim().to_owned();
    // What goes out names members where the composer shows names.
    let (text, mentions) = written(&shown, &view.picked);
    if let Some(message) = view.editing {
        if text.is_empty() {
            // A message cannot be edited into nothing: deleting it is
            // another command.
            return Vec::new();
        }
        let draft = Draft {
            text: shown,
            picked: core::mem::take(&mut view.picked),
        };
        view.editing = None;
        view.draft.clear();
        view.mention = None;
        let row = window.message(message);
        // The same text, and nobody named who was not named before:
        // nothing to change.
        let same = row.is_some_and(|row| {
            row.text == text
                && mentions
                    .user_ids
                    .iter()
                    .all(|id| row.mentions.user_ids.contains(id))
                && mentions
                    .role_ids
                    .iter()
                    .all(|id| row.mentions.role_ids.contains(id))
                && (row.mentions.everyone || !mentions.everyone)
        });
        // What the message mentioned and still has the place of, and what
        // was taken from the list for it now.
        let mentions = match row {
            Some(row) => with_mentions(kept_mentions(&text, row), mentions),
            None => mentions,
        };
        return match row {
            Some(_) if same => Vec::new(),
            _ => vec![call(
                chat,
                ChatCall::Edit {
                    message,
                    text,
                    mentions,
                    draft,
                },
            )],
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
    view.mention = None;
    let draft = Draft {
        text: shown,
        picked: core::mem::take(&mut view.picked),
    };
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
            mentions,
            draft,
            reply_to,
            uploads: window.uploads.clone(),
            // The user's message belongs at the end of the chat: a window
            // that was moved back in time goes there first.
            latest_first: window.has_newer,
        },
    )]
}

/// The user's reaction with an emoji on a message: added, or taken back
/// when it is there. What a party would not take for an emoji is not
/// asked of it.
fn react(chat: ChatKey, window: &ChatData, message: u64, emoji: &str) -> Vec<Effect> {
    if parties_proto::text::reaction_emoji(emoji).is_err() {
        return Vec::new();
    }
    let Some(row) = window
        .message(message)
        .filter(|row| row.key.server_id().is_some())
    else {
        return Vec::new();
    };
    let mine = row
        .reactions
        .iter()
        .any(|reaction| reaction.emoji == emoji && reaction.me);
    vec![call(
        chat,
        ChatCall::React {
            message,
            emoji: emoji.to_owned(),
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
    let data = &session.data;
    if matches!(
        command,
        Command::SetMentionQuery(_)
            | Command::MoveMention(_)
            | Command::PickMention(_)
            | Command::CloseMentions
    ) {
        mention(view, chat, data, command, now_ms);
        return Vec::new();
    }
    // Everything else is about a message or about the draft: it needs the
    // window.
    let Some(window) = window else {
        return Vec::new();
    };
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
                    view.picked.clear();
                    view.mention = None;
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
                // The text with names where it mentions somebody, as the
                // chat shows it; what goes back names the same members.
                let draft = composed(row, data);
                view.draft = draft.text;
                view.picked = draft.picked;
                view.mention = None;
                view.editing = Some(message);
                view.replying = None;
            }
            Vec::new()
        }
        Command::CancelEdit => {
            if view.editing.take().is_some() {
                view.draft.clear();
                view.picked.clear();
                view.mention = None;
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
            emoji,
        } => {
            view.message_menu = None;
            react(chat, window, message, &emoji)
        }
        // The place is the one among the reactions the window draws.
        Command::ToggleReaction {
            message: MessageId(message),
            index,
        } => window
            .message(message)
            .and_then(|row| shown_reactions(row).nth(index))
            .map(|reaction| react(chat, window, message, &reaction.emoji))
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
                .map(|row| copy(shown_text(&row.text, data), msg::message_copied()))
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
                    msg::delete_message_title().to_owned(),
                    msg::delete_message_body(),
                    msg::common_delete(),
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
                view.failed(msg::chat_error_attachments(), now_ms);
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
        Command::ShowImage(attachment) => {
            // An image of the chat on show that the window could show:
            // from now on it is one of the pictures the window wants, and
            // the driver has it fetched. Nothing is asked of the engine
            // here.
            let hash = window
                .messages
                .values()
                .flat_map(|row| &row.attachments)
                .find(|file| file.id == attachment)
                .and_then(preview_candidate);
            if let Some(hash) = hash {
                let asked = (chat.party, hash);
                if !view.revealed.contains(&asked) {
                    // The one asked for longest ago gives way.
                    if view.revealed.len() >= MAX_REVEALED_IMAGES {
                        view.revealed.remove(0);
                    }
                    view.revealed.push(asked);
                }
            }
            Vec::new()
        }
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
        view.picked.clear();
        view.mention = None;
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
                view.failed(
                    text::chat_refused(msg::failed_load_messages(), &error),
                    now_ms,
                );
            }
        }
        ChatDone::Refused { failed, error } => {
            view.failed(text::chat_refused(&failed, &error), now_ms);
        }
        ChatDone::NotSent {
            draft,
            reply_to,
            error,
        } => {
            let why = sources
                .sessions
                .iter()
                .find(|session| session.key == chat.session)
                .map_or_else(
                    || text::chat_error_text(&error),
                    |session| why_not_sent(&session.data, chat.channel, &error, now_ms),
                );
            view.failed(sentences(msg::message_not_sent(), &why), now_ms);
            // What was written is not lost: it goes back to the composer,
            // unless the user has written something else meanwhile.
            if idle {
                view.draft = draft.text;
                view.picked = draft.picked;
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
            draft,
            error,
        } => {
            view.failed(
                text::chat_refused(msg::failed_change_message(), &error),
                now_ms,
            );
            if idle {
                view.draft = draft.text;
                view.picked = draft.picked;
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
            Err(error) => view.failed(
                text::chat_refused(msg::failed_go_to_message(), &error),
                now_ms,
            ),
        },
        ChatDone::Pins(result) => {
            if on_show && view.chat_drawer == Some(Drawer::Pinned) {
                match result {
                    Ok(pins) => view.chat_pins = Some(pins),
                    Err(error) => view.failed(
                        text::chat_refused(msg::failed_list_pinned(), &error),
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
                            view.done(msg::chat_found_nothing(), now_ms);
                        }
                        view.chat_found = Some(found);
                    }
                    Err(error) => {
                        view.failed(
                            text::chat_refused(msg::failed_search_channel(), &error),
                            now_ms,
                        );
                    }
                }
            }
        }
        ChatDone::PinSet { pinned } => {
            view.done(
                if pinned {
                    msg::message_pinned()
                } else {
                    msg::message_unpinned()
                },
                now_ms,
            );
            // The list of the pins that is open is no longer the party's.
            if on_show && view.chat_drawer == Some(Drawer::Pinned) {
                return vec![call(chat, ChatCall::Pinned)];
            }
        }
        ChatDone::FileRefused { upload, error } => view.failed(
            sentences(
                if upload {
                    msg::the_file_not_attached()
                } else {
                    msg::the_file_not_saved()
                },
                &text::transfer_error_text(&error),
            ),
            now_ms,
        ),
    }
    Vec::new()
}
