//! Every bound of the engine, as a named constant.
//!
//! | Bound | What happens when it is reached |
//! |---|---|
//! | [`MAX_SESSIONS`] | `connect` fails with [`ConnectError::TooManySessions`](crate::ConnectError::TooManySessions) |
//! | [`COMMAND_QUEUE_CAPACITY`] | The caller's `request` waits for room. The session task never waits on the network while it holds a command, so the wait is short |
//! | [`MAX_IN_FLIGHT_REQUESTS`] | The request fails at once with [`RequestError::Busy`](crate::RequestError::Busy) |
//! | [`MAX_REQUEST_OUTBOX_BYTES`] | The same: a server that does not read gets no more requests queued |
//! | [`MAX_BULK_STREAMS`] | The bulk request waits in a queue of [`MAX_QUEUED_BULK_REQUESTS`]; beyond that it fails with `Busy` |
//! | [`CHANGE_STREAM_CAPACITY`] | The oldest batches are dropped for the subscriber that fell behind, which is told to read the snapshot again ([`Update::Resync`](crate::Update::Resync)). The session task never waits for a subscriber |
//! | [`MAX_TABLE_ROWS`] | The server is at fault: the connection is closed with `PROTOCOL_VIOLATION` |
//! | [`REQUEST_TIMEOUT`], [`BULK_TIMEOUT`] | The request fails with [`RequestError::TimedOut`](crate::RequestError::TimedOut); a late answer is ignored |

use core::time::Duration;

use parties_proto::limits::{MAX_BULK_STREAMS as WIRE_BULK_STREAMS, MAX_CONTROL_FRAME_LEN};

/// How many sessions an engine holds at once (decision D-14: more than
/// one).
pub const MAX_SESSIONS: usize = 8;

/// How many commands wait between the callers of a session and its task.
pub const COMMAND_QUEUE_CAPACITY: usize = 64;

/// How many requests of a session may wait for their response at once.
pub const MAX_IN_FLIGHT_REQUESTS: usize = 64;

/// How many bytes of requests may be encoded and not yet taken by the
/// transport: four of the longest control frames.
pub const MAX_REQUEST_OUTBOX_BYTES: usize = 4 * MAX_CONTROL_FRAME_LEN;

/// How many bulk streams a session has open at once: the limit of the
/// protocol (`docs/rust-rewrite/03-protocol-v2.md` section 7).
pub const MAX_BULK_STREAMS: usize = WIRE_BULK_STREAMS as usize;

/// How many bulk requests wait for a free stream.
pub const MAX_QUEUED_BULK_REQUESTS: usize = 16;

/// How many batches of changes a subscriber may be behind.
pub const CHANGE_STREAM_CAPACITY: usize = 256;

/// How many rows one collection of the mirror holds. A state snapshot has
/// at most 16,384 entries in all; events may add to that, and a server must
/// not be able to make a client buffer without bound.
pub const MAX_TABLE_ROWS: usize = 65_536;

/// How long a request waits for its response.
pub const REQUEST_TIMEOUT: Duration = Duration::from_secs(30);

/// How long a bulk request may take from opening its stream to the end of
/// the result.
pub const BULK_TIMEOUT: Duration = Duration::from_secs(60);
