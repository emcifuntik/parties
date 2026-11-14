//! What the world hands back to the network part.
//!
//! Every call that can change the world returns an [`Outcome`]: the events
//! the change caused, each with the sessions that may see it, and whatever
//! else the network part has to act on. The world never addresses a
//! connection itself; it only says what goes where.

use std::sync::Arc;

use parties_perm::UserId;
use parties_proto::codes::CloseCode;
use parties_proto::ids::{AttachmentId, SessionId};
use parties_proto::snapshot::ReadyFrames;
use parties_proto::v2;
use parties_transport::Refusal;

use crate::routing::{AddressBans, RoutingTable};
use crate::storage::StorageError;

/// One event and the sessions that receive it.
///
/// The recipients are exactly the sessions that may see the event: the
/// world has already applied visibility. The network part writes the event
/// to each recipient's outbox and decides nothing.
#[derive(Clone, Debug, PartialEq)]
pub struct Delivery {
    /// The event, with its sequence number.
    pub event: v2::Event,
    /// The sessions to send it to, in ascending order, without duplicates.
    pub recipients: Vec<SessionId>,
}

/// A session the server has to close.
///
/// The world has already forgotten the session: it gets no further event,
/// and telling the world that it ended is not needed (and harmless).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SessionClose {
    /// The session to close.
    pub session: SessionId,
    /// The close code to close its connection with.
    pub code: CloseCode,
}

/// What `HelloAck` says about the server: both values are runtime settings.
#[derive(Clone, Debug, PartialEq)]
pub struct HelloInfo {
    /// The display name of the server; empty when the server query is
    /// switched off, which is how an operator says that strangers learn
    /// nothing.
    pub server_name: String,
    /// What a new identity needs in order to become a member.
    pub join: v2::JoinRequirements,
}

/// What one call changed, for the network part to carry out.
#[derive(Debug, Default)]
pub struct Outcome {
    /// The events, in the order they happened. Their sequence numbers
    /// increase. Each recipient gets its events in this order, and before
    /// the response to the request that caused them.
    pub events: Vec<Delivery>,
    /// The sessions to close, after their events have been written.
    pub closes: Vec<SessionClose>,
    /// The new routing table, when the call changed how media is routed.
    pub routing: Option<Arc<RoutingTable>>,
    /// The new address bans, when the call changed them.
    pub address_bans: Option<Arc<AddressBans>>,
    /// What `HelloAck` announces from now on, when the call changed it.
    pub hello: Option<HelloInfo>,
    /// Attachments and uploads whose records the world has dropped: a
    /// message or a channel was deleted, an upload was cancelled or ran out
    /// of time, a retention setting was carried out. The network part
    /// removes the files, and stops an upload stream that still carries one
    /// of them.
    pub removed_attachments: Vec<AttachmentId>,
    /// The database failed during the call. The request that hit it was
    /// answered with `INTERNAL` and changed nothing; this is the error for
    /// the log.
    pub storage_error: Option<StorageError>,
}

impl Outcome {
    /// Whether the call left nothing to do.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.events.is_empty()
            && self.closes.is_empty()
            && self.routing.is_none()
            && self.address_bans.is_none()
            && self.hello.is_none()
            && self.removed_attachments.is_empty()
            && self.storage_error.is_none()
    }
}

/// The answer to one request: its response, and what it changed.
#[derive(Debug)]
pub struct Handled {
    /// The response for the session that made the request. It is written
    /// to that session's outbox after the events of [`Handled::outcome`].
    pub response: v2::Response,
    /// The events the request caused and everything else to carry out.
    pub outcome: Outcome,
}

/// The answer to one bulk request: the frames of its stream, and what the
/// request changed (reading changes nothing; what became due while the
/// world looked may have).
#[derive(Debug)]
pub struct BulkHandled {
    /// The `Response` frames to write to the bulk stream, in order, before
    /// the stream is finished: the parts of the page, or the one frame that
    /// refuses the request. There is always at least one.
    pub frames: Vec<v2::Response>,
    /// What became due while the world looked at the request.
    pub outcome: Outcome,
}

/// A login the world admitted.
#[derive(Debug)]
pub struct Admitted {
    /// The `AuthResult` for the client.
    pub ok: v2::AuthOk,
    /// The state snapshot of the new session, split into frames. It is
    /// within the limits a client enforces.
    pub ready: ReadyFrames,
    /// The new session. It exists in the world from now on: when the
    /// handshake fails after this point, the network part reports that the
    /// session ended.
    pub session: SessionId,
    /// The member the session belongs to.
    pub user: UserId,
    /// The events the login caused, for the other sessions. The events
    /// that reach the new session later have greater sequence numbers than
    /// the snapshot names.
    pub outcome: Outcome,
}

/// A login the world refused.
#[derive(Debug)]
pub struct Refused {
    /// Why. After [`Refusal::JoinRequired`] the client may try again on
    /// the same connection.
    pub refusal: Refusal,
    /// What became due while the world looked at the login. A refusal
    /// itself changes nothing.
    pub outcome: Outcome,
}
