//! The bounds of the uploads and downloads of a session.

use core::time::Duration;

use parties_proto::limits::{MAX_PENDING_UPLOADS, TRANSFER_CHUNK_LEN};

/// How many uploads of a session read their file or send it at once.
pub const MAX_ACTIVE_UPLOADS: usize = 2;

/// How many downloads of a session run at once. With the uploads that is
/// the four file streams a connection may have
/// (`docs/architecture/03-protocol-v2.md` section 9). A fetch into memory
/// ([`MAX_ACTIVE_INLINE_FETCHES`](super::MAX_ACTIVE_INLINE_FETCHES)) takes
/// one of the four as well: an upload or a download that finds all four
/// taken waits for one.
pub const MAX_ACTIVE_DOWNLOADS: usize = 2;

/// How many uploads a session has that no message was sent with: the
/// number a member may have under way or unsent (section 9).
pub const MAX_UPLOADS: usize = MAX_PENDING_UPLOADS;

/// How many downloads wait for one that runs to end.
pub const MAX_QUEUED_DOWNLOADS: usize = 32;

/// How many downloads that ended keep their row, so that a view can show
/// how they ended.
pub const MAX_FINISHED_DOWNLOADS: usize = 16;

/// The buffer one transfer holds: files are read and written this many
/// bytes at a time (section 7).
pub const TRANSFER_BUFFER_LEN: usize = TRANSFER_CHUNK_LEN;

/// How often the bytes a transfer moved are published: ten times a
/// second.
pub const TRANSFER_PROGRESS_INTERVAL: Duration = Duration::from_millis(100);

/// How long a transfer stream may say nothing: no byte taken, no reply.
pub const TRANSFER_STALL_TIMEOUT: Duration = Duration::from_secs(60);
