//! The chat of a session: what connects the windows, the unread markers
//! and the typing rows of [`crate::chat`] to the wire.
//!
//! Everything here runs in the session task, the single writer. A caller's
//! command changes the state at once and queues what the server has to be
//! told; an event of the server changes the rows of the chats that are
//! open; a page of history arrives on a bulk stream and is merged.
//!
//! # Order
//!
//! Events travel on the control stream and pages on streams of their own,
//! so a page can arrive before or after an event that is older or newer
//! than it. Two rules keep a window right whatever the order:
//!
//! - While a page of a chat is fetched, the events of that chat are
//!   applied as they come and also kept; when the page is in, they are
//!   applied again, on top of it. A message that was deleted while the
//!   page was on its way is then gone, and one that was posted is there.
//! - `MessageCreated` never replaces a row the window holds: the row came
//!   from a page or from the answer to a send, and is at least as new.
//!
//! # A send
//!
//! A message the user sends is a row at once, with a key of this client
//! and the delivery [`Delivery::Sending`]. The answer of the server
//! replaces it with the server's message. The event that announces the
//! same message to everybody may come before the answer or after it:
//! before, the oldest message under way with the same content is taken to
//! be the one and its row is replaced then; after, the row is there
//! already. Either way one row is left.
//!
//! # After a reconnect
//!
//! Protocol 2.0 sends a full snapshot on every connect and nothing of what
//! happened in a chat meanwhile, so every open window is behind by an
//! unknown amount. The session fetches the newest page of each (the
//! largest the protocol allows). If the page reaches back to the newest
//! message the window held, the gap is closed: what is new is added, what
//! the page should hold and does not was deleted. If it does not reach
//! back, more was missed than a page holds, and the page replaces the
//! window.

use std::collections::BTreeMap;
use std::sync::Arc;

use parties_proto::limits::{MAX_ATTACHMENTS_PER_MESSAGE, MAX_MENTIONS_PER_MESSAGE};
use parties_proto::text;
use parties_proto::v2::{
    self, Response, client_frame::Body, event, fetch_history::Anchor, response::Payload,
};
use tokio::sync::oneshot;
use tokio::time::Instant;

use super::task::{Answer, BulkAnswer, BulkJob, Live, SessionTask};
use crate::chat::typing::{TypingNotice, Typists};
use crate::chat::unread::{self, AckQueue, Mentions};
use crate::chat::validate::{self, Reader};
use crate::chat::window::{Page, Rows, Window};
use crate::chat::{
    Chat, ChatDiagnostics, ChatError, ChatMessage, Delivery, HistoryLoad, MessageKey, NewMessage,
};
use crate::error::RequestError;
use crate::limits::{
    CHAT_PAGE_MESSAGES, CHAT_RESYNC_MESSAGES, MARK_READ_DELAY, MAX_DEFERRED_CHAT_EVENTS,
    MAX_OPEN_CHATS, MAX_PENDING_ACKS, MAX_TYPING_ROWS, MAX_UNSENT_MESSAGES, MAX_WINDOW_MESSAGES,
    TYPING_EXPIRY, TYPING_INTERVAL,
};
use crate::state::{Change, Row};
use crate::transfer::{TransferError, TransferId, TransferStatus};

/// Where the answer to a command of the chat goes.
pub(crate) type ChatReply<T> = oneshot::Sender<Result<T, ChatError>>;

/// What a caller asks of the chat of a session.
pub(crate) enum ChatCommand {
    /// Open the chat of a channel and fetch its newest page.
    Open {
        channel_id: u64,
        reply: ChatReply<()>,
    },
    /// Close a chat.
    Close { channel_id: u64 },
    /// Fetch another page of an open chat.
    Load {
        channel_id: u64,
        load: HistoryLoad,
        reply: ChatReply<()>,
    },
    /// The user read a channel up to a message.
    MarkRead { channel_id: u64, message_id: u64 },
    /// Send a message.
    Send {
        channel_id: u64,
        message: NewMessage,
        reply: ChatReply<MessageKey>,
    },
    /// Send a failed message again.
    Retry {
        channel_id: u64,
        key: MessageKey,
        reply: ChatReply<()>,
    },
    /// Drop a failed message.
    Discard {
        channel_id: u64,
        key: MessageKey,
        reply: ChatReply<()>,
    },
    /// The user is typing.
    Typing { channel_id: u64 },
}

/// What an OK response to a request of the chat changes in the open
/// windows, before the event that says the same arrives.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum ChatEffect {
    /// The message is gone.
    Deleted(u64),
    /// The message is pinned, or not.
    Pinned(u64, bool),
    /// The user reacted to the message, or took a reaction back.
    Reacted {
        message_id: u64,
        emoji: String,
        added: bool,
    },
}

impl ChatEffect {
    /// The effect of a request, when it has one.
    pub(super) fn of(body: &Body) -> Option<Self> {
        Some(match body {
            Body::DeleteMessage(request) => Self::Deleted(request.message_id),
            Body::PinMessage(request) => Self::Pinned(request.message_id, true),
            Body::UnpinMessage(request) => Self::Pinned(request.message_id, false),
            Body::AddReaction(request) => Self::Reacted {
                message_id: request.message_id,
                emoji: request.emoji.clone(),
                added: true,
            },
            // Someone else's reaction is the event's to report.
            Body::RemoveReaction(request) if request.user_id == 0 => Self::Reacted {
                message_id: request.message_id,
                emoji: request.emoji.clone(),
                added: false,
            },
            _ => return None,
        })
    }
}

/// Where a message of the user stands on its way.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Sending {
    /// It is sent as soon as its uploads are complete and the session is
    /// connected.
    Waiting,
    /// The request is under way.
    InFlight,
    /// It failed; the row says why.
    Failed,
}

/// A message of the user the server has not confirmed.
struct Unsent {
    text: String,
    reply_to: u64,
    mentions: v2::Mentions,
    /// The uploads the message is sent with.
    uploads: Vec<TransferId>,
    state: Sending,
    /// The row as the user wrote it.
    row: ChatMessage,
    /// The id of the message of the server that an event announced and
    /// that was taken to be this one, before the answer came.
    announced: Option<u64>,
}

/// A page of history that is being fetched.
struct Fetch {
    load: HistoryLoad,
    page: Page,
    /// The events of the chat that arrived meanwhile, at most
    /// [`MAX_DEFERRED_CHAT_EVENTS`].
    deferred: Vec<Arc<event::Body>>,
    /// More events arrived than are kept.
    overflowed: bool,
    waiters: Vec<ChatReply<()>>,
}

/// One open chat.
struct OpenChat {
    window: Window,
    /// When the chat was last used, on the hub's counter.
    used: u64,
    loaded: bool,
    fetch: Option<Fetch>,
    typists: Typists,
    notice: TypingNotice,
    /// At most [`MAX_UNSENT_MESSAGES`].
    unsent: BTreeMap<MessageKey, Unsent>,
    blocked_until: Option<Instant>,
    /// The uploads of the draft.
    uploads: Vec<TransferId>,
}

impl OpenChat {
    fn new() -> Self {
        Self {
            window: Window::new(MAX_WINDOW_MESSAGES),
            used: 0,
            loaded: false,
            fetch: None,
            typists: Typists::new(TYPING_EXPIRY, MAX_TYPING_ROWS),
            notice: TypingNotice::new(TYPING_INTERVAL),
            unsent: BTreeMap::new(),
            blocked_until: None,
            uploads: Vec::new(),
        }
    }

    /// The chat as it is published.
    fn snapshot(&self, channel_id: u64) -> Chat {
        let mut chat = Chat::new(channel_id);
        chat.messages = self.window.rows().clone();
        chat.loaded = self.loaded;
        chat.loading = self.fetch.as_ref().map(|fetch| fetch.load);
        chat.has_older = self.window.has_older;
        chat.has_newer = self.window.has_newer;
        chat.typing = self.typists.users().into();
        chat.send_blocked_until = self.blocked_until.map(Instant::into_std);
        chat.uploads = self.uploads.as_slice().into();
        chat
    }

    /// A message of the server arrived for this chat.
    fn took(&mut self, row: ChatMessage, me: u64, rows: &mut Rows) {
        // A row the window holds came from a page or from an answer: it
        // is at least as new as the event.
        if self.window.row(row.key).is_some() {
            return;
        }
        if row.author_id == me {
            // The answer to a send of this session may still be on its
            // way: the oldest message under way with this content is
            // taken to be the one.
            let reply_to = row.reply_to.as_ref().map_or(0, |reply| reply.message_id);
            let twin = self.unsent.iter_mut().find(|(_, unsent)| {
                unsent.state == Sending::InFlight
                    && unsent.announced.is_none()
                    && unsent.text == row.text
                    && unsent.reply_to == reply_to
                    && unsent.uploads.len() == row.attachments.len()
            });
            if let Some((key, unsent)) = twin {
                unsent.announced = row.key.server_id();
                self.window.resolve(*key, row, rows);
                return;
            }
        }
        self.window.insert_live(row, rows);
    }

    /// The newest message of the channel, when the window knows it: 0 for
    /// a channel without messages.
    fn known_newest(&self) -> Option<u64> {
        let follows = self.loaded && !self.window.has_newer;
        let known = self.window.newest().is_some() || !self.window.has_older;
        (follows && known).then(|| self.window.newest().unwrap_or(0))
    }

    /// What the window knows about the mentions a marker passes when it
    /// moves from `from` to `to`, and about those behind `to`.
    fn mentions(&self, from: u64, to: u64) -> Mentions {
        let mut passed = 0;
        let mut left = 0;
        for row in self.window.rows().values() {
            let Some(id) = row.key.server_id() else {
                continue;
            };
            if row.mentions_me && id > from {
                if id <= to {
                    passed += 1;
                } else {
                    left += 1;
                }
            }
        }
        // Everything behind the new marker is in the window when the
        // window follows the chat and reaches back to the marker.
        let reaches =
            self.window.oldest().is_some_and(|oldest| oldest <= to) || !self.window.has_older;
        let covered = self.loaded && !self.window.has_newer && reaches;
        Mentions {
            passed,
            left: covered.then_some(left),
        }
    }
}

/// Applies one event of a chat to its window.
fn apply_event(
    open: &mut OpenChat,
    body: &event::Body,
    channel_id: u64,
    reader: &Reader,
    rows: &mut Rows,
    diagnostics: &mut ChatDiagnostics,
) {
    match body {
        event::Body::MessageCreated(v2::MessageCreated {
            message: Some(message),
        }) => match validate::message(message.clone(), Some(channel_id), reader) {
            Ok(row) => open.took(row, reader.user_id, rows),
            Err(_) => diagnostics.messages_dropped += 1,
        },
        event::Body::MessageUpdated(update) => {
            let mut flawed = false;
            open.window.update(
                update.message_id,
                |row| {
                    let mut changed = false;
                    if let Some(edit) = &update.edit {
                        match validate::edit(row, edit, reader) {
                            Ok(edited) => changed |= edited,
                            Err(_) => flawed = true,
                        }
                    }
                    if let Some(pinned) = update.pinned
                        && row.pinned != pinned
                    {
                        row.pinned = pinned;
                        changed = true;
                    }
                    changed
                },
                rows,
            );
            if flawed {
                diagnostics.events_ignored += 1;
            }
        }
        event::Body::MessageDeleted(deleted) => {
            if let Some(key) = MessageKey::of_id(deleted.message_id) {
                open.window.remove(key, rows);
            }
        }
        event::Body::ReactionChanged(change) => {
            let mut flawed = false;
            open.window.update(
                change.message_id,
                |row| {
                    validate::react(
                        row,
                        &change.emoji,
                        change.user_id,
                        change.added,
                        change.count,
                        reader,
                    )
                    .unwrap_or_else(|_| {
                        flawed = true;
                        false
                    })
                },
                rows,
            );
            if flawed {
                diagnostics.events_ignored += 1;
            }
        }
        _ => {}
    }
}

/// Whether two published chats differ in nothing but their messages.
fn same_meta(a: &Chat, b: &Chat) -> bool {
    a.loaded == b.loaded
        && a.loading == b.loading
        && a.has_older == b.has_older
        && a.has_newer == b.has_newer
        && a.typing == b.typing
        && a.send_blocked_until == b.send_blocked_until
        && a.uploads == b.uploads
}

/// The chats of a session.
pub(super) struct ChatHub {
    /// At most [`MAX_OPEN_CHATS`], by channel.
    chats: BTreeMap<u64, OpenChat>,
    clock: u64,
    next_local: u64,
    acks: AckQueue,
    /// Read markers to send in this round, without the queue: (channel,
    /// message).
    urgent_acks: Vec<(u64, u64)>,
    pub(super) diagnostics: ChatDiagnostics,
}

impl ChatHub {
    pub(super) fn new() -> Self {
        Self {
            chats: BTreeMap::new(),
            clock: 0,
            next_local: 0,
            acks: AckQueue::new(MARK_READ_DELAY, MAX_PENDING_ACKS),
            urgent_acks: Vec::new(),
            diagnostics: ChatDiagnostics::default(),
        }
    }

    /// When the chat next needs the clock: a read marker to send, a
    /// typing row to end.
    pub(super) fn next_timer(&self) -> Option<Instant> {
        let typing = self
            .chats
            .values()
            .filter_map(|open| open.typists.next_expiry())
            .min();
        match (self.acks.next_due(), typing) {
            (Some(ack), Some(typing)) => Some(ack.min(typing)),
            (ack, typing) => ack.or(typing),
        }
    }

    /// The uploads no message was sent with: those of the drafts and
    /// those of messages that were not delivered.
    pub(super) fn holds_upload(&self, id: TransferId) -> bool {
        self.chats.values().any(|open| {
            open.uploads.contains(&id)
                || open
                    .unsent
                    .values()
                    .any(|unsent| unsent.uploads.contains(&id))
        })
    }

    /// How many uploads the draft of a chat has; `None` when the chat is
    /// not open.
    pub(super) fn draft_len(&self, channel_id: u64) -> Option<usize> {
        self.chats.get(&channel_id).map(|open| open.uploads.len())
    }
}

impl SessionTask {
    // -----------------------------------------------------------------
    // Publishing
    // -----------------------------------------------------------------

    /// Publishes what changed in one chat: the rows, and the chat itself
    /// when something about it other than its messages changed.
    fn chat_flush(&mut self, channel_id: u64, rows: Rows) {
        let Some(open) = self.chat.chats.get(&channel_id) else {
            return;
        };
        for row in rows {
            self.batch.push(Change::Message { channel_id, row });
        }
        let chat = open.snapshot(channel_id);
        let published = self.state.chats.get(channel_id);
        let meta = published.is_none_or(|old| !same_meta(old, &chat));
        let messages = published.is_none_or(|old| !old.messages.same(&chat.messages));
        if !meta && !messages {
            return;
        }
        let row = self.state.chats.put(channel_id, chat);
        if meta {
            self.batch
                .push(Change::Chat(Row::Upserted(channel_id, row)));
        }
    }

    // -----------------------------------------------------------------
    // Commands
    // -----------------------------------------------------------------

    /// Carries out a command of the chat. `live` is the connection, when
    /// there is one.
    pub(super) fn chat_command(&mut self, live: Option<&mut Live>, command: ChatCommand) {
        match command {
            ChatCommand::Open { channel_id, reply } => self.chat_open(live, channel_id, reply),
            ChatCommand::Close { channel_id } => self.chat_close(channel_id),
            ChatCommand::Load {
                channel_id,
                load,
                reply,
            } => self.chat_load(live, channel_id, load, Some(reply)),
            ChatCommand::MarkRead {
                channel_id,
                message_id,
            } => self.chat_mark_read(channel_id, message_id),
            ChatCommand::Send {
                channel_id,
                message,
                reply,
            } => {
                let queued = self.chat_queue(channel_id, message);
                // The row is published before the caller hears of it.
                self.publish();
                let _ = reply.send(queued);
            }
            ChatCommand::Retry {
                channel_id,
                key,
                reply,
            } => {
                let retried = self.chat_retry(channel_id, key);
                self.publish();
                let _ = reply.send(retried);
            }
            ChatCommand::Discard {
                channel_id,
                key,
                reply,
            } => {
                let discarded = self.chat_discard(channel_id, key);
                self.publish();
                let _ = reply.send(discarded);
            }
            ChatCommand::Typing { channel_id } => {
                let Some(live) = live else {
                    return;
                };
                let now = Instant::now();
                let due = self
                    .chat
                    .chats
                    .get_mut(&channel_id)
                    .is_some_and(|open| open.notice.typed(now));
                if due {
                    let typing = Body::Typing(v2::Typing { channel_id });
                    self.send(live, typing, String::new(), Answer::Quiet);
                }
            }
        }
    }

    fn chat_open(&mut self, live: Option<&mut Live>, channel_id: u64, reply: ChatReply<()>) {
        if !self.state.has_chat(channel_id) {
            let _ = reply.send(Err(ChatError::NoSuchChannel));
            return;
        }
        self.chat.clock += 1;
        let clock = self.chat.clock;
        if let Some(open) = self.chat.chats.get_mut(&channel_id) {
            open.used = clock;
            if open.loaded && open.fetch.is_none() {
                let _ = reply.send(Ok(()));
                return;
            }
        } else {
            // The chat that was used longest ago makes room.
            while self.chat.chats.len() >= MAX_OPEN_CHATS {
                let oldest = self
                    .chat
                    .chats
                    .iter()
                    .min_by_key(|(_, open)| open.used)
                    .map(|(channel_id, _)| *channel_id);
                match oldest {
                    Some(oldest) => self.chat_close(oldest),
                    None => break,
                }
            }
            let mut open = OpenChat::new();
            open.used = clock;
            self.chat.chats.insert(channel_id, open);
            self.chat_flush(channel_id, Rows::new());
        }
        self.chat_load(live, channel_id, HistoryLoad::Newest, Some(reply));
    }

    /// Closes a chat: its window goes, the uploads of its draft and of
    /// its undelivered messages are cancelled, and whoever waits for a
    /// page of it is told.
    pub(super) fn chat_close(&mut self, channel_id: u64) {
        let Some(open) = self.chat.chats.remove(&channel_id) else {
            return;
        };
        if let Some(fetch) = open.fetch {
            for waiter in fetch.waiters {
                let _ = waiter.send(Err(ChatError::NotOpen));
            }
        }
        let uploads = open
            .uploads
            .into_iter()
            .chain(open.unsent.into_values().flat_map(|unsent| unsent.uploads));
        for upload in uploads {
            self.transfer_remove(upload);
        }
        if self.state.chats.remove(channel_id) {
            self.batch.push(Change::Chat(Row::Removed(channel_id)));
        }
    }

    /// Starts fetching a page of an open chat.
    fn chat_load(
        &mut self,
        live: Option<&mut Live>,
        channel_id: u64,
        load: HistoryLoad,
        reply: Option<ChatReply<()>>,
    ) {
        let answer = |reply: Option<ChatReply<()>>, error: ChatError| {
            if let Some(reply) = reply {
                let _ = reply.send(Err(error));
            }
        };
        let Some(open) = self.chat.chats.get_mut(&channel_id) else {
            return answer(reply, ChatError::NotOpen);
        };
        if let Some(fetch) = &mut open.fetch {
            // The same page is on its way already.
            if fetch.load == load {
                fetch.waiters.extend(reply);
                return;
            }
            return answer(reply, ChatError::Busy);
        }
        // Nothing lies before the start of a channel, and nothing behind a
        // window that follows its chat: the server need not be asked.
        let nothing = open.loaded
            && match load {
                HistoryLoad::Older => !open.window.has_older,
                HistoryLoad::Newer => !open.window.has_newer,
                HistoryLoad::Newest | HistoryLoad::Around(_) => false,
            };
        if nothing {
            if let Some(reply) = reply {
                let _ = reply.send(Ok(()));
            }
            return;
        }
        let Some(live) = live else {
            return answer(reply, RequestError::NotConnected.into());
        };
        // A page before or after nothing is the newest page.
        let (page, anchor) = match load {
            HistoryLoad::Older => match open.window.oldest() {
                Some(oldest) => (Page::Older(oldest), Some(Anchor::BeforeId(oldest))),
                None => (Page::Newest, None),
            },
            HistoryLoad::Newer => match open.window.newest() {
                Some(newest) => (Page::Newer(newest), Some(Anchor::AfterId(newest))),
                None => (Page::Newest, None),
            },
            HistoryLoad::Around(id) => (Page::Around, Some(Anchor::AroundId(id))),
            HistoryLoad::Newest => (Page::Newest, None),
        };
        // Bringing a window up to date asks for as much as a page may
        // hold: the more it holds, the larger the gap it can close.
        let limit = if page == Page::Newest && open.window.server_len() > 0 {
            CHAT_RESYNC_MESSAGES
        } else {
            CHAT_PAGE_MESSAGES
        };
        open.fetch = Some(Fetch {
            load,
            page,
            deferred: Vec::new(),
            overflowed: false,
            waiters: reply.into_iter().collect(),
        });
        let request = Body::FetchHistory(v2::FetchHistory {
            channel_id,
            anchor,
            limit,
        });
        self.chat_flush(channel_id, Rows::new());
        self.bulk(
            live,
            BulkJob {
                body: request,
                answer: BulkAnswer::History { channel_id },
            },
        );
    }

    /// A page of history arrived, or its request failed.
    pub(super) fn chat_page(&mut self, channel_id: u64, result: Result<Response, RequestError>) {
        let reader = Reader::of(&self.state);
        let Some(open) = self.chat.chats.get_mut(&channel_id) else {
            return;
        };
        let Some(fetch) = open.fetch.take() else {
            return;
        };
        let page = match result {
            Ok(Response {
                payload: Some(Payload::FetchHistory(page)),
                ..
            }) => Ok(page),
            Ok(_) => Err(RequestError::MalformedResponse),
            Err(error) => Err(error),
        };
        let mut rows = Rows::new();
        let mut again = false;
        let outcome = match page {
            Ok(page) => {
                let mut messages = Vec::with_capacity(page.messages.len());
                for message in page.messages {
                    match validate::message(message, Some(channel_id), &reader) {
                        Ok(row) => messages.push(row),
                        Err(_) => self.chat.diagnostics.messages_dropped += 1,
                    }
                }
                let merged = open.window.merge(
                    fetch.page,
                    messages,
                    page.reached_start,
                    page.reached_end,
                    &mut rows,
                );
                self.chat.diagnostics.messages_dropped += merged.misplaced as u64;
                open.loaded = true;
                // What happened while the page was on its way, on top of
                // it.
                for body in &fetch.deferred {
                    apply_event(
                        open,
                        body,
                        channel_id,
                        &reader,
                        &mut rows,
                        &mut self.chat.diagnostics,
                    );
                }
                again = fetch.overflowed;
                Ok(())
            }
            Err(error) => {
                if error == RequestError::MalformedResponse {
                    self.chat.diagnostics.pages_refused += 1;
                }
                Err(ChatError::Request(error))
            }
        };
        self.chat_flush(channel_id, rows);
        // The page is published before the callers hear of it.
        self.publish();
        for waiter in fetch.waiters {
            let _ = waiter.send(outcome.clone());
        }
        if again && !self.chat_stale.contains(&channel_id) {
            self.chat_stale.push(channel_id);
        }
    }

    // -----------------------------------------------------------------
    // Events
    // -----------------------------------------------------------------

    /// One event of the chat, after the mirror applied it.
    pub(super) fn chat_event(&mut self, body: &Arc<event::Body>) {
        use event::Body as Event;

        let channel_id = match &**body {
            Event::MessageCreated(v2::MessageCreated {
                message: Some(message),
            }) => message.channel_id,
            Event::MessageUpdated(update) => update.channel_id,
            Event::MessageDeleted(deleted) => deleted.channel_id,
            Event::ReactionChanged(change) => change.channel_id,
            Event::TypingStarted(typing) => typing.channel_id,
            _ => return,
        };
        let reader = Reader::of(&self.state);
        let now = Instant::now();

        // What the user wrote, here or on another device, they have read.
        if let Event::MessageCreated(v2::MessageCreated {
            message: Some(message),
        }) = &**body
            && message.author_id == reader.user_id
        {
            self.chat_mark_read(channel_id, message.id);
        }

        let Some(open) = self.chat.chats.get_mut(&channel_id) else {
            return;
        };
        let mut rows = Rows::new();
        match &**body {
            Event::TypingStarted(typing) => {
                if typing.user_id != 0 && typing.user_id != reader.user_id {
                    open.typists.started(typing.user_id, now);
                }
            }
            event => {
                if let Some(fetch) = &mut open.fetch {
                    if fetch.deferred.len() < MAX_DEFERRED_CHAT_EVENTS {
                        fetch.deferred.push(Arc::clone(body));
                    } else {
                        fetch.overflowed = true;
                    }
                }
                if let Event::MessageCreated(v2::MessageCreated {
                    message: Some(message),
                }) = event
                {
                    open.typists.stopped(message.author_id);
                }
                // A deleted message no longer counts as unread.
                let deleted = match event {
                    Event::MessageDeleted(deleted) => Some((
                        deleted.message_id,
                        open.window
                            .get(deleted.message_id)
                            .is_some_and(|row| row.mentions_me),
                    )),
                    _ => None,
                };
                apply_event(
                    open,
                    event,
                    channel_id,
                    &reader,
                    &mut rows,
                    &mut self.chat.diagnostics,
                );
                if let Some((message_id, mentioned)) = deleted
                    && let Some(current) = self.state.read_states.get(channel_id)
                {
                    let mut marker = **current;
                    if unread::deleted(&mut marker, message_id, mentioned, open.known_newest())
                        && let Ok(Some(row)) = self.state.read_states.upsert(channel_id, marker)
                    {
                        self.batch
                            .push(Change::ReadState(Row::Upserted(channel_id, row)));
                    }
                }
            }
        }
        self.chat_flush(channel_id, rows);
    }

    /// A channel is gone, or the member may no longer view it.
    pub(super) fn chat_channel_gone(&mut self, channel_id: u64) {
        self.chat_close(channel_id);
        self.chat.acks.forget(channel_id);
    }

    /// A request of the chat that a caller sent by itself was answered
    /// with OK: the message it returns is the newest version of its row.
    pub(super) fn chat_response(&mut self, response: &Response) {
        let (Some(Payload::SendMessage(result)) | Some(Payload::EditMessage(result))) =
            &response.payload
        else {
            return;
        };
        let Some(message) = &result.message else {
            return;
        };
        let channel_id = message.channel_id;
        let reader = Reader::of(&self.state);
        let Some(open) = self.chat.chats.get_mut(&channel_id) else {
            return;
        };
        let mut rows = Rows::new();
        match validate::message(message.clone(), Some(channel_id), &reader) {
            Ok(row) => {
                open.window.insert_live(row, &mut rows);
            }
            Err(_) => self.chat.diagnostics.messages_dropped += 1,
        }
        self.chat_flush(channel_id, rows);
    }

    /// What an OK response to a request of the chat changes at once.
    pub(super) fn chat_effect(&mut self, effect: ChatEffect) {
        let reader = Reader::of(&self.state);
        let message_id = match &effect {
            ChatEffect::Deleted(id) | ChatEffect::Pinned(id, _) => *id,
            ChatEffect::Reacted { message_id, .. } => *message_id,
        };
        let holder = self
            .chat
            .chats
            .iter()
            .find(|(_, open)| open.window.get(message_id).is_some())
            .map(|(channel_id, _)| *channel_id);
        let Some(channel_id) = holder else {
            return;
        };
        let Some(open) = self.chat.chats.get_mut(&channel_id) else {
            return;
        };
        let mut rows = Rows::new();
        match effect {
            ChatEffect::Deleted(id) => {
                if let Some(key) = MessageKey::of_id(id) {
                    open.window.remove(key, &mut rows);
                }
            }
            ChatEffect::Pinned(id, pinned) => {
                open.window.update(
                    id,
                    |row| {
                        let changed = row.pinned != pinned;
                        row.pinned = pinned;
                        changed
                    },
                    &mut rows,
                );
            }
            ChatEffect::Reacted {
                message_id,
                emoji,
                added,
            } => {
                open.window.update(
                    message_id,
                    |row| {
                        let held = row.reactions.iter().find(|seen| seen.emoji == emoji);
                        let mine = held.is_some_and(|seen| seen.me);
                        if mine == added {
                            // The event was here first.
                            return false;
                        }
                        let count = held.map_or(0, |seen| seen.count);
                        let count = if added {
                            count.saturating_add(1)
                        } else {
                            count.saturating_sub(1)
                        };
                        validate::react(row, &emoji, reader.user_id, added, count, &reader)
                            .unwrap_or(false)
                    },
                    &mut rows,
                );
            }
        }
        self.chat_flush(channel_id, rows);
    }

    // -----------------------------------------------------------------
    // Read markers
    // -----------------------------------------------------------------

    /// The user read a channel up to a message: the marker moves at once,
    /// and the server is told after a short wait, so that scrolling is
    /// one request.
    pub(super) fn chat_mark_read(&mut self, channel_id: u64, message_id: u64) {
        let Some(current) = self.state.read_states.get(channel_id) else {
            return;
        };
        let confirmed = **current;
        let mut marker = confirmed;
        let target = message_id.min(marker.last_message_id);
        let mentions = self
            .chat
            .chats
            .get(&channel_id)
            .map_or_else(Mentions::default, |open| {
                open.mentions(confirmed.last_read_id, target)
            });
        if !unread::read(&mut marker, message_id, mentions) {
            return;
        }
        let target = marker.last_read_id;
        if let Ok(Some(row)) = self.state.read_states.upsert(channel_id, marker) {
            self.batch
                .push(Change::ReadState(Row::Upserted(channel_id, row)));
        }
        let urgent = self
            .chat
            .acks
            .mark(channel_id, target, &confirmed, Instant::now());
        if let Some(target) = urgent {
            self.chat.urgent_acks.push((channel_id, target));
        }
    }

    /// The server answered an `AckRead`. A refusal puts the marker back
    /// where the server has it.
    pub(super) fn chat_acked(&mut self, channel_id: u64, result: &Result<Response, RequestError>) {
        let refused = result.as_ref().is_err_and(RequestError::is_refusal);
        let now = Instant::now();
        if result.is_err() && !refused {
            // A request that failed on the way is sent again: the marker
            // is the user's.
            self.chat.acks.retry(channel_id, now);
            return;
        }
        let Some(confirmed) = self.chat.acks.answered(channel_id, !refused, now) else {
            return;
        };
        let Some(current) = self.state.read_states.get(channel_id) else {
            return;
        };
        let mut marker = **current;
        if unread::refused(&mut marker, &confirmed)
            && let Ok(Some(row)) = self.state.read_states.upsert(channel_id, marker)
        {
            self.batch
                .push(Change::ReadState(Row::Upserted(channel_id, row)));
        }
    }

    // -----------------------------------------------------------------
    // Sending
    // -----------------------------------------------------------------

    /// Checks a message and makes it a row that waits to be sent.
    fn chat_queue(
        &mut self,
        channel_id: u64,
        message: NewMessage,
    ) -> Result<MessageKey, ChatError> {
        let now = Instant::now();
        let max_chars = text::max_message_chars(self.state.settings.max_message_chars);
        let me = self.state.user_id;
        let sent_at_ms = u64::try_from(self.shared.platform.now().unix_millis()).unwrap_or(0);
        let Some(open) = self.chat.chats.get_mut(&channel_id) else {
            return Err(ChatError::NotOpen);
        };
        if message.attachments.len() > MAX_ATTACHMENTS_PER_MESSAGE {
            return Err(ChatError::TooManyAttachments);
        }
        let mentioned = message.mentions.user_ids.len() + message.mentions.role_ids.len();
        if mentioned > MAX_MENTIONS_PER_MESSAGE {
            return Err(ChatError::TooManyMentions);
        }
        text::message(&message.text, max_chars, message.attachments.len())?;
        for (index, upload) in message.attachments.iter().enumerate() {
            let twice = message.attachments[..index].contains(upload);
            if twice || !open.uploads.contains(upload) {
                return Err(ChatError::NoSuchUpload);
            }
        }
        if open.unsent.len() >= MAX_UNSENT_MESSAGES {
            return Err(ChatError::TooManyUnsent);
        }
        if let Some(until) = open.blocked_until.filter(|until| *until > now) {
            return Err(ChatError::SlowMode {
                retry_after: until - now,
            });
        }

        // What the line above a reply shows, as far as the window knows
        // the original.
        let reply_to = message.reply_to.map(|id| match open.window.get(id) {
            Some(original) => v2::ReplyReference {
                message_id: id,
                author_id: original.author_id,
                excerpt: original
                    .text
                    .chars()
                    .take(parties_proto::limits::MAX_REPLY_EXCERPT_CHARS)
                    .collect(),
                deleted: false,
                has_attachments: !original.attachments.is_empty(),
            },
            None => v2::ReplyReference {
                message_id: id,
                ..v2::ReplyReference::default()
            },
        });
        let attachments = message
            .attachments
            .iter()
            .filter_map(|id| self.state.transfers.get(*id))
            .map(|transfer| {
                transfer
                    .attachment
                    .clone()
                    .unwrap_or_else(|| v2::Attachment {
                        name: transfer.name.clone(),
                        size: transfer.size,
                        ..v2::Attachment::default()
                    })
            })
            .collect();

        self.chat.next_local += 1;
        let key = MessageKey::local(self.chat.next_local);
        let row = ChatMessage {
            key,
            channel_id,
            author_id: me,
            sent_at_ms,
            text: message.text.clone(),
            reply_to,
            attachments,
            reactions: Vec::new(),
            mentions: message.mentions.clone(),
            mentions_me: false,
            edited_at_ms: 0,
            pinned: false,
            system: None,
            delivery: Delivery::Sending,
        };
        // The uploads are the message's now, not the draft's.
        open.uploads
            .retain(|upload| !message.attachments.contains(upload));
        // Sending the message ends the typing.
        open.notice.sent();
        let mut rows = Rows::new();
        open.window.push_local(row.clone(), &mut rows);
        open.unsent.insert(
            key,
            Unsent {
                text: message.text,
                reply_to: message.reply_to.unwrap_or(0),
                mentions: message.mentions,
                uploads: message.attachments,
                state: Sending::Waiting,
                row,
                announced: None,
            },
        );
        self.chat_flush(channel_id, rows);
        Ok(key)
    }

    fn chat_retry(&mut self, channel_id: u64, key: MessageKey) -> Result<(), ChatError> {
        let now = Instant::now();
        let Some(open) = self.chat.chats.get_mut(&channel_id) else {
            return Err(ChatError::NotOpen);
        };
        let Some(unsent) = open
            .unsent
            .get_mut(&key)
            .filter(|unsent| unsent.state == Sending::Failed)
        else {
            return Err(ChatError::NoSuchMessage);
        };
        if let Some(until) = open.blocked_until.filter(|until| *until > now) {
            return Err(ChatError::SlowMode {
                retry_after: until - now,
            });
        }
        unsent.state = Sending::Waiting;
        let mut rows = Rows::new();
        open.window.set_delivery(key, Delivery::Sending, &mut rows);
        self.chat_flush(channel_id, rows);
        Ok(())
    }

    fn chat_discard(&mut self, channel_id: u64, key: MessageKey) -> Result<(), ChatError> {
        let Some(open) = self.chat.chats.get_mut(&channel_id) else {
            return Err(ChatError::NotOpen);
        };
        // A message whose request is under way cannot be taken back.
        if open
            .unsent
            .get(&key)
            .is_none_or(|unsent| unsent.state == Sending::InFlight)
        {
            return Err(ChatError::NoSuchMessage);
        }
        let uploads = open
            .unsent
            .remove(&key)
            .map(|unsent| unsent.uploads)
            .unwrap_or_default();
        let mut rows = Rows::new();
        open.window.remove(key, &mut rows);
        self.chat_flush(channel_id, rows);
        for upload in uploads {
            self.transfer_remove(upload);
        }
        Ok(())
    }

    /// Marks a message of the user as failed.
    fn chat_fail(&mut self, channel_id: u64, key: MessageKey, error: ChatError) {
        let Some(open) = self.chat.chats.get_mut(&channel_id) else {
            return;
        };
        let Some(unsent) = open.unsent.get_mut(&key) else {
            return;
        };
        unsent.state = Sending::Failed;
        let mut rows = Rows::new();
        if unsent.announced.take().is_some() {
            // The event that was taken for this message was another one.
            open.window.push_local(unsent.row.clone(), &mut rows);
        }
        open.window
            .set_delivery(key, Delivery::Failed(error), &mut rows);
        self.chat_flush(channel_id, rows);
    }

    /// Sends the messages that wait and can go: every upload of theirs is
    /// complete. Without a connection they fail instead; a message whose
    /// upload failed fails with it.
    pub(super) fn chat_pump(&mut self, mut live: Option<&mut Live>) {
        // Read markers the queue had no room for.
        let urgent = core::mem::take(&mut self.chat.urgent_acks);
        if let Some(live) = live.as_deref_mut() {
            for (channel_id, message_id) in urgent {
                let ack = Body::AckRead(v2::AckRead {
                    channel_id,
                    message_id,
                });
                self.send(live, ack, String::new(), Answer::Quiet);
            }
            // A window that fell behind the events is brought up to date.
            for channel_id in core::mem::take(&mut self.chat_stale) {
                self.chat_load(Some(&mut *live), channel_id, HistoryLoad::Newest, None);
            }
        }

        let waiting: Vec<(u64, MessageKey)> = self
            .chat
            .chats
            .iter()
            .flat_map(|(channel_id, open)| {
                open.unsent
                    .iter()
                    .filter(|(_, unsent)| unsent.state == Sending::Waiting)
                    .map(|(key, _)| (*channel_id, *key))
            })
            .collect();
        for (channel_id, key) in waiting {
            let Some(unsent) = self
                .chat
                .chats
                .get(&channel_id)
                .and_then(|open| open.unsent.get(&key))
            else {
                continue;
            };
            // The attachments, once every upload is complete.
            let mut attachment_ids = Vec::with_capacity(unsent.uploads.len());
            let mut pending = false;
            let mut failed = None;
            for upload in &unsent.uploads {
                match self.state.transfers.get(*upload).map(|row| &**row) {
                    None => failed = Some(TransferError::NoSuchTransfer),
                    Some(row) => match (&row.status, &row.attachment) {
                        (TransferStatus::Done, Some(attachment)) => {
                            attachment_ids.push(attachment.id);
                        }
                        (TransferStatus::Failed(error), _) => failed = Some(error.clone()),
                        _ => pending = true,
                    },
                }
            }
            if let Some(error) = failed {
                self.chat_fail(channel_id, key, ChatError::Upload(error));
                continue;
            }
            if pending {
                continue;
            }
            let Some(live) = live.as_deref_mut() else {
                self.chat_fail(channel_id, key, RequestError::NotConnected.into());
                continue;
            };
            let request = Body::SendMessage(v2::SendMessage {
                channel_id,
                text: unsent.text.clone(),
                reply_to_id: unsent.reply_to,
                attachment_ids,
                mentions: Some(unsent.mentions.clone()),
            });
            if let Some(unsent) = self
                .chat
                .chats
                .get_mut(&channel_id)
                .and_then(|open| open.unsent.get_mut(&key))
            {
                unsent.state = Sending::InFlight;
            }
            self.chat_refresh_attachments(channel_id, key);
            self.send(
                live,
                request,
                String::new(),
                Answer::ChatSend { channel_id, key },
            );
        }
    }

    /// The row of a message that is about to go shows the attachments its
    /// uploads became.
    fn chat_refresh_attachments(&mut self, channel_id: u64, key: MessageKey) {
        let Some(open) = self.chat.chats.get_mut(&channel_id) else {
            return;
        };
        let Some(unsent) = open.unsent.get_mut(&key) else {
            return;
        };
        let attachments: Vec<v2::Attachment> = unsent
            .uploads
            .iter()
            .filter_map(|id| self.state.transfers.get(*id))
            .filter_map(|transfer| transfer.attachment.clone())
            .collect();
        if attachments.len() != unsent.uploads.len() || attachments == unsent.row.attachments {
            return;
        }
        unsent.row.attachments = attachments;
        let mut rows = Rows::new();
        open.window.push_local(unsent.row.clone(), &mut rows);
        self.chat_flush(channel_id, rows);
    }

    /// The server answered a send, or the request failed.
    pub(super) fn chat_sent(
        &mut self,
        channel_id: u64,
        key: MessageKey,
        result: Result<Response, RequestError>,
    ) {
        let reader = Reader::of(&self.state);
        let now = Instant::now();
        let message = match result {
            Ok(Response {
                payload:
                    Some(Payload::SendMessage(v2::MessageResult {
                        message: Some(message),
                    })),
                ..
            }) => Ok(message),
            Ok(_) => Err(RequestError::MalformedResponse),
            Err(error) => Err(error),
        };
        let Some(open) = self.chat.chats.get_mut(&channel_id) else {
            return;
        };
        if !open.unsent.contains_key(&key) {
            return;
        }
        let message = match message {
            Ok(message) => message,
            Err(error) => {
                let error = match error {
                    // Slow mode, or the rate of the chat: nothing more is
                    // sent in this channel until the wait is over.
                    RequestError::RateLimited { retry_after, .. } => {
                        open.blocked_until = Some(now + retry_after);
                        ChatError::SlowMode { retry_after }
                    }
                    error => ChatError::Request(error),
                };
                self.chat_fail(channel_id, key, error);
                // The wait is part of the chat even when the row did not
                // change.
                self.chat_flush(channel_id, Rows::new());
                return;
            }
        };

        let Some(unsent) = open.unsent.remove(&key) else {
            return;
        };
        let mut rows = Rows::new();
        let id = message.id;
        match validate::message(message, Some(channel_id), &reader) {
            // The pending row goes and the message of the server takes
            // its place; when the event was here first, it is in place.
            Ok(row) => open.window.resolve(key, row, &mut rows),
            Err(_) => {
                self.chat.diagnostics.messages_dropped += 1;
                open.window.remove(key, &mut rows);
            }
        }
        self.chat_flush(channel_id, rows);
        // The uploads became attachments of the message.
        for upload in unsent.uploads {
            self.transfer_forget(upload);
        }
        self.chat_mark_read(channel_id, id);
    }

    /// An upload of a chat was removed: it leaves the draft.
    pub(super) fn chat_upload_gone(&mut self, channel_id: u64, upload: TransferId) {
        let Some(open) = self.chat.chats.get_mut(&channel_id) else {
            return;
        };
        if open.uploads.contains(&upload) {
            open.uploads.retain(|held| *held != upload);
            self.chat_flush(channel_id, Rows::new());
        }
    }

    /// An upload was added to the draft of a chat.
    pub(super) fn chat_upload_added(&mut self, channel_id: u64, upload: TransferId) {
        if let Some(open) = self.chat.chats.get_mut(&channel_id) {
            open.uploads.push(upload);
            self.chat_flush(channel_id, Rows::new());
        }
    }

    // -----------------------------------------------------------------
    // Time and the connection
    // -----------------------------------------------------------------

    /// A timer of the chat is due: read markers are sent, typing rows end.
    pub(super) fn chat_timers(&mut self, live: Option<&mut Live>) {
        let now = Instant::now();
        let ended: Vec<u64> = self
            .chat
            .chats
            .iter_mut()
            .filter_map(|(channel_id, open)| open.typists.expire(now).then_some(*channel_id))
            .collect();
        for channel_id in ended {
            self.chat_flush(channel_id, Rows::new());
        }
        let Some(live) = live else {
            return;
        };
        for (channel_id, message_id) in self.chat.acks.take_due(now) {
            let ack = Body::AckRead(v2::AckRead {
                channel_id,
                message_id,
            });
            self.send(live, ack, String::new(), Answer::ChatAck { channel_id });
        }
    }

    /// The connection ended: nothing is on its way any more.
    pub(super) fn chat_disconnected(&mut self) {
        self.chat.acks.disconnected();
        self.chat_stale.clear();
        let channels: Vec<u64> = self.chat.chats.keys().copied().collect();
        for channel_id in channels {
            let Some(open) = self.chat.chats.get_mut(&channel_id) else {
                continue;
            };
            if let Some(fetch) = open.fetch.take() {
                for waiter in fetch.waiters {
                    let _ = waiter.send(Err(RequestError::Disconnected.into()));
                }
            }
            // Nobody is typing in a chat the session is not connected to.
            open.typists.clear();
            // Whether the server took a message that was under way is not
            // known.
            let under_way: Vec<MessageKey> = open
                .unsent
                .iter()
                .filter(|(_, unsent)| unsent.state == Sending::InFlight)
                .map(|(key, _)| *key)
                .collect();
            for key in under_way {
                self.chat_fail(channel_id, key, RequestError::Disconnected.into());
            }
            self.chat_flush(channel_id, Rows::new());
        }
    }

    /// A new connection, with a new snapshot: the chats of channels that
    /// are gone close, every window that follows its chat is brought up
    /// to date, and the read markers the server did not confirm are put
    /// on the new markers and sent again.
    pub(super) fn chat_reconnected(&mut self, live: &mut Live) {
        let now = Instant::now();
        let channels: Vec<u64> = self.chat.chats.keys().copied().collect();
        for channel_id in channels {
            if !self.state.has_chat(channel_id) {
                self.chat_channel_gone(channel_id);
                continue;
            }
            let follows = self
                .chat
                .chats
                .get(&channel_id)
                .is_some_and(|open| !open.loaded || !open.window.has_newer);
            if follows {
                self.chat_load(Some(&mut *live), channel_id, HistoryLoad::Newest, None);
            }
        }
        for (channel_id, target) in self.chat.acks.unconfirmed() {
            let Some(current) = self.state.read_states.get(channel_id) else {
                self.chat.acks.forget(channel_id);
                continue;
            };
            let confirmed = **current;
            self.chat.acks.rebase(channel_id, &confirmed, now);
            let mut marker = confirmed;
            let mentions = self
                .chat
                .chats
                .get(&channel_id)
                .map_or_else(Mentions::default, |open| {
                    open.mentions(confirmed.last_read_id, target)
                });
            if unread::read(&mut marker, target, mentions)
                && let Ok(Some(row)) = self.state.read_states.upsert(channel_id, marker)
            {
                self.batch
                    .push(Change::ReadState(Row::Upserted(channel_id, row)));
            }
        }
    }
}
