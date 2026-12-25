//! The chat of a channel, as state
//! (`docs/architecture/03-protocol-v2.md` section 5.6,
//! `docs/architecture/08-client-design.md` section 2).
//!
//! A session keeps a [`Chat`] for every channel whose chat the user has
//! open ([`SessionState::chats`](crate::SessionState::chats)), at most
//! [`MAX_OPEN_CHATS`](crate::limits::MAX_OPEN_CHATS) of them. A chat is a
//! window of messages, not the whole history: a table of [`ChatMessage`]
//! rows ordered by their [`MessageKey`], which is the order they were sent
//! in, with the messages this client is still sending at the end.
//!
//! | What | Where it is |
//! |---|---|
//! | The window, who is typing, the uploads of the draft, how long slow mode holds the next message back | [`Chat`] |
//! | One message: author, time, text, reply, attachments, reactions, pin, edit, and for the user's own whether it was delivered | [`ChatMessage`], [`Delivery`] |
//! | Unread messages and mentions of every channel, open or not | [`SessionState::read_states`](crate::SessionState::read_states) |
//! | What a server sent that a client does not keep | [`ChatDiagnostics`] |
//!
//! The pure parts are in the private modules: the window (`window`), the
//! arithmetic of the unread markers and the debounce of `AckRead`
//! (`unread`), who is typing (`typing`), and what a message of a server
//! must look like to become a row (`validate`). The session task
//! (`session::chat`) connects them to the wire.
//!
//! # Untrusted input
//!
//! A message is checked before it becomes a row, wherever it comes from:
//! an event, a page of history, a search, the answer to a send. One that
//! breaks a rule of the protocol (an id of 0, more than ten attachments,
//! more than twenty reactions, a U+0000 or more characters than any server
//! may allow, an attachment without a SHA-512) is dropped and counted in
//! [`ChatDiagnostics`]; the connection stays. Text is kept as data: the
//! engine never parses it, never builds a path from a file name, and never
//! writes it to a log.

pub(crate) mod typing;
pub(crate) mod unread;
pub(crate) mod validate;
pub(crate) mod window;

use core::time::Duration;
use std::sync::Arc;
use std::time::Instant;

use parties_proto::text::TextError;
use parties_proto::v2;
use thiserror::Error;

use crate::error::RequestError;
use crate::state::Table;
use crate::transfer::{TransferError, TransferId};

/// The key of a row of a chat window.
///
/// A message the server holds is keyed by its id, which sorts by the time
/// it was sent. A message this client is still sending, or failed to send,
/// has a key of its own that sorts behind every message of the server, in
/// the order the messages were written.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct MessageKey(u64);

impl MessageKey {
    /// The bit that marks a key this client made. An id of a server stays
    /// below it until the year 2095
    /// (`docs/architecture/03-protocol-v2.md` section 5.2).
    const LOCAL: u64 = 1 << 63;

    /// The key of the message with this id, when it is an id a server can
    /// assign: not 0, and below 2^63.
    #[must_use]
    pub const fn of_id(id: u64) -> Option<Self> {
        if id == 0 || id >= Self::LOCAL {
            None
        } else {
            Some(Self(id))
        }
    }

    /// The key of the `n`th message this client wrote in a session.
    pub(crate) const fn local(n: u64) -> Self {
        Self(Self::LOCAL | n)
    }

    /// The first key that is not the server's.
    pub(crate) const FIRST_LOCAL: Self = Self(Self::LOCAL);

    /// The lowest key.
    pub(crate) const FIRST: Self = Self(0);

    /// The id of the message on the server; `None` for a message that was
    /// not delivered.
    #[must_use]
    pub const fn server_id(self) -> Option<u64> {
        if self.is_local() { None } else { Some(self.0) }
    }

    /// Whether the key is one this client made: the message is being sent,
    /// or failed.
    #[must_use]
    pub const fn is_local(self) -> bool {
        self.0 & Self::LOCAL != 0
    }

    /// The key as a number, for a user interface that keys rows by it.
    #[must_use]
    pub const fn get(self) -> u64 {
        self.0
    }
}

/// Whether a message reached the server.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Delivery {
    /// The server holds the message: every message of someone else, and
    /// the user's own once the server answered.
    Sent,
    /// The user wrote it and the server has not answered yet, or an upload
    /// of the message is still under way.
    Sending,
    /// The server refused it, did not answer in time, or an upload of the
    /// message failed. [`SessionHandle::retry_message`](crate::SessionHandle::retry_message)
    /// sends it again, [`SessionHandle::discard_message`](crate::SessionHandle::discard_message)
    /// drops it.
    Failed(ChatError),
}

/// One emoji on a message.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChatReaction {
    /// The emoji. Text of the server, checked to be an emoji sequence.
    pub emoji: String,
    /// How many members reacted with it.
    pub count: u32,
    /// The user is one of them.
    pub me: bool,
    /// The members who are known to have reacted with it. The wire names a
    /// member only when a reaction changes, so this is who reacted while
    /// the message was in the window (and the user, when `me` is set): at
    /// most [`MAX_KNOWN_REACTORS`](crate::limits::MAX_KNOWN_REACTORS), and
    /// possibly fewer than `count`.
    pub users: Vec<u64>,
}

/// One message of a chat window.
///
/// Every text in it is text of the server or of another member: untrusted,
/// to be shown as text and never interpreted.
#[derive(Clone, Debug, PartialEq)]
pub struct ChatMessage {
    /// The key of the row.
    pub key: MessageKey,
    /// The channel the message is in.
    pub channel_id: u64,
    /// The member who wrote it; 0 for a message of the server
    /// ([`ChatMessage::system`]). The author may no longer be a member
    /// ([`SessionState::former`](crate::SessionState::former)).
    pub author_id: u64,
    /// When it was sent, in milliseconds since the Unix epoch: the time in
    /// the id of the message. For a message that was not delivered, when
    /// the user wrote it, by the clock of this device.
    pub sent_at_ms: u64,
    /// The text as the author wrote it. The place of a mention is written
    /// `<@id>` for a member and `<@&id>` for a role.
    pub text: String,
    /// The message this one answers, as much of it as the line above a
    /// reply shows.
    pub reply_to: Option<v2::ReplyReference>,
    /// The files of the message, at most ten. A name in them is data: it
    /// names no file on this device.
    pub attachments: Vec<v2::Attachment>,
    /// The reactions, at most twenty different emoji, in the order they
    /// were first used.
    pub reactions: Vec<ChatReaction>,
    /// Who the message notifies.
    pub mentions: v2::Mentions,
    /// The message mentions the user: by name, through a role, or as
    /// everyone.
    pub mentions_me: bool,
    /// When the text was last edited, in milliseconds since the Unix
    /// epoch; 0 when it never was.
    pub edited_at_ms: u64,
    /// The message is pinned in its channel.
    pub pinned: bool,
    /// Set for a message the server wrote: what it says.
    pub system: Option<v2::SystemNotice>,
    /// Whether the message reached the server.
    pub delivery: Delivery,
}

/// Which page of a chat's history is being fetched.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HistoryLoad {
    /// The newest messages: when the chat opens, after a reconnect, and
    /// for [`SessionHandle::jump_to_latest`](crate::SessionHandle::jump_to_latest).
    Newest,
    /// The messages before the first row.
    Older,
    /// The messages after the last row of the server.
    Newer,
    /// The messages around one message.
    Around(u64),
}

/// The chat of one channel: a window of its messages and what goes with
/// it. See the [module documentation](self).
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub struct Chat {
    /// The channel.
    pub channel_id: u64,
    /// The window: at most
    /// [`MAX_WINDOW_MESSAGES`](crate::limits::MAX_WINDOW_MESSAGES) messages
    /// of the server, in the order they were sent, followed by at most
    /// [`MAX_UNSENT_MESSAGES`](crate::limits::MAX_UNSENT_MESSAGES) of the
    /// user's that were not delivered.
    pub messages: Table<MessageKey, ChatMessage>,
    /// The first page arrived: the window shows the chat, even when it is
    /// empty.
    pub loaded: bool,
    /// A page is being fetched.
    pub loading: Option<HistoryLoad>,
    /// The channel has messages before the first row.
    pub has_older: bool,
    /// The window does not reach the newest message: it was moved back in
    /// time, or grew too large at its far end. New messages are then not
    /// added to it; they only move the unread marker.
    pub has_newer: bool,
    /// The members who are typing, the user excluded, in the order they
    /// started. A row lasts ten seconds, or until a message of the member
    /// arrives.
    pub typing: Arc<[u64]>,
    /// The server said to wait before the next message of this channel
    /// (slow mode, or the rate of the chat): until this instant nothing is
    /// sent, and a send is refused with [`ChatError::SlowMode`].
    pub send_blocked_until: Option<Instant>,
    /// The uploads of the message being written, in the order they were
    /// added: rows of [`SessionState::transfers`](crate::SessionState::transfers).
    pub uploads: Arc<[TransferId]>,
}

impl Chat {
    pub(crate) fn new(channel_id: u64) -> Self {
        Self {
            channel_id,
            messages: Table::default(),
            loaded: false,
            loading: None,
            has_older: false,
            has_newer: false,
            typing: Arc::from([]),
            send_blocked_until: None,
            uploads: Arc::from([]),
        }
    }

    /// The id of the newest message of the server in the window.
    #[must_use]
    pub fn newest_id(&self) -> Option<u64> {
        self.messages
            .ids_in(MessageKey::FIRST..MessageKey::FIRST_LOCAL)
            .next_back()
            .and_then(MessageKey::server_id)
    }

    /// The id of the oldest message in the window.
    #[must_use]
    pub fn oldest_id(&self) -> Option<u64> {
        self.messages
            .ids_in(MessageKey::FIRST..MessageKey::FIRST_LOCAL)
            .next()
            .and_then(MessageKey::server_id)
    }

    /// The message of the server with this id, when the window holds it.
    #[must_use]
    pub fn message(&self, id: u64) -> Option<&Arc<ChatMessage>> {
        self.messages.get(MessageKey::of_id(id)?)
    }
}

/// A message to send.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct NewMessage {
    /// The text. It is sent as written: not trimmed, not normalised.
    pub text: String,
    /// The id of the message this one answers, in the same channel.
    pub reply_to: Option<u64>,
    /// The uploads to attach: uploads of this chat's draft
    /// ([`Chat::uploads`]), at most ten. The message is sent once every
    /// one of them is complete.
    pub attachments: Vec<TransferId>,
    /// Who the message notifies. The engine does not read mentions out of
    /// the text: whoever wrote `<@id>` into it lists the id here.
    pub mentions: v2::Mentions,
}

impl NewMessage {
    /// A message that is only text.
    #[must_use]
    pub fn text(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            ..Self::default()
        }
    }
}

/// What to search for.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SearchQuery {
    /// Words separated by white space; a message matches when its text
    /// holds every one of them.
    pub text: String,
    /// Only this channel; `None` for every channel the member may read.
    pub channel_id: Option<u64>,
    /// Only messages of this author.
    pub author_id: Option<u64>,
    /// Only messages that have an attachment.
    pub has_attachment: bool,
    /// Continues a search: only messages older than this one, which is the
    /// last message of the page before.
    pub before_id: Option<u64>,
    /// How many messages at most; 0 for the default of 25. At most 50.
    pub limit: u32,
}

/// One page of what a search found, newest first.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SearchResults {
    /// The messages.
    pub messages: Vec<ChatMessage>,
    /// No older message matches.
    pub reached_end: bool,
    /// How many messages of the page were left out because they break a
    /// rule of the protocol.
    pub dropped: usize,
}

/// Why a call of the chat did not succeed, and why a message was not
/// delivered.
#[derive(Clone, Debug, PartialEq, Eq, Error)]
pub enum ChatError {
    /// The text breaks a rule of the protocol: it is empty, too long for
    /// this server, or holds a character that is not allowed. Nothing was
    /// sent. The rules are those the server applies
    /// (`parties_proto::text`).
    #[error("the text is not allowed: {0}")]
    Text(#[from] TextError),
    /// More attachments than a message may have. Nothing was sent.
    #[error("a message has at most ten attachments")]
    TooManyAttachments,
    /// More mentioned members and roles than a message may have. Nothing
    /// was sent.
    #[error("a message mentions at most fifty members and roles")]
    TooManyMentions,
    /// The channel is not one the mirror holds, or it is a category, which
    /// has no chat.
    #[error("the channel has no chat")]
    NoSuchChannel,
    /// The chat of the channel is not open.
    #[error("the chat of the channel is not open")]
    NotOpen,
    /// The window holds no such message, or it is not in the state the
    /// call needs.
    #[error("there is no such message")]
    NoSuchMessage,
    /// An attachment names no upload of this chat's draft.
    #[error("there is no such upload in the draft of this chat")]
    NoSuchUpload,
    /// An upload of the message failed or was cancelled.
    #[error("an upload of the message failed: {0}")]
    Upload(TransferError),
    /// The server said to wait before the next message of this channel.
    /// Nothing is sent while the wait runs.
    #[error("slow mode: the next message may be sent in {retry_after:?}")]
    SlowMode {
        /// How long is left.
        retry_after: Duration,
    },
    /// As many messages of the chat wait to be delivered, or failed, as
    /// may ([`MAX_UNSENT_MESSAGES`](crate::limits::MAX_UNSENT_MESSAGES)).
    #[error("too many messages of this chat were not delivered")]
    TooManyUnsent,
    /// Another page of this chat is being fetched.
    #[error("another page of this chat is being fetched")]
    Busy,
    /// The request failed: what the server answered, or what went wrong on
    /// the way.
    #[error(transparent)]
    Request(#[from] RequestError),
}

/// What a server sent about the chat that the session did not keep, and
/// what it could not do. Counted since the session began; a server that
/// keeps to the protocol leaves every counter at zero.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct ChatDiagnostics {
    /// Messages that break a rule of the protocol, in events, in pages and
    /// in answers: dropped.
    pub messages_dropped: u64,
    /// Events about a message that break a rule: an edit whose text is not
    /// allowed, a reaction that is no emoji or one more than a message may
    /// have. Ignored.
    pub events_ignored: u64,
    /// Pages of history that could not be used: more messages than were
    /// asked for, or frames that are not the page. The window stayed as it
    /// was.
    pub pages_refused: u64,
    /// Profile pictures that were not taken: larger than a picture may be,
    /// not the bytes of their hash, or not the format they claim.
    pub pictures_refused: u64,
    /// Transfers a server broke: more bytes than announced, a reply that
    /// is not one, a download that is not the attachment.
    pub transfers_refused: u64,
}
