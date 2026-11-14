//! The window of a chat: a bounded run of a channel's messages.
//!
//! The window is pure: it is given messages and pages and says which rows
//! changed. It holds at most `limit` messages of the server, which follow
//! one another without a gap, and behind them the messages this client has
//! not delivered.
//!
//! | Input | What the window does |
//! |---|---|
//! | A new message (an event) | Appended, when the window reaches the newest message. One that grew too large loses its oldest rows and remembers that there are older ones |
//! | The newest page (the chat opens, a reconnect) | Joined to what is there when the two overlap; otherwise the gap is too large and the page replaces the window. Rows the page should hold and does not are gone: they were deleted meanwhile |
//! | A page of older messages | Prepended. A window that grew too large loses its newest rows and remembers that there are newer ones: it no longer follows the chat |
//! | A page of newer messages | Appended; the window follows the chat again once a page reaches its end |
//! | A page around a message | Replaces the window |

use std::collections::BTreeSet;
use std::sync::Arc;

use super::{ChatMessage, Delivery, MessageKey};
use crate::state::{Row, Table};

/// The rows of a window that changed.
pub(crate) type Rows = Vec<Row<MessageKey, ChatMessage>>;

/// Where a page lies.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Page {
    /// The newest messages of the channel.
    Newest,
    /// The messages before this id.
    Older(u64),
    /// The messages after this id.
    Newer(u64),
    /// The messages around one message.
    Around,
}

/// What merging a page did besides changing rows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Merged {
    /// The page did not reach back to what the window held: the window was
    /// dropped and the page took its place.
    pub replaced: bool,
    /// Messages of the page that lie outside what was asked for.
    pub misplaced: usize,
}

/// A bounded run of a channel's messages. See the module documentation.
#[derive(Clone, Debug)]
pub(crate) struct Window {
    rows: Table<MessageKey, ChatMessage>,
    /// How many of the rows are the server's.
    server_rows: usize,
    /// How many rows of the server the window holds at most.
    limit: usize,
    /// A page was merged: what the window says about older messages comes
    /// from the server, not from the events that happened to arrive.
    seeded: bool,
    /// The channel has messages before the first row.
    pub has_older: bool,
    /// The channel has messages after the last row of the server: the
    /// window does not follow the chat.
    pub has_newer: bool,
}

impl Window {
    /// An empty window of at most `limit` messages of the server.
    pub(crate) fn new(limit: usize) -> Self {
        Self {
            rows: Table::default(),
            server_rows: 0,
            limit: limit.max(1),
            seeded: false,
            has_older: false,
            has_newer: false,
        }
    }

    /// The rows, to publish.
    pub(crate) const fn rows(&self) -> &Table<MessageKey, ChatMessage> {
        &self.rows
    }

    /// How many messages of the server the window holds.
    pub(crate) const fn server_len(&self) -> usize {
        self.server_rows
    }

    /// The message of the server with this id.
    pub(crate) fn get(&self, id: u64) -> Option<&Arc<ChatMessage>> {
        self.rows.get(MessageKey::of_id(id)?)
    }

    /// A row by its key.
    pub(crate) fn row(&self, key: MessageKey) -> Option<&Arc<ChatMessage>> {
        self.rows.get(key)
    }

    fn server_keys(&self) -> impl DoubleEndedIterator<Item = MessageKey> + '_ {
        self.rows.ids_in(MessageKey::FIRST..MessageKey::FIRST_LOCAL)
    }

    /// The keys of the messages that were not delivered, oldest first.
    #[cfg(test)]
    pub(crate) fn local_keys(&self) -> Vec<MessageKey> {
        self.rows.ids_in(MessageKey::FIRST_LOCAL..).collect()
    }

    /// The id of the newest message of the server.
    pub(crate) fn newest(&self) -> Option<u64> {
        self.server_keys()
            .next_back()
            .and_then(MessageKey::server_id)
    }

    /// The id of the oldest message.
    pub(crate) fn oldest(&self) -> Option<u64> {
        self.server_keys().next().and_then(MessageKey::server_id)
    }

    /// Puts a row in place. Returns whether the window changed.
    fn put(&mut self, message: ChatMessage, out: &mut Rows) -> bool {
        let key = message.key;
        let new = !self.rows.contains(key);
        // The table's own bound is far above a window's.
        let Ok(Some(row)) = self.rows.upsert(key, message) else {
            return false;
        };
        if new && !key.is_local() {
            self.server_rows += 1;
        }
        out.push(Row::Upserted(key, row));
        true
    }

    /// Removes a row. Returns whether there was one.
    pub(crate) fn remove(&mut self, key: MessageKey, out: &mut Rows) -> bool {
        if !self.rows.remove(key) {
            return false;
        }
        if !key.is_local() {
            self.server_rows -= 1;
        }
        out.push(Row::Removed(key));
        true
    }

    /// Drops the oldest rows of a window that is too large.
    fn trim_oldest(&mut self, out: &mut Rows) {
        while self.server_rows > self.limit {
            let Some(oldest) = self.server_keys().next() else {
                break;
            };
            self.remove(oldest, out);
            self.has_older = true;
        }
    }

    /// Drops the newest rows of a window that is too large.
    fn trim_newest(&mut self, out: &mut Rows) {
        while self.server_rows > self.limit {
            let Some(newest) = self.server_keys().next_back() else {
                break;
            };
            self.remove(newest, out);
            self.has_newer = true;
        }
    }

    /// A message was posted, or one the window may hold changed as a
    /// whole. Returns whether the window took it: it does not when it no
    /// longer follows the chat, or when the message is older than
    /// everything it holds while older messages exist.
    pub(crate) fn insert_live(&mut self, message: ChatMessage, out: &mut Rows) -> bool {
        let Some(id) = message.key.server_id() else {
            return false;
        };
        if self.rows.contains(message.key) {
            self.put(message, out);
            return true;
        }
        let behind = self.oldest().is_some_and(|oldest| id < oldest)
            && (self.has_older || self.server_rows >= self.limit);
        let ahead = self.newest().is_none_or(|newest| id > newest);
        if behind || (self.has_newer && ahead) {
            return false;
        }
        self.put(message, out);
        self.trim_oldest(out);
        true
    }

    /// Merges a page of history. The page is in any order; of two messages
    /// with one id the later stays.
    pub(crate) fn merge(
        &mut self,
        page: Page,
        messages: Vec<ChatMessage>,
        reached_start: bool,
        reached_end: bool,
        out: &mut Rows,
    ) -> Merged {
        let mut merged = Merged::default();
        match page {
            Page::Newest => {
                let held: BTreeSet<MessageKey> = messages.iter().map(|row| row.key).collect();
                let first = held.first().copied();
                let overlaps = match (first, self.server_keys().next_back()) {
                    // Nothing to join, or nothing to join it to.
                    (_, None) => true,
                    (None, Some(_)) => false,
                    (Some(first), Some(newest)) => first <= newest || reached_start,
                };
                // What the page should hold and does not is gone. A page
                // that does not reach back to the window leaves a gap
                // nobody can see the size of: the window goes.
                let stale: Vec<MessageKey> = self
                    .server_keys()
                    .filter(|key| {
                        let covered = reached_start || first.is_some_and(|first| *key >= first);
                        !held.contains(key) && (!overlaps || covered)
                    })
                    .collect();
                merged.replaced = !overlaps;
                for key in stale {
                    self.remove(key, out);
                }
                for message in messages {
                    self.put(message, out);
                }
                // What a page that joined says about older messages is
                // about its own first row, which may lie inside the window.
                if reached_start || !overlaps || !self.seeded {
                    self.has_older = !reached_start;
                }
                self.has_newer = false;
                self.trim_oldest(out);
            }
            Page::Older(before) => {
                let wanted = messages.len();
                let mut taken = 0;
                for message in messages {
                    if message.key.server_id().is_some_and(|id| id < before) {
                        self.put(message, out);
                        taken += 1;
                    }
                }
                merged.misplaced = wanted - taken;
                // A page without a message has nothing before it either,
                // whatever it says: asking again would not end.
                self.has_older = !reached_start && taken > 0;
                self.trim_newest(out);
            }
            Page::Newer(after) => {
                let wanted = messages.len();
                let mut taken = 0;
                for message in messages {
                    if message.key.server_id().is_some_and(|id| id > after) {
                        self.put(message, out);
                        taken += 1;
                    }
                }
                merged.misplaced = wanted - taken;
                self.has_newer = !reached_end && taken > 0;
                self.trim_oldest(out);
            }
            Page::Around => {
                let held: BTreeSet<MessageKey> = messages.iter().map(|row| row.key).collect();
                let stale: Vec<MessageKey> = self
                    .server_keys()
                    .filter(|key| !held.contains(key))
                    .collect();
                merged.replaced = !stale.is_empty();
                for key in stale {
                    self.remove(key, out);
                }
                for message in messages {
                    self.put(message, out);
                }
                self.has_older = !reached_start;
                self.has_newer = !reached_end;
                self.trim_oldest(out);
            }
        }
        self.seeded = true;
        merged
    }

    /// Changes a message of the server in place. `change` says whether it
    /// changed anything. Returns whether the window holds the message.
    pub(crate) fn update(
        &mut self,
        id: u64,
        change: impl FnOnce(&mut ChatMessage) -> bool,
        out: &mut Rows,
    ) -> bool {
        let Some(row) = self.get(id) else {
            return false;
        };
        let mut message = ChatMessage::clone(row);
        if change(&mut message) {
            self.put(message, out);
        }
        true
    }

    /// Adds a message that is on its way to the server.
    pub(crate) fn push_local(&mut self, message: ChatMessage, out: &mut Rows) {
        debug_assert!(message.key.is_local());
        self.put(message, out);
    }

    /// Changes whether a message of this client is on its way or failed.
    /// Returns whether there is such a row.
    pub(crate) fn set_delivery(
        &mut self,
        key: MessageKey,
        delivery: Delivery,
        out: &mut Rows,
    ) -> bool {
        let Some(row) = self.rows.get(key).filter(|_| key.is_local()) else {
            return false;
        };
        let mut message = ChatMessage::clone(row);
        message.delivery = delivery;
        self.put(message, out);
        true
    }

    /// The server took a message of this client: its row goes, and the
    /// message of the server takes its place, unless the window does not
    /// follow the chat.
    pub(crate) fn resolve(&mut self, local: MessageKey, message: ChatMessage, out: &mut Rows) {
        self.remove(local, out);
        self.insert_live(message, out);
    }
}

#[cfg(test)]
mod tests {
    use parties_proto::v2;

    use super::*;

    fn message(id: u64, text: &str) -> ChatMessage {
        ChatMessage {
            key: MessageKey::of_id(id).unwrap(),
            channel_id: 51,
            author_id: 8,
            sent_at_ms: 0,
            text: text.to_owned(),
            reply_to: None,
            attachments: Vec::new(),
            reactions: Vec::new(),
            mentions: v2::Mentions::default(),
            mentions_me: false,
            edited_at_ms: 0,
            pinned: false,
            system: None,
            delivery: Delivery::Sent,
        }
    }

    fn unsent(n: u64, text: &str) -> ChatMessage {
        ChatMessage {
            key: MessageKey::local(n),
            author_id: 7,
            delivery: Delivery::Sending,
            ..message(1, text)
        }
    }

    fn run(ids: impl IntoIterator<Item = u64>) -> Vec<ChatMessage> {
        ids.into_iter().map(|id| message(id, "m")).collect()
    }

    fn ids(window: &Window) -> Vec<u64> {
        window.rows().ids().map(MessageKey::get).collect()
    }

    #[test]
    fn new_messages_are_appended_in_order() {
        let mut window = Window::new(10);
        let mut out = Rows::new();
        assert!(window.insert_live(message(20, "b"), &mut out));
        assert!(window.insert_live(message(10, "a"), &mut out));
        assert!(window.insert_live(message(30, "c"), &mut out));
        assert_eq!(ids(&window), [10, 20, 30]);
        assert_eq!(out.len(), 3);
        assert_eq!((window.oldest(), window.newest()), (Some(10), Some(30)));

        // The same message again changes nothing.
        out.clear();
        assert!(window.insert_live(message(30, "c"), &mut out));
        assert!(out.is_empty());
        // The same id with other content replaces the row.
        assert!(window.insert_live(message(30, "edited"), &mut out));
        assert_eq!(out.len(), 1);
        assert_eq!(window.server_len(), 3);
    }

    #[test]
    fn a_window_that_grows_too_large_drops_its_oldest_rows() {
        let mut window = Window::new(3);
        let mut out = Rows::new();
        for id in 1..=5 {
            window.insert_live(message(id, "m"), &mut out);
        }
        assert_eq!(ids(&window), [3, 4, 5]);
        assert!(window.has_older);
        assert!(!window.has_newer);
        assert!(out.contains(&Row::Removed(MessageKey::of_id(1).unwrap())));
        // A message older than the window is not part of it.
        assert!(!window.insert_live(message(2, "late"), &mut out));
        assert_eq!(ids(&window), [3, 4, 5]);
    }

    #[test]
    fn the_pending_row_is_replaced_by_the_servers_message() {
        let mut window = Window::new(10);
        let mut out = Rows::new();
        window.insert_live(message(10, "a"), &mut out);
        let local = MessageKey::local(1);
        window.push_local(unsent(1, "mine"), &mut out);
        assert_eq!(window.local_keys(), [local]);
        assert_eq!(window.server_len(), 1);

        // The response first: the row of the server takes the place.
        out.clear();
        window.resolve(local, message(11, "mine"), &mut out);
        assert_eq!(ids(&window), [10, 11]);
        assert_eq!(
            out.first(),
            Some(&Row::Removed(local)),
            "the pending row goes first"
        );
        // The event after it changes nothing.
        out.clear();
        window.insert_live(message(11, "mine"), &mut out);
        assert!(out.is_empty());

        // The event first: the row is there when the response comes.
        let second = MessageKey::local(2);
        window.push_local(unsent(2, "again"), &mut out);
        window.insert_live(message(12, "again"), &mut out);
        out.clear();
        window.resolve(second, message(12, "again"), &mut out);
        assert_eq!(out, [Row::Removed(second)]);
        assert_eq!(ids(&window), [10, 11, 12]);
    }

    #[test]
    fn a_failed_message_keeps_its_row() {
        let mut window = Window::new(10);
        let mut out = Rows::new();
        let local = MessageKey::local(1);
        window.push_local(unsent(1, "mine"), &mut out);
        let failed = Delivery::Failed(crate::ChatError::TooManyMentions);
        assert!(window.set_delivery(local, failed.clone(), &mut out));
        assert_eq!(window.row(local).unwrap().delivery, failed);
        assert!(!window.set_delivery(MessageKey::local(9), Delivery::Sending, &mut out));
        // A message of the server has no delivery to change.
        window.insert_live(message(5, "a"), &mut out);
        assert!(!window.set_delivery(MessageKey::of_id(5).unwrap(), Delivery::Sending, &mut out));
        assert!(window.remove(local, &mut out));
        assert!(window.local_keys().is_empty());
    }

    #[test]
    fn the_first_page_fills_an_empty_window() {
        let mut window = Window::new(10);
        let mut out = Rows::new();
        let merged = window.merge(Page::Newest, run(5..=9), false, true, &mut out);
        assert_eq!(merged, Merged::default());
        assert_eq!(ids(&window), [5, 6, 7, 8, 9]);
        assert!(window.has_older);

        // A channel without messages.
        let mut empty = Window::new(10);
        empty.merge(Page::Newest, Vec::new(), true, true, &mut out);
        assert!(!empty.has_older && empty.oldest().is_none());
    }

    #[test]
    fn a_small_gap_is_closed_and_deletions_are_seen() {
        let mut window = Window::new(20);
        let mut out = Rows::new();
        window.merge(Page::Newest, run(1..=6), false, true, &mut out);
        // While the session was away 7 and 8 were posted and 5 was
        // deleted. The newest page reaches back into the window.
        out.clear();
        let merged = window.merge(Page::Newest, run([4, 6, 7, 8]), false, true, &mut out);
        assert!(!merged.replaced);
        assert_eq!(ids(&window), [1, 2, 3, 4, 6, 7, 8]);
        assert!(out.contains(&Row::Removed(MessageKey::of_id(5).unwrap())));
        // What the page does not cover stays, and so does what is known
        // about older messages.
        assert!(window.has_older);
    }

    #[test]
    fn a_gap_that_is_too_large_drops_the_window() {
        let mut window = Window::new(20);
        let mut out = Rows::new();
        window.merge(Page::Newest, run(1..=6), true, true, &mut out);
        assert!(!window.has_older);
        // The newest page starts behind everything the window held.
        out.clear();
        let merged = window.merge(Page::Newest, run(40..=44), false, true, &mut out);
        assert!(merged.replaced);
        assert_eq!(ids(&window), [40, 41, 42, 43, 44]);
        assert!(window.has_older);
        // Every old row was reported as removed.
        let removed = out
            .iter()
            .filter(|row| matches!(row, Row::Removed(_)))
            .count();
        assert_eq!(removed, 6);
    }

    #[test]
    fn a_page_that_holds_the_whole_channel_replaces_what_differs() {
        let mut window = Window::new(20);
        let mut out = Rows::new();
        window.merge(Page::Newest, run(1..=4), true, true, &mut out);
        // Everything was deleted but one message, and one is new.
        let merged = window.merge(Page::Newest, run([3, 9]), true, true, &mut out);
        assert!(!merged.replaced);
        assert_eq!(ids(&window), [3, 9]);
        // Now the channel is empty.
        window.merge(Page::Newest, Vec::new(), true, true, &mut out);
        assert!(ids(&window).is_empty());
    }

    #[test]
    fn older_pages_are_prepended_and_the_far_end_is_dropped() {
        let mut window = Window::new(6);
        let mut out = Rows::new();
        window.merge(Page::Newest, run(10..=13), false, true, &mut out);
        // A page of older messages, with one that is not older.
        let merged = window.merge(Page::Older(10), run([7, 8, 9, 12]), false, false, &mut out);
        assert_eq!(merged.misplaced, 1);
        // Seven rows are one too many: the newest goes, and the window
        // no longer follows the chat.
        assert_eq!(ids(&window), [7, 8, 9, 10, 11, 12]);
        assert!(window.has_newer && window.has_older);
        // New messages are not part of it now.
        assert!(!window.insert_live(message(14, "new"), &mut out));
        // An edit of a row it holds is.
        assert!(window.update(
            9,
            |row| {
                row.pinned = true;
                true
            },
            &mut out
        ));
        assert!(window.get(9).unwrap().pinned);

        // The start of the channel.
        window.merge(Page::Older(7), run(5..=6), true, false, &mut out);
        assert!(!window.has_older);
        assert_eq!(ids(&window), [5, 6, 7, 8, 9, 10]);
    }

    #[test]
    fn newer_pages_bring_the_window_back_to_the_chat() {
        let mut window = Window::new(4);
        let mut out = Rows::new();
        window.merge(Page::Around, run(10..=13), false, false, &mut out);
        assert!(window.has_newer && window.has_older);
        window.merge(Page::Newer(13), run(14..=15), false, false, &mut out);
        assert_eq!(ids(&window), [12, 13, 14, 15]);
        assert!(window.has_newer);
        window.merge(Page::Newer(15), run(16..=16), false, true, &mut out);
        assert!(!window.has_newer);
        assert!(window.insert_live(message(17, "new"), &mut out));
        assert_eq!(window.newest(), Some(17));
    }

    #[test]
    fn an_empty_page_ends_the_paging_whatever_it_claims() {
        let mut window = Window::new(4);
        let mut out = Rows::new();
        window.merge(Page::Around, run(10..=12), false, false, &mut out);
        window.merge(Page::Older(10), Vec::new(), false, false, &mut out);
        assert!(!window.has_older);
        window.merge(Page::Newer(12), Vec::new(), false, false, &mut out);
        assert!(!window.has_newer);
    }

    #[test]
    fn a_page_around_a_message_replaces_the_window_and_keeps_unsent_rows() {
        let mut window = Window::new(10);
        let mut out = Rows::new();
        window.merge(Page::Newest, run(50..=55), false, true, &mut out);
        window.push_local(unsent(1, "mine"), &mut out);
        let merged = window.merge(Page::Around, run(20..=24), true, false, &mut out);
        assert!(merged.replaced);
        assert_eq!(window.server_len(), 5);
        assert_eq!((window.oldest(), window.newest()), (Some(20), Some(24)));
        assert_eq!(window.local_keys(), [MessageKey::local(1)]);
        // The unsent row sorts behind every message of the server.
        assert_eq!(window.rows().ids().last(), Some(MessageKey::local(1)));
        // When the server takes it, it is not part of a window that is
        // elsewhere.
        window.resolve(MessageKey::local(1), message(60, "mine"), &mut out);
        assert_eq!(window.newest(), Some(24));
        assert!(window.local_keys().is_empty());
    }

    #[test]
    fn an_update_of_a_message_that_is_not_held_changes_nothing() {
        let mut window = Window::new(10);
        let mut out = Rows::new();
        assert!(!window.update(5, |_| true, &mut out));
        assert!(out.is_empty());
        assert!(!window.remove(MessageKey::of_id(5).unwrap(), &mut out));
    }
}
