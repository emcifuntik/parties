//! The answer to a send, and the messages that wait for the budget.
//!
//! The server takes five requests of the chat in five seconds
//! (`docs/architecture/03-protocol-v2.md`, "Rate classes"), and messages
//! share them with the announcements of uploads: the ten files of a message
//! leave nothing for the message itself. A message that is refused for that
//! stays on its way and is sent again when the time the server named has
//! passed.
//!
//! While messages wait for the budget, the oldest of them is sent alone,
//! and what was written after it waits behind it: none overtakes another,
//! and a wait costs one refusal. Uploads are announced again after them.
//!
//! The slow mode of a channel is refused with the same status, and nothing
//! in the answer names it. It is told by its time: a message waits no
//! longer than an empty budget asks for, and fails beyond that. What waits
//! behind it in its channel fails with it, or each would wait as long
//! again.

use core::time::Duration;

use parties_proto::v2::{self, Response, response::Payload};
use tokio::time::Instant;

use super::{ChatHub, OpenChat, Sending, Unsent};
use crate::chat::validate::{self, Reader};
use crate::chat::window::Rows;
use crate::chat::{ChatError, MessageKey};
use crate::error::RequestError;
use crate::limits::{CHAT_BUDGET_RETRY_MIN, MAX_MESSAGE_REFUSALS, MESSAGE_BUDGET_WAIT_MAX};
use crate::session::task::SessionTask;
use crate::transfer::{TransferId, TransferStatus};

/// Until when the server takes no request of the chat.
#[derive(Debug, Default)]
pub(in crate::session) struct ChatBudget {
    empty_until: Option<Instant>,
}

impl ChatBudget {
    /// The server refused a request at `now` and named the time after which
    /// to try again. It is taken within [`CHAT_BUDGET_RETRY_MIN`] and
    /// `longest`; of two refusals the later time holds.
    pub(in crate::session) fn refused(
        &mut self,
        now: Instant,
        retry_after: Duration,
        longest: Duration,
    ) {
        let due = now + retry_after.clamp(CHAT_BUDGET_RETRY_MIN, longest);
        self.empty_until = self.empty_until.max(Some(due));
    }

    /// When the session has to look at the budget again.
    pub(super) fn due(&self) -> Option<Instant> {
        self.empty_until
    }

    /// Whether there may be a place in the budget at `now`.
    fn has_place(&self, now: Instant) -> bool {
        self.empty_until.is_none_or(|until| until <= now)
    }

    /// Forgets a wait that is over at `now`.
    pub(super) fn passed(&mut self, now: Instant) {
        if self.has_place(now) {
            self.empty_until = None;
        }
    }
}

impl Unsent {
    /// The server refused the message for its rate. Returns whether it is
    /// sent again after `retry_after`.
    fn waits_out(&mut self, retry_after: Duration) -> bool {
        self.refusals = self.refusals.saturating_add(1);
        let waits = retry_after <= MESSAGE_BUDGET_WAIT_MAX && self.refusals < MAX_MESSAGE_REFUSALS;
        if waits {
            self.state = Sending::Waiting;
        }
        waits
    }
}

impl OpenChat {
    /// Puts the row of a message back that is not at the server after all:
    /// an event that was taken for the message was another one.
    pub(super) fn restore(&mut self, key: MessageKey, rows: &mut Rows) {
        if let Some(unsent) = self.unsent.get_mut(&key)
            && unsent.announced.take().is_some()
        {
            self.window.push_local(unsent.row.clone(), rows);
        }
    }
}

impl ChatHub {
    /// A message of the user that the server has not confirmed.
    pub(super) fn unsent(&mut self, channel_id: u64, key: MessageKey) -> Option<&mut Unsent> {
        self.chats.get_mut(&channel_id)?.unsent.get_mut(&key)
    }

    /// The messages that wait for the budget, or are under way after they
    /// did, of every chat.
    fn refused(&self) -> impl Iterator<Item = (MessageKey, &Unsent)> {
        self.chats
            .values()
            .flat_map(|open| &open.unsent)
            .filter(|(_, unsent)| unsent.refusals > 0)
            .map(|(key, unsent)| (*key, unsent))
    }

    /// Whether uploads may be announced: the budget may have a place, and
    /// no message waits for it.
    pub(in crate::session) fn takes_announcements(&self, now: Instant) -> bool {
        self.budget.has_place(now) && self.refused().next().is_none()
    }

    /// Whether a message that is ready to be sent goes now: when others
    /// wait for the budget, only the oldest does.
    pub(super) fn takes_message(&self, key: MessageKey, now: Instant) -> bool {
        let mut waiting = self.refused().peekable();
        waiting.peek().is_none()
            || self.budget.has_place(now)
                && waiting.all(|(other, unsent)| other >= key && unsent.state != Sending::InFlight)
    }
}

impl SessionTask {
    /// Fails the messages of a channel that waited behind one that failed
    /// for the budget. One whose uploads are not complete is not among them.
    fn chat_fail_behind(&mut self, channel_id: u64, error: &ChatError) {
        let Some(open) = self.chat.chats.get(&channel_id) else {
            return;
        };
        let uploaded = |id: &TransferId| {
            let row = self.state.transfers.get(*id);
            row.is_some_and(|row| row.status == TransferStatus::Done)
        };
        let behind: Vec<MessageKey> = open
            .unsent
            .iter()
            .filter(|(_, unsent)| unsent.state == Sending::Waiting)
            .filter(|(_, unsent)| unsent.uploads.iter().all(uploaded))
            .map(|(key, _)| *key)
            .collect();
        for key in behind {
            self.chat_fail(channel_id, key, error.clone());
        }
    }

    /// The server answered a send, or the request failed.
    pub(in crate::session) fn chat_sent(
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
        let Some(unsent) = open.unsent.get_mut(&key) else {
            return;
        };
        if let Err(RequestError::RateLimited { retry_after, .. }) = &message
            && unsent.waits_out(*retry_after)
        {
            self.chat
                .budget
                .refused(now, *retry_after, MESSAGE_BUDGET_WAIT_MAX);
            let mut rows = Rows::new();
            open.restore(key, &mut rows);
            self.chat_flush(channel_id, rows);
            return;
        }
        let message = match message {
            Ok(message) => message,
            Err(error) => {
                match error {
                    // Slow mode, or a budget that stays empty: the channel
                    // takes no new message until the wait is over.
                    RequestError::RateLimited { retry_after, .. } => {
                        open.blocked_until = Some(now + retry_after);
                        let error = ChatError::SlowMode { retry_after };
                        self.chat_fail(channel_id, key, error.clone());
                        self.chat_fail_behind(channel_id, &error);
                    }
                    error => self.chat_fail(channel_id, key, ChatError::Request(error)),
                }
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
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::limits::UPLOAD_ANNOUNCE_RETRY_MAX;

    fn wait(retry_after: Duration, longest: Duration) -> Duration {
        let now = Instant::now();
        let mut budget = ChatBudget::default();
        budget.refused(now, retry_after, longest);
        budget.due().expect("a wait") - now
    }

    #[test]
    fn the_wait_is_the_time_the_server_named_within_the_bounds() {
        let named = Duration::from_millis(900);
        assert_eq!(wait(named, MESSAGE_BUDGET_WAIT_MAX), named);
        assert_eq!(wait(named, UPLOAD_ANNOUNCE_RETRY_MAX), named);
        assert_eq!(
            wait(Duration::ZERO, UPLOAD_ANNOUNCE_RETRY_MAX),
            CHAT_BUDGET_RETRY_MIN
        );
        let forever = Duration::from_millis(u64::from(u32::MAX));
        assert_eq!(
            wait(forever, UPLOAD_ANNOUNCE_RETRY_MAX),
            UPLOAD_ANNOUNCE_RETRY_MAX
        );
    }

    #[test]
    fn a_wait_lasts_until_the_latest_time_named() {
        let now = Instant::now();
        let early = now + Duration::from_secs(1);
        let late = now + Duration::from_secs(4);
        let mut budget = ChatBudget::default();
        assert!(budget.has_place(now));

        budget.refused(now, late - now, UPLOAD_ANNOUNCE_RETRY_MAX);
        budget.refused(now, early - now, UPLOAD_ANNOUNCE_RETRY_MAX);
        budget.passed(early);
        assert!(!budget.has_place(early));
        assert_eq!(budget.due(), Some(late));

        // Over: the timer of the session is not set again.
        budget.passed(late);
        assert!(budget.has_place(late));
        assert_eq!(budget.due(), None);
    }
}
