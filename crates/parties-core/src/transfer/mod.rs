//! Uploads and downloads
//! (`docs/architecture/03-protocol-v2.md` section 7).
//!
//! A transfer is a row of
//! [`SessionState::transfers`](crate::SessionState::transfers): its size,
//! how much of it is there, and where it stands ([`TransferStatus`]). The
//! session task is the only writer of that row. The bytes move in tasks of
//! their own (`worker`), one buffer of 64 KiB each, and never through the
//! session task: a file is read from and written to disk as it crosses the
//! stream, and is never in memory as a whole.
//!
//! | | Upload | Download |
//! |---|---|---|
//! | Started by | [`SessionHandle::upload`](crate::SessionHandle::upload), into the draft of an open chat | [`SessionHandle::download`](crate::SessionHandle::download), to a path the caller chose |
//! | Before a byte moves | The file is read once for its SHA-512 and its size (`Preparing`), then announced with `BeginUpload` | A partial file from an earlier attempt is read once, to continue behind it |
//! | Integrity | The hash is computed again while the bytes are sent; a file that changed meanwhile ends the upload. The server checks what it got against the announced hash | The hash is computed while the bytes are written and compared with the attachment's. A mismatch deletes the file |
//! | A lost connection | `Waiting`; on the next connection the upload resumes at the offset the server names | `Waiting`; on the next connection the download continues behind what the partial file holds |
//! | Cancelled | The stream is reset with `CANCELLED`, which makes the server drop the upload | The partial file is deleted |
//! | At once per session | [`MAX_ACTIVE_UPLOADS`](crate::limits::MAX_ACTIVE_UPLOADS); the rest are `Queued` | [`MAX_ACTIVE_DOWNLOADS`](crate::limits::MAX_ACTIVE_DOWNLOADS) |
//!
//! A download is written to the path of the caller with `.part` appended
//! and renamed once it is whole and has the hash of its attachment. The
//! name a server gives a file is shown and nothing else: no path is ever
//! made from it.
//!
//! One kind of transfer has no row and no path: an attachment that is
//! shown where its message is, a picture, is fetched into memory
//! ([`inline`]). It is bounded in size, checked like a download, and kept
//! in a cache with a byte budget.

pub mod inline;
pub(crate) mod worker;

use std::path::PathBuf;

use parties_proto::bytes::Bytes;
use parties_proto::codes::StreamResetCode;
use parties_proto::text::TextError;
use parties_proto::v2;
use thiserror::Error;

use crate::error::RequestError;

/// The id of a transfer in its session. It is local to this process.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct TransferId(pub(crate) u64);

impl TransferId {
    /// The id as a number, for a user interface that keys rows by it.
    #[must_use]
    pub const fn get(self) -> u64 {
        self.0
    }
}

/// Which way a transfer goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TransferKind {
    /// A file on its way to the server, for a message of this channel.
    Upload {
        /// The channel whose draft the upload belongs to.
        channel_id: u64,
    },
    /// An attachment on its way to this device.
    Download {
        /// The attachment.
        attachment_id: u64,
    },
}

/// Where a transfer stands.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TransferStatus {
    /// It waits for one of the transfers that run to end, or, an upload, for
    /// the server to take announcements again.
    Queued,
    /// An upload: the file is being read for its hash, or announced to the
    /// server. No byte has moved.
    Preparing,
    /// Bytes are moving.
    Active,
    /// The connection is away. The transfer goes on from where it stopped
    /// once the session is connected again.
    Waiting,
    /// Every byte arrived and was checked. An upload is ready to be named
    /// in a message; a download is at its path.
    Done,
    /// The transfer ended without the file.
    Failed(TransferError),
}

/// One upload or download of a session.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Transfer {
    /// The id of the row.
    pub id: TransferId,
    /// Upload or download, and of what.
    pub kind: TransferKind,
    /// A download: where the caller wanted the file. A second try that is
    /// given the same path continues what the first one got.
    pub path: Option<PathBuf>,
    /// The name of the file, to show: the cleaned name of an upload, or
    /// the name the attachment has on the server. It is data, not a path.
    pub name: String,
    /// The length of the file in bytes; 0 for an upload that has not been
    /// read yet.
    pub size: u64,
    /// How many bytes of the file are on the other side. It is published
    /// at most every
    /// [`TRANSFER_PROGRESS_INTERVAL`](crate::limits::TRANSFER_PROGRESS_INTERVAL).
    pub transferred: u64,
    /// Where the transfer stands.
    pub status: TransferStatus,
    /// An upload that is done: the attachment the server made of it.
    pub attachment: Option<v2::Attachment>,
}

/// Where the bytes of an upload come from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum UploadSource {
    /// A file on this device. It is read twice, in pieces of 64 KiB: once
    /// for its hash, once to send it.
    Path(PathBuf),
    /// Bytes the caller holds already: a pasted image, a recording.
    Bytes(Bytes),
}

/// A file to upload.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NewUpload {
    /// Where the bytes come from.
    pub source: UploadSource,
    /// The name the file gets on the server. It is cleaned as the server
    /// cleans it (`parties_proto::text::file_name`).
    pub name: String,
    /// What the file is taken for, as `type/subtype`; empty when unknown.
    /// The server finds the type in the content.
    pub media_type: String,
    /// Images and video: the width in pixels, as a hint for the layout of
    /// a preview; 0 when unknown.
    pub width: u32,
    /// The height in pixels; 0 when unknown.
    pub height: u32,
}

impl NewUpload {
    /// The file at `path`, under its own name.
    #[must_use]
    pub fn file(path: impl Into<PathBuf>) -> Self {
        let path = path.into();
        let name = path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default();
        Self {
            source: UploadSource::Path(path),
            name,
            media_type: String::new(),
            width: 0,
            height: 0,
        }
    }

    /// Bytes the caller holds, under `name`.
    #[must_use]
    pub fn bytes(name: impl Into<String>, bytes: Bytes) -> Self {
        Self {
            source: UploadSource::Bytes(bytes),
            name: name.into(),
            media_type: String::new(),
            width: 0,
            height: 0,
        }
    }

    /// Names the media type.
    #[must_use]
    pub fn with_media_type(mut self, media_type: impl Into<String>) -> Self {
        self.media_type = media_type.into();
        self
    }
}

/// Why a transfer did not start, or ended without the file.
#[derive(Clone, Debug, PartialEq, Eq, Error)]
pub enum TransferError {
    /// An upload belongs to the draft of an open chat, and the chat of the
    /// channel is not open.
    #[error("the chat of the channel is not open")]
    NotOpen,
    /// There is no such transfer.
    #[error("there is no such transfer")]
    NoSuchTransfer,
    /// As many transfers of this kind run or wait as may: a draft has ten
    /// uploads, a member ten that are not sent, and
    /// [`MAX_QUEUED_DOWNLOADS`](crate::limits::MAX_QUEUED_DOWNLOADS)
    /// downloads wait.
    #[error("too many transfers")]
    TooMany,
    /// The file name is empty or too long once it is cleaned.
    #[error("the file name is not allowed: {0}")]
    Name(TextError),
    /// The media type is not of the form `type/subtype`.
    #[error("the media type is not allowed: {0}")]
    MediaType(TextError),
    /// The file is larger than the member may upload, as far as the mirror
    /// knows the limit. Nothing was sent.
    #[error("{size} bytes are more than the {max} the member may upload")]
    TooLarge {
        /// The length of the file.
        size: u64,
        /// The limit.
        max: u64,
    },
    /// Reading or writing the file on this device failed.
    #[error("the file could not be read or written: {0:?}")]
    Io(std::io::ErrorKind),
    /// The file changed while it was uploaded: it no longer has the size
    /// or the hash that was announced.
    #[error("the file changed while it was uploaded")]
    SourceChanged,
    /// Another download of this session is being written to the same
    /// path.
    #[error("another download is being written to this path")]
    PathInUse,
    /// The attachment to download has no id or no SHA-512.
    #[error("the attachment cannot be downloaded")]
    BadAttachment,
    /// What was downloaded does not have the hash of the attachment. The
    /// partial file was deleted.
    #[error("the download does not have the hash of the attachment")]
    HashMismatch,
    /// The server sent more bytes than it announced. The partial file was
    /// deleted.
    #[error("the server sent more bytes than it announced")]
    Overrun,
    /// The server ended the stream before the file was whole, on a
    /// connection that is still there.
    #[error("the stream ended before the file was whole")]
    Truncated,
    /// A reply of the server is not what the protocol says.
    #[error("the reply of the server is malformed")]
    Malformed,
    /// The server refused. `LimitExceeded` is the upload limit, the daily
    /// quota, the number of uploads a member may have under way, or a file
    /// store that is full; `NotFound` an upload that ran out of time or an
    /// attachment that is gone.
    #[error("the server refused the transfer: {0}")]
    Refused(RequestError),
    /// The server reset the stream.
    #[error("the server reset the stream")]
    Reset {
        /// The code it gave, when this version knows it.
        code: Option<StreamResetCode>,
    },
    /// Nothing moved for [`TRANSFER_STALL_TIMEOUT`](crate::limits::TRANSFER_STALL_TIMEOUT).
    #[error("the transfer stalled")]
    TimedOut,
    /// The session ended before the transfer did.
    #[error("the session ended")]
    Disconnected,
}

impl From<std::io::Error> for TransferError {
    fn from(error: std::io::Error) -> Self {
        Self::Io(error.kind())
    }
}

// ---------------------------------------------------------------------
// The two state machines
// ---------------------------------------------------------------------

/// What an upload does next.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum UploadStep {
    /// Nothing: a step is under way, the upload is over, or it waits for a
    /// connection or for another transfer to end.
    Wait,
    /// Read the file for its hash and its size.
    Hash,
    /// Announce the file with `BeginUpload`.
    Announce,
    /// Open an upload stream and send. With `resume` the server is asked
    /// how much it holds, and the bytes go on from there.
    Stream {
        /// Whether an earlier stream may have carried bytes.
        resume: bool,
    },
}

/// Where an upload stands between its steps.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum UploadPhase {
    New,
    Hashing,
    Hashed,
    Announcing,
    Announced { resume: bool },
    Streaming,
    Done,
    Failed,
}

/// The steps of one upload: read, announce, send, and what a lost
/// connection puts back. It holds no file and no socket.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct UploadMachine {
    phase: UploadPhase,
}

impl UploadMachine {
    pub(crate) const fn new() -> Self {
        Self {
            phase: UploadPhase::New,
        }
    }

    /// The step to begin now. Reading needs no connection; announcing and
    /// sending do. A step is only begun while fewer transfers run than
    /// may (`slot_free`).
    pub(crate) const fn step(&self, connected: bool, slot_free: bool) -> UploadStep {
        if !slot_free {
            return UploadStep::Wait;
        }
        match self.phase {
            UploadPhase::New => UploadStep::Hash,
            UploadPhase::Hashed if connected => UploadStep::Announce,
            UploadPhase::Announced { resume } if connected => UploadStep::Stream { resume },
            _ => UploadStep::Wait,
        }
    }

    /// The step [`UploadMachine::step`] named has begun.
    pub(crate) const fn begun(&mut self, step: UploadStep) {
        self.phase = match step {
            UploadStep::Wait => self.phase,
            UploadStep::Hash => UploadPhase::Hashing,
            UploadStep::Announce => UploadPhase::Announcing,
            UploadStep::Stream { .. } => UploadPhase::Streaming,
        };
    }

    /// The file was read.
    pub(crate) fn hashed(&mut self) {
        if self.phase == UploadPhase::Hashing {
            self.phase = UploadPhase::Hashed;
        }
    }

    /// The server gave a token.
    pub(crate) fn announced(&mut self) {
        if self.phase == UploadPhase::Announcing {
            self.phase = UploadPhase::Announced { resume: false };
        }
    }

    /// The announcement did not get through: it is made again.
    pub(crate) fn unannounced(&mut self) {
        if self.phase == UploadPhase::Announcing {
            self.phase = UploadPhase::Hashed;
        }
    }

    /// The connection ended. An announcement that was under way is made
    /// again: whether the server took it is not known, and a token nobody
    /// uses runs out by itself. A stream that was under way resumes.
    pub(crate) fn disconnected(&mut self) {
        self.phase = match self.phase {
            UploadPhase::Announcing => UploadPhase::Hashed,
            UploadPhase::Streaming => UploadPhase::Announced { resume: true },
            phase => phase,
        };
    }

    /// The server took the whole file.
    pub(crate) const fn completed(&mut self) {
        self.phase = UploadPhase::Done;
    }

    /// The upload ended without the file.
    pub(crate) const fn failed(&mut self) {
        self.phase = UploadPhase::Failed;
    }

    /// Whether a step is under way: the upload holds one of the places of
    /// the transfers that run.
    pub(crate) const fn is_running(&self) -> bool {
        matches!(
            self.phase,
            UploadPhase::Hashing | UploadPhase::Announcing | UploadPhase::Streaming
        )
    }

    /// Whether the upload is over, one way or the other.
    pub(crate) const fn is_over(&self) -> bool {
        matches!(self.phase, UploadPhase::Done | UploadPhase::Failed)
    }

    /// Whether the server took the whole file.
    #[cfg(test)]
    pub(crate) const fn is_done(&self) -> bool {
        matches!(self.phase, UploadPhase::Done)
    }

    /// Whether the server may hold a token of this upload that no stream
    /// carries: it is told when the upload is cancelled.
    pub(crate) const fn holds_token(&self) -> bool {
        matches!(self.phase, UploadPhase::Announced { .. })
    }

    /// What the row of the upload says.
    pub(crate) const fn status(&self, connected: bool) -> Option<TransferStatus> {
        Some(match self.phase {
            UploadPhase::New => TransferStatus::Queued,
            UploadPhase::Hashing | UploadPhase::Announcing => TransferStatus::Preparing,
            UploadPhase::Hashed | UploadPhase::Announced { .. } if !connected => {
                TransferStatus::Waiting
            }
            UploadPhase::Hashed | UploadPhase::Announced { .. } => TransferStatus::Queued,
            UploadPhase::Streaming => TransferStatus::Active,
            UploadPhase::Done => TransferStatus::Done,
            // The row holds the reason.
            UploadPhase::Failed => return None,
        })
    }
}

/// The steps of one download: it runs, and a lost connection makes it run
/// again, behind what the partial file holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum DownloadMachine {
    /// It waits for a connection or for another transfer to end.
    Queued,
    /// Its stream is open.
    Running,
    /// The file is at its path.
    Done,
    /// It ended without the file.
    Failed,
}

impl DownloadMachine {
    /// Whether to open the stream now.
    pub(crate) const fn starts(&self, connected: bool, slot_free: bool) -> bool {
        matches!(self, Self::Queued) && connected && slot_free
    }

    /// The connection ended: a download that ran continues on the next
    /// one.
    pub(crate) fn disconnected(&mut self) {
        if *self == Self::Running {
            *self = Self::Queued;
        }
    }

    /// What the row of the download says.
    pub(crate) const fn status(&self, connected: bool) -> Option<TransferStatus> {
        Some(match self {
            Self::Queued if !connected => TransferStatus::Waiting,
            Self::Queued => TransferStatus::Queued,
            Self::Running => TransferStatus::Active,
            Self::Done => TransferStatus::Done,
            Self::Failed => return None,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_upload_reads_announces_and_sends() {
        let mut upload = UploadMachine::new();
        assert_eq!(upload.status(true), Some(TransferStatus::Queued));
        // No place is free: it waits.
        assert_eq!(upload.step(true, false), UploadStep::Wait);
        // Reading needs no connection.
        assert_eq!(upload.step(false, true), UploadStep::Hash);
        upload.begun(UploadStep::Hash);
        assert!(upload.is_running());
        assert_eq!(upload.status(false), Some(TransferStatus::Preparing));
        assert_eq!(upload.step(true, true), UploadStep::Wait);

        upload.hashed();
        // Announcing does.
        assert_eq!(upload.step(false, true), UploadStep::Wait);
        assert_eq!(upload.status(false), Some(TransferStatus::Waiting));
        assert_eq!(upload.step(true, true), UploadStep::Announce);
        upload.begun(UploadStep::Announce);
        upload.announced();
        assert!(upload.holds_token());

        assert_eq!(
            upload.step(true, true),
            UploadStep::Stream { resume: false }
        );
        upload.begun(UploadStep::Stream { resume: false });
        assert_eq!(upload.status(true), Some(TransferStatus::Active));
        assert!(!upload.holds_token());
        upload.completed();
        assert!(upload.is_done() && upload.is_over() && !upload.is_running());
        assert_eq!(upload.status(true), Some(TransferStatus::Done));
        assert_eq!(upload.step(true, true), UploadStep::Wait);
    }

    #[test]
    fn a_lost_connection_resumes_the_stream_and_repeats_the_announcement() {
        // Lost while the bytes moved: the next stream resumes.
        let mut upload = UploadMachine::new();
        upload.begun(UploadStep::Hash);
        upload.hashed();
        upload.begun(UploadStep::Announce);
        upload.announced();
        upload.begun(UploadStep::Stream { resume: false });
        upload.disconnected();
        assert_eq!(upload.status(false), Some(TransferStatus::Waiting));
        assert_eq!(upload.step(false, true), UploadStep::Wait);
        assert_eq!(upload.step(true, true), UploadStep::Stream { resume: true });
        // Lost again before the stream opened: still a resume.
        upload.disconnected();
        assert_eq!(upload.step(true, true), UploadStep::Stream { resume: true });

        // Lost while the announcement was under way: it is made again.
        let mut upload = UploadMachine::new();
        upload.begun(UploadStep::Hash);
        upload.hashed();
        upload.begun(UploadStep::Announce);
        upload.disconnected();
        assert_eq!(upload.step(true, true), UploadStep::Announce);
        // A late answer of the old connection changes nothing.
        upload.announced();
        assert_eq!(upload.step(true, true), UploadStep::Announce);

        // Refused for the rate of the requests, which costs no connection.
        upload.begun(UploadStep::Announce);
        upload.unannounced();
        assert!(!upload.is_running());
        assert_eq!(upload.status(true), Some(TransferStatus::Queued));
        assert_eq!(upload.step(true, true), UploadStep::Announce);

        // Lost while the file was read: reading goes on.
        let mut upload = UploadMachine::new();
        upload.begun(UploadStep::Hash);
        upload.disconnected();
        assert!(upload.is_running());
        upload.hashed();
        assert_eq!(upload.step(true, true), UploadStep::Announce);
    }

    #[test]
    fn a_failed_upload_does_nothing_more() {
        let mut upload = UploadMachine::new();
        upload.begun(UploadStep::Hash);
        upload.failed();
        assert!(upload.is_over() && !upload.is_done());
        assert_eq!(upload.status(true), None);
        assert_eq!(upload.step(true, true), UploadStep::Wait);
        upload.disconnected();
        upload.hashed();
        assert!(upload.is_over());
    }

    #[test]
    fn a_download_runs_again_after_a_lost_connection() {
        let mut download = DownloadMachine::Queued;
        assert!(!download.starts(false, true));
        assert!(!download.starts(true, false));
        assert_eq!(download.status(false), Some(TransferStatus::Waiting));
        assert!(download.starts(true, true));
        download = DownloadMachine::Running;
        assert_eq!(download.status(true), Some(TransferStatus::Active));
        assert!(!download.starts(true, true));
        download.disconnected();
        assert_eq!(download, DownloadMachine::Queued);
        assert!(download.starts(true, true));

        let mut done = DownloadMachine::Done;
        done.disconnected();
        assert_eq!(done.status(true), Some(TransferStatus::Done));
        assert_eq!(DownloadMachine::Failed.status(true), None);
    }

    #[test]
    fn an_upload_takes_the_name_of_its_file() {
        let upload = NewUpload::file("some/dir/notes.txt").with_media_type("text/plain");
        assert_eq!(upload.name, "notes.txt");
        assert_eq!(upload.media_type, "text/plain");
        let pasted = NewUpload::bytes("paste.png", Bytes::from_static(b"png"));
        assert_eq!(
            pasted.source,
            UploadSource::Bytes(Bytes::from_static(b"png"))
        );
    }
}
