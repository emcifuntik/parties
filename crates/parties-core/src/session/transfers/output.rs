//! What the tasks of the transfers report to the session.

use parties_proto::bytes::Bytes;
use parties_proto::v2;
use tokio::sync::oneshot;

use crate::pictures::{PictureError, PictureHash};
use crate::transfer::worker::{Hashed, StreamFailure, WantedInline};
use crate::transfer::{TransferError, TransferId};

/// What a step of a transfer reports when it ends.
pub(in crate::session) enum WorkerOutput {
    /// The source of an upload was read.
    Hashed {
        id: TransferId,
        attempt: u64,
        result: Result<Hashed, TransferError>,
    },
    /// An upload stream ended.
    Uploaded {
        id: TransferId,
        attempt: u64,
        result: Result<v2::Attachment, StreamFailure>,
    },
    /// A download ended.
    Downloaded {
        id: TransferId,
        attempt: u64,
        result: Result<(), StreamFailure>,
    },
    /// A step that was cancelled has stopped and cleaned up.
    Cancelled { id: TransferId },
    /// A fetch of an attachment into memory ended.
    Inline {
        wanted: WantedInline,
        result: Result<Bytes, StreamFailure>,
    },
    /// The user's profile picture was sent, or not.
    Picture {
        reply: Option<oneshot::Sender<Result<(), PictureError>>>,
        result: Result<(), PictureError>,
    },
    /// A look at the disk for profile pictures ended: what it found, by
    /// hash.
    KeptPictures { found: Vec<(PictureHash, Bytes)> },
    /// A look at the disk for an attachment that is shown in place ended.
    KeptInline {
        wanted: WantedInline,
        found: Option<Bytes>,
    },
    /// A helper that has nothing to report.
    Quiet,
}
