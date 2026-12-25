//! What becomes of a message that was given to be sent.
//!
//! Its request waits in the lane of the chat like every other
//! ([`crate::session::requests`]): refused for the rate, it goes back to
//! its place and is sent again, before what was asked for after it, and
//! nobody hears of it. Two things end the wait, and the message fails: the
//! slow mode of the channel, and a server that refuses the same message
//! [`MAX_MESSAGE_REFUSALS`] times. What waits behind it in its channel
//! fails with it, or each would wait as long again.

use parties_proto::v2::{self, Response, response::Payload};
use tokio::time::Instant;

use super::{ChatHub, OpenChat, Sending, Unsent};
use crate::chat::validate::{self, Reader};
use crate::chat::window::Rows;
use crate::chat::{ChatError, MessageKey};
use crate::error::RequestError;
use crate::limits::MAX_MESSAGE_REFUSALS;
use crate::session::task::SessionTask;
use crate::session::wire::{Answer, Wire};

impl Wire {
    /// Takes the request of a message back that waits in its lane. Returns
    /// whether it did: one the server was sent cannot be taken back.
    pub(super) fn withdraw_message(&mut self, message: MessageKey) -> bool {
        let of_it =
            |answer: &Answer| matches!(answer, Answer::ChatSend { key, .. } if *key == message);
        self.lanes.take(|entry| of_it(&entry.job.answer)).is_some()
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

    /// Whether a message still waits for the answer to its request.
    pub(in crate::session) fn awaits(&self, channel_id: u64, key: MessageKey) -> bool {
        let open = self.chats.get(&channel_id);
        let unsent = open.and_then(|open| open.unsent.get(&key));
        unsent.is_some_and(|unsent| unsent.state == Sending::InFlight)
    }
}

impl SessionTask {
    /// The server refused a message for its rate. Returns whether it is
    /// sent again.
    pub(in crate::session) fn chat_put_off(&mut self, channel_id: u64, key: MessageKey) -> bool {
        let Some(open) = self.chat.chats.get_mut(&channel_id) else {
            return false;
        };
        let mut rows = Rows::new();
        open.restore(key, &mut rows);
        let refusals = open.unsent.get_mut(&key).map(|unsent| {
            unsent.refusals = unsent.refusals.saturating_add(1);
            unsent.refusals
        });
        self.chat_flush(channel_id, rows);
        refusals.is_some_and(|refusals| refusals < MAX_MESSAGE_REFUSALS)
    }

    /// Fails the messages of a channel that waited in the lane behind one
    /// that failed for its rate. One whose uploads are not complete is not
    /// there yet, and not among them.
    fn chat_fail_behind(&mut self, channel_id: u64, error: &ChatError) {
        let Some(open) = self.chat.chats.get(&channel_id) else {
            return;
        };
        let behind: Vec<MessageKey> = open
            .unsent
            .iter()
            .filter(|(_, unsent)| unsent.state == Sending::InFlight)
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
                        ..
                    })),
                ..
            }) => Ok(message),
            Ok(_) => Err(RequestError::MalformedResponse),
            Err(error) => Err(error),
        };
        // It was given up meanwhile.
        if !self.chat.awaits(channel_id, key) {
            return;
        }
        let Some(open) = self.chat.chats.get_mut(&channel_id) else {
            return;
        };
        let message = match message {
            Ok(message) => message,
            Err(error) => {
                match error {
                    // Slow mode, or a server that goes on refusing: the
                    // channel takes no new message until the wait is over.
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
