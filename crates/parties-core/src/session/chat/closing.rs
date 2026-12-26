//! How a chat ends.
//!
//! A caller closes the chat it no longer shows, often in the second in
//! which the user sent a message there. What was accepted is not dropped
//! with it: the chat stays until each of its messages is delivered, and one
//! that failed keeps it, so that the text and the files are there when the
//! user opens the chat again. The bound is the one of all open chats: when
//! one more is opened, the chats without such messages go first.

use super::{ChatHub, OpenChat, Sending};
use crate::chat::ChatError;
use crate::chat::window::Rows;
use crate::limits::MAX_OPEN_CHATS;
use crate::session::task::SessionTask;
use crate::state::{Change, Row};

/// What would be lost with a chat, the least first.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Owed {
    /// Every message of the user is delivered.
    Nothing,
    /// Messages that failed, of which the user was told.
    Failed,
    /// Messages on their way.
    UnderWay,
}

impl OpenChat {
    fn owed(&self) -> Owed {
        let messages = self.unsent.values().map(|unsent| match unsent.state {
            Sending::Failed => Owed::Failed,
            Sending::Waiting | Sending::InFlight => Owed::UnderWay,
        });
        messages.max().unwrap_or(Owed::Nothing)
    }
}

impl ChatHub {
    /// How many uploads the draft of a chat has; `None` when the chat is
    /// not open. One that closes takes no upload: it would be cancelled
    /// with the chat in the moment the last message is delivered.
    pub(in crate::session) fn draft_len(&self, channel_id: u64) -> Option<usize> {
        let open = self.chats.get(&channel_id).filter(|open| !open.closing)?;
        Some(open.uploads.len())
    }
}

impl SessionTask {
    /// A caller closes a chat. The uploads of its draft are cancelled; the
    /// chat goes once no undelivered message is left in it.
    pub(super) fn chat_leave(&mut self, channel_id: u64) {
        let Some(open) = self.chat.chats.get_mut(&channel_id) else {
            return;
        };
        open.closing = true;
        for upload in core::mem::take(&mut open.uploads) {
            self.transfer_remove(upload);
        }
        self.chat_flush(channel_id, Rows::new());
        self.chats_closed();
    }

    /// Closes the chats their callers closed and that owe nothing any more.
    pub(super) fn chats_closed(&mut self) {
        let done: Vec<u64> = self
            .chat
            .chats
            .iter()
            .filter(|(_, open)| open.closing && open.unsent.is_empty())
            .map(|(channel_id, _)| *channel_id)
            .collect();
        for channel_id in done {
            self.chat_close(channel_id);
        }
    }

    /// Makes room for one more chat: of those that owe the least, the one
    /// used longest ago closes.
    pub(super) fn chat_make_room(&mut self) {
        while self.chat.chats.len() >= MAX_OPEN_CHATS {
            let least = self
                .chat
                .chats
                .iter()
                .min_by_key(|(_, open)| (open.owed(), open.used))
                .map(|(channel_id, _)| *channel_id);
            match least {
                Some(least) => self.chat_close(least),
                None => break,
            }
        }
    }

    /// Closes a chat now: its window goes, the uploads of its draft and of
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
}
