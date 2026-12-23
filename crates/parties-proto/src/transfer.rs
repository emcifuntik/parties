//! File transfer streams: uploads (`0x02`), downloads (`0x03`) and profile
//! picture uploads (`0x04`)
//! (`docs/architecture/03-protocol-v2.md` section 7;
//! `docs/architecture/13-profiles-access-and-hardware-keys.md` section 3).
//!
//! A transfer stream is opened by the client. After the stream type, each
//! side first writes frames like those of the control stream, with the
//! limit [`FrameCodec::TRANSFER`]; the file itself follows as plain bytes,
//! with no framing, and the end of the stream is the end of the file.
//!
//! | Stream | The client writes | The server writes |
//! |---|---|---|
//! | Upload | [`UploadHeader`], the bytes, FIN | [`UploadReply`](crate::v2::UploadReply) `accepted`, then `completed`, FIN |
//! | Download | [`DownloadHeader`], FIN | [`DownloadReply`](crate::v2::DownloadReply) `accepted`, the bytes, FIN |
//! | Picture upload | [`PictureUploadHeader`], the bytes, FIN | [`UploadReply`](crate::v2::UploadReply) `completed`, FIN |
//!
//! A picture upload stream carries one of two pictures: a profile picture
//! the server asked for ([`check_picture_header`]), or the preview of a
//! video track the session publishes, which nobody asked for
//! ([`is_preview`], [`check_preview_header`];
//! `docs/architecture/03-protocol-v2.md` section 6.6).
//!
//! - **Accepted.** The server checks the header before it keeps a byte: the
//!   token of an upload, the right to read an attachment, the announced
//!   size of a picture.
//! - **Refused.** The server writes a reply with `refused` in place of the
//!   one above, finishes its side and stops the client's with
//!   [`StreamResetCode::NotAllowed`]. A stream that cannot even be answered
//!   (too many transfers open, a header that does not decode) is reset.
//! - **Resumed.** An upload that was cut off continues on a new stream with
//!   the same token and `resume` set: the client waits for `accepted`,
//!   which names the offset the server holds the file up to, and sends from
//!   there. A download names the offset it wants to start at.
//! - **Cancelled.** Either side resets its half of the stream with
//!   [`StreamResetCode::Cancelled`]. The server drops a cancelled upload.
//! - **Sizes.** The stream carries exactly the bytes announced. One byte
//!   more is refused the moment it arrives ([`StreamResetCode::TooLarge`]);
//!   a stream that ends early is not a file. [`TransferProgress`] counts.
//! - **Hashes.** A file is named by its SHA-512: the uploader announces it,
//!   the server checks what it received against it, and a downloader checks
//!   what it received against the attachment record. This crate carries
//!   the hashes and checks their length; computing them is the caller's.
//! - **Chunking.** The bytes are not framed. A side reads and writes them
//!   [`TRANSFER_CHUNK_LEN`] at a time, to and from disk, so a transfer
//!   holds one buffer of that size whatever the size of the file.
//!
//! # Example
//!
//! ```
//! use bytes::BytesMut;
//! use parties_proto::frame::FrameCodec;
//! use parties_proto::stream::StreamType;
//! use parties_proto::transfer::{self, TransferProgress};
//! use parties_proto::v2::DownloadHeader;
//!
//! // The client opens a download stream for the second half of a file.
//! let mut stream = BytesMut::new();
//! transfer::open(&DownloadHeader { attachment_id: 77, offset: 500 }, &mut stream)?;
//!
//! // The server reads the type, then the header.
//! let (stream_type, len) = StreamType::decode(&stream)?.expect("complete");
//! assert_eq!(stream_type, StreamType::Download);
//! let _ = stream.split_to(len);
//! let header: DownloadHeader =
//!     FrameCodec::TRANSFER.decode_message(&mut stream)?.expect("complete");
//!
//! // It sends the bytes from the offset to the end of a file of 1000 bytes.
//! let mut progress = TransferProgress::new(1000, header.offset)?;
//! while !progress.is_complete() {
//!     let chunk = progress.next_chunk_len();
//!     progress.advance(chunk)?;
//! }
//! assert_eq!(progress.transferred(), 1000);
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```

use bytes::BytesMut;
use prost::Message;
use thiserror::Error;

use crate::codes::StreamResetCode;
use crate::frame::{FrameCodec, FrameError};
use crate::limits::{
    CONTENT_HASH_LEN, MAX_PICTURE_LEN, MAX_TRACK_PREVIEW_LEN, PICTURE_HASH_LEN, TRANSFER_CHUNK_LEN,
    UPLOAD_TOKEN_LEN,
};
use crate::stream::StreamType;
use crate::v2::{
    BeginUpload, DownloadHeader, PictureFormat, PictureUploadHeader, StatusCode, UploadHeader,
};

/// The first frame a client writes on a transfer stream.
pub trait TransferHeader: Message + Default {
    /// The type of the stream the header opens.
    const STREAM_TYPE: StreamType;
}

impl TransferHeader for UploadHeader {
    const STREAM_TYPE: StreamType = StreamType::Upload;
}

impl TransferHeader for DownloadHeader {
    const STREAM_TYPE: StreamType = StreamType::Download;
}

impl TransferHeader for PictureUploadHeader {
    const STREAM_TYPE: StreamType = StreamType::PictureUpload;
}

/// Appends what opens a transfer stream to `dst`: the stream type, then the
/// header as one frame. For an upload the bytes of the file go right
/// behind it, unless the upload resumes.
///
/// # Errors
///
/// [`FrameError::TooLong`] when the header does not fit a transfer frame;
/// nothing is written then.
pub fn open<H: TransferHeader>(header: &H, dst: &mut BytesMut) -> Result<(), FrameError> {
    let start = dst.len();
    H::STREAM_TYPE.encode(dst);
    let framed = FrameCodec::TRANSFER.encode(header, dst);
    if framed.is_err() {
        dst.truncate(start);
    }
    framed
}

/// Why a transfer is refused or broken off.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Error)]
pub enum TransferError {
    /// The upload token does not have [`UPLOAD_TOKEN_LEN`] bytes.
    #[error("an upload token of {len} bytes; it has 16")]
    BadToken {
        /// The length of the token.
        len: usize,
    },
    /// The hash does not have the length of a SHA-512.
    #[error("a hash of {len} bytes; a SHA-512 has 64")]
    BadHash {
        /// The length of the hash.
        len: usize,
    },
    /// The picture names no format this version knows.
    #[error("the unknown picture format {format}")]
    UnknownFormat {
        /// The number of the format.
        format: i32,
    },
    /// The announced size is 0 where a file must have content, or above the
    /// limit.
    #[error("an announced size of {size} bytes; the limit is {max}")]
    BadSize {
        /// The size announced.
        size: u64,
        /// The largest size allowed.
        max: u64,
    },
    /// The offset lies behind the end of the file.
    #[error("the offset {offset} lies behind the end of a file of {size} bytes")]
    OffsetBeyondEnd {
        /// The offset asked for.
        offset: u64,
        /// The length of the file.
        size: u64,
    },
    /// The stream carries more bytes than announced.
    #[error("the stream carries more than the {size} bytes announced")]
    Overrun {
        /// The length announced.
        size: u64,
    },
    /// The stream ended before the announced size.
    #[error("the stream ended after {transferred} of {size} bytes")]
    Truncated {
        /// How many bytes of the file are there, the offset included.
        transferred: u64,
        /// The length announced.
        size: u64,
    },
}

impl TransferError {
    /// The code to reset or stop the stream with.
    #[must_use]
    pub const fn reset_code(&self) -> StreamResetCode {
        match self {
            Self::BadToken { .. } | Self::BadHash { .. } | Self::UnknownFormat { .. } => {
                StreamResetCode::Malformed
            }
            Self::BadSize { .. } | Self::Overrun { .. } => StreamResetCode::TooLarge,
            Self::OffsetBeyondEnd { .. } => StreamResetCode::NotAllowed,
            Self::Truncated { .. } => StreamResetCode::Cancelled,
        }
    }

    /// The status of the `refused` reply, for the errors a server can still
    /// answer with one.
    #[must_use]
    pub const fn status_code(&self) -> StatusCode {
        match self {
            Self::BadSize { .. } | Self::Overrun { .. } => StatusCode::LimitExceeded,
            Self::BadToken { .. }
            | Self::BadHash { .. }
            | Self::UnknownFormat { .. }
            | Self::OffsetBeyondEnd { .. }
            | Self::Truncated { .. } => StatusCode::Invalid,
        }
    }
}

/// The token of an upload header, when it has the form of one. Whether it
/// names an upload is the server's to look up.
///
/// # Errors
///
/// [`TransferError::BadToken`].
pub fn upload_token(header: &UploadHeader) -> Result<[u8; UPLOAD_TOKEN_LEN], TransferError> {
    <[u8; UPLOAD_TOKEN_LEN]>::try_from(&header.token[..]).map_err(|_| TransferError::BadToken {
        len: header.token.len(),
    })
}

/// Checks what `BeginUpload` announces as far as this crate can: the hash
/// has the length of a SHA-512, and the size is within `max_size` bytes,
/// the member's upload limit. The file name and the media type have rules
/// of their own in [`crate::text`]. An empty file is a file.
///
/// # Errors
///
/// [`TransferError::BadHash`] or [`TransferError::BadSize`].
pub fn check_begin_upload(request: &BeginUpload, max_size: u64) -> Result<(), TransferError> {
    if request.sha512.len() != CONTENT_HASH_LEN {
        return Err(TransferError::BadHash {
            len: request.sha512.len(),
        });
    }
    if request.size > max_size {
        return Err(TransferError::BadSize {
            size: request.size,
            max: max_size,
        });
    }
    Ok(())
}

/// Checks the header of a picture upload: a hash of the right length, a
/// known format, and a size between 1 byte and [`MAX_PICTURE_LEN`]. Returns
/// the format.
///
/// # Errors
///
/// [`TransferError::BadHash`], [`TransferError::UnknownFormat`] or
/// [`TransferError::BadSize`].
pub fn check_picture_header(header: &PictureUploadHeader) -> Result<PictureFormat, TransferError> {
    if header.sha512.len() != PICTURE_HASH_LEN {
        return Err(TransferError::BadHash {
            len: header.sha512.len(),
        });
    }
    let format = match PictureFormat::try_from(header.format) {
        Ok(PictureFormat::Unspecified) | Err(_) => {
            return Err(TransferError::UnknownFormat {
                format: header.format,
            });
        }
        Ok(format) => format,
    };
    // Lossless: the limit is 128 KiB.
    let max = MAX_PICTURE_LEN as u64;
    let size = u64::from(header.size);
    if size == 0 || size > max {
        return Err(TransferError::BadSize { size, max });
    }
    Ok(format)
}

/// Whether the header of a picture upload announces the preview of a video
/// track, not a profile picture.
#[must_use]
pub const fn is_preview(header: &PictureUploadHeader) -> bool {
    header.preview_track_id != 0
}

/// The header that announces the preview of a track: a PNG of `size`
/// bytes.
#[must_use]
pub fn preview_header(track_id: u32, size: u32) -> PictureUploadHeader {
    PictureUploadHeader {
        sha512: bytes::Bytes::new(),
        format: PictureFormat::Png.into(),
        size,
        preview_track_id: track_id,
    }
}

/// Checks the header of the upload of a track's preview
/// ([`is_preview`]): no hash, the format PNG, and a size between 1 byte
/// and [`MAX_TRACK_PREVIEW_LEN`]. Returns the id of the track. Whether the
/// session publishes such a track is the server's to look up.
///
/// # Errors
///
/// [`TransferError::BadHash`], [`TransferError::UnknownFormat`] or
/// [`TransferError::BadSize`].
pub fn check_preview_header(header: &PictureUploadHeader) -> Result<u32, TransferError> {
    if !header.sha512.is_empty() {
        return Err(TransferError::BadHash {
            len: header.sha512.len(),
        });
    }
    if header.format != i32::from(PictureFormat::Png) {
        return Err(TransferError::UnknownFormat {
            format: header.format,
        });
    }
    // Lossless: the limit is far below 4 GiB.
    let max = MAX_TRACK_PREVIEW_LEN as u64;
    let size = u64::from(header.size);
    if size == 0 || size > max {
        return Err(TransferError::BadSize { size, max });
    }
    Ok(header.preview_track_id)
}

/// Counts the bytes of a file as they cross a transfer stream, on either
/// side: the sender takes the length of its next write from it, the
/// receiver holds the stream to the size announced.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TransferProgress {
    size: u64,
    transferred: u64,
}

impl TransferProgress {
    /// A transfer of a file of `size` bytes that starts at `offset`: 0 for
    /// a whole file, more for one that resumes.
    ///
    /// # Errors
    ///
    /// [`TransferError::OffsetBeyondEnd`] when `offset` is greater than
    /// `size`.
    pub const fn new(size: u64, offset: u64) -> Result<Self, TransferError> {
        if offset > size {
            return Err(TransferError::OffsetBeyondEnd { offset, size });
        }
        Ok(Self {
            size,
            transferred: offset,
        })
    }

    /// The length of the whole file.
    #[must_use]
    pub const fn size(&self) -> u64 {
        self.size
    }

    /// How many bytes of the file are there, the offset included.
    #[must_use]
    pub const fn transferred(&self) -> u64 {
        self.transferred
    }

    /// How many bytes are still to come.
    #[must_use]
    pub const fn remaining(&self) -> u64 {
        self.size - self.transferred
    }

    /// Whether every byte is there.
    #[must_use]
    pub const fn is_complete(&self) -> bool {
        self.transferred == self.size
    }

    /// How many bytes the sender writes next, or the receiver asks for:
    /// [`TRANSFER_CHUNK_LEN`], or what is left when that is less.
    #[must_use]
    pub const fn next_chunk_len(&self) -> usize {
        let remaining = self.remaining();
        if remaining < TRANSFER_CHUNK_LEN as u64 {
            // Less than the chunk length, so it fits.
            remaining as usize
        } else {
            TRANSFER_CHUNK_LEN
        }
    }

    /// Counts `len` bytes that were written or received.
    ///
    /// # Errors
    ///
    /// [`TransferError::Overrun`] when they are more than the file has
    /// left. Nothing is counted then: the receiver resets the stream.
    pub const fn advance(&mut self, len: usize) -> Result<(), TransferError> {
        // Lossless on every supported target.
        let len = len as u64;
        if len > self.remaining() {
            return Err(TransferError::Overrun { size: self.size });
        }
        self.transferred += len;
        Ok(())
    }

    /// The stream ended.
    ///
    /// # Errors
    ///
    /// [`TransferError::Truncated`] when bytes are missing: what arrived is
    /// not the file. A server keeps it for an upload that may resume.
    pub const fn finish(&self) -> Result<(), TransferError> {
        if self.is_complete() {
            Ok(())
        } else {
            Err(TransferError::Truncated {
                transferred: self.transferred,
                size: self.size,
            })
        }
    }
}
