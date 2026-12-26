//! What the user has read of the chat on show.
//!
//! # What "read" means
//!
//! A chat is read up to its newest message when all of this holds: the
//! window is on the party, on its chat and not on its settings or a room
//! ([`in_view`]); somebody looks at the window (the shell says so,
//! `LiveCore::set_attended`); the first page is there; the window reaches
//! the newest message of the channel, which it does not after paging far
//! back or after a jump to an old message; and the end of the list is in
//! view. The panel follows the newest message while its end is in view and
//! stays where it is while the user reads further up, and it says which of
//! the two it is ([`Command::ChatEndInView`]). So what comes while the user
//! is further up is not read: the channel keeps its marker and its
//! mentions, and all of it is read at once when the end comes into view.
//!
//! The "new messages" rule lies under the message the user had read when
//! the chat came into view, until they write or leave: reading on does not
//! move it away from under their eyes. It goes under the last message they
//! read when something comes that they do not see, so that it is there for
//! them on the way down.
//!
//! [`Command::ChatEndInView`]: crate::Command

use parties_core::ChatError;

use super::super::effect::{ChatCall, ChatKey, Effect};
use super::super::source::{PartyData, Sources};
use super::super::text;
use super::super::view::{ChatSeen, Fetching, ViewState};
use super::chat::{call, shown, wanted_chat};
use super::pictures;
use crate::commands::Command;
use crate::model::{CenterView, ChannelId, PartyId, View};
use crate::msg;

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
pub(super) fn drawn(view: &ViewState, data: &PartyData) -> bool {
    view.onboarding.is_none()
        && view.party_settings.is_none()
        // A room is in the middle only while the user is in one.
        && (view.center == CenterView::Chat || data.own_room().is_none())
        && view
            .front
            .is_some_and(|party| view.view == View::Party(PartyId(party)))
}

/// The chat the middle of the window draws ([`drawn`]), if it draws one.
pub fn chat_on_show(view: &ViewState, sources: &Sources) -> Option<ChatKey> {
    let (chat, session, _) = shown(view, sources)?;
    drawn(view, &session.data).then_some(chat)
}

/// Follows the chat on show after every turn: forgets what belonged to the
/// chat that was left, decides where the "new messages" rule goes, and
/// tells the engine how far the user has read.
pub fn chat_upkeep(view: &mut ViewState, sources: &Sources) -> Vec<Effect> {
    let wanted = wanted_chat(view, sources);
    if view.chat_seen.map(|seen| seen.chat) != wanted {
        if view.chat_seen.is_some() {
            view.leave_chat();
        }
        view.chat_seen = wanted.map(ChatSeen::new);
        if let Some(chat) = wanted {
            view.enter_chat(chat);
        }
    }
    pictures::upkeep(view, sources);
    let Some((chat, session, window)) = shown(view, sources) else {
        return Vec::new();
    };
    let looked_at = in_view(view, &session.data);
    let on_the_chat = drawn(view, &session.data);
    let window = window.filter(|window| window.loaded);
    let Some(seen) = &mut view.chat_seen else {
        return Vec::new();
    };
    if !on_the_chat {
        // The panel is gone, and comes back at its end.
        seen.end.in_view = true;
    }
    if let Some(window) = window {
        seen.follow(window);
        if seen.asks(window) {
            return vec![call(chat, ChatCall::JumpToLatest)];
        }
    }
    if !looked_at {
        // What arrives now is new when the user comes back.
        seen.arrived = false;
        return Vec::new();
    }
    let Some(window) = window else {
        return Vec::new();
    };
    let read = session
        .data
        .read_states
        .get(chat.channel)
        .map_or(0, |marker| marker.last_read_id);
    let newest = window.newest_id().unwrap_or(0);
    // A channel the user never read has no place for the rule: all of it
    // is new.
    let read_line = |read: u64| (read != 0 && newest > read).then_some(read);
    if !seen.arrived {
        seen.arrived = true;
        seen.read_line = read_line(read);
    }
    let read = read.max(seen.marked);
    if window.has_newer || newest <= read {
        return Vec::new();
    }
    if !seen.end.in_view {
        seen.read_line = read_line(read);
        return Vec::new();
    }
    seen.marked = newest;
    vec![call(chat, ChatCall::MarkRead(newest))]
}

/// What a command of the chat has to do with where the user reads. `None`
/// for one that is about something else.
pub(super) fn route(
    view: &mut ViewState,
    sources: &Sources,
    command: &Command,
) -> Option<Vec<Effect>> {
    match command {
        Command::ChatEndInView { channel, in_view } => {
            end_in_view(view, *channel, *in_view);
            Some(Vec::new())
        }
        Command::ShowNewestMessages => {
            show_newest(view, sources);
            Some(Vec::new())
        }
        Command::JumpToMessage(_) => {
            // The user goes somewhere else now.
            if let Some(seen) = &mut view.chat_seen {
                seen.fetching = Fetching::No;
            }
            None
        }
        _ => None,
    }
}

/// The user goes to the newest message from where they read. Where the
/// window of the chat does not reach it, it is fetched first
/// ([`chat_upkeep`]), and the list stays where it is until then.
fn show_newest(view: &mut ViewState, sources: &Sources) {
    let far = shown(view, sources)
        .and_then(|(_, _, window)| window)
        .is_some_and(|window| window.has_newer);
    let Some(seen) = &mut view.chat_seen else {
        return;
    };
    if !far {
        view.highlighted = None;
        seen.end.go_there();
    } else if seen.fetching == Fetching::No {
        seen.fetching = Fetching::Wanted;
    }
}

/// The newest messages could not be fetched: the list stays where it is.
pub(super) fn stays_back(view: &mut ViewState, chat: ChatKey, error: &ChatError, now_ms: i64) {
    if let Some(seen) = view.chat_seen.as_mut().filter(|seen| seen.chat == chat) {
        seen.fetching = Fetching::No;
    }
    view.failed(text::chat_refused(msg::failed_go_newest(), error), now_ms);
}

/// The end of the chat came into the view of the panel, or left it. What a
/// panel says of a channel that is no longer on show is about nothing.
fn end_in_view(view: &mut ViewState, channel: ChannelId, in_view: bool) {
    if let Some(seen) = &mut view.chat_seen
        && seen.chat.channel == channel.0
    {
        seen.end.in_view = in_view;
    }
}

/// The channel that is selected was pressed again: the panel goes to the
/// end of its chat, and a window that was moved back in time returns to the
/// newest messages.
pub(super) fn reselected(view: &mut ViewState, sources: &Sources) -> Vec<Effect> {
    view.highlighted = None;
    if let Some(seen) = &mut view.chat_seen {
        seen.end.go_there();
    }
    match shown(view, sources) {
        Some((chat, _, Some(window))) if window.has_newer && !window.loading => {
            vec![call(chat, ChatCall::JumpToLatest)]
        }
        _ => Vec::new(),
    }
}
