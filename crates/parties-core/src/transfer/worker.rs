//! The tasks that move the bytes of a transfer
//! (`docs/architecture/03-protocol-v2.md` section 7).
//!
//! Each function here is one step of one transfer and runs as a task of
//! its own, started and ended by the session task. A step holds one buffer
//! of [`TRANSFER_CHUNK_LEN`] bytes whatever the size of the file, says how
//! far it is through a counter the session task samples, and ends with a
//! typed result. Dropping a step resets its stream with `CANCELLED`.
//!
//! A file that was downloaded carries the mark Windows puts on what comes
//! from the internet.
//!
//! Nothing a server sends is trusted here: a reply that does not decode, a
//! download with other bytes or more bytes than announced, a stream that
//! says nothing for [`TRANSFER_STALL_TIMEOUT`].

use core::future::Future;
use core::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::ffi::OsString;
use std::io::Read as _;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use parties_proto::bytes::{Bytes, BytesMut};
use parties_proto::codes::StreamResetCode;
use parties_proto::frame::FrameCodec;
use parties_proto::limits::{
    CONTENT_HASH_LEN, MAX_TRANSFER_FRAME_LEN, TRANSFER_CHUNK_LEN, UPLOAD_TOKEN_LEN,
};
use parties_proto::prost::Message;
use parties_proto::request::RequestKind;
use parties_proto::stream::StreamType;
use parties_proto::transfer::{self, TransferProgress};
use parties_proto::v2::{
    self, DownloadHeader, DownloadReply, PictureFormat, PictureUploadHeader, StatusCode,
    UploadHeader, UploadReply, download_reply, upload_reply,
};
use parties_transport::{Connection, OpenStreamError, RecvStream, SendStream, StreamError};
use sha2::{Digest, Sha512};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::time::timeout;

use super::{TransferError, UploadSource};
use crate::error::RequestError;
use crate::limits::TRANSFER_STALL_TIMEOUT;

/// A SHA-512.
pub(crate) type Hash = [u8; CONTENT_HASH_LEN];

/// The token of an upload.
pub(crate) type Token = [u8; UPLOAD_TOKEN_LEN];

/// How a step on a stream ended without its result.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum StreamFailure {
    /// The connection is gone. The transfer goes on with the next one.
    Lost,
    /// The transfer is over.
    Failed(TransferError),
}

impl From<TransferError> for StreamFailure {
    fn from(error: TransferError) -> Self {
        Self::Failed(error)
    }
}

impl From<std::io::Error> for StreamFailure {
    fn from(error: std::io::Error) -> Self {
        Self::Failed(error.into())
    }
}

impl From<StreamError> for StreamFailure {
    fn from(error: StreamError) -> Self {
        match error {
            StreamError::Connection(_) => Self::Lost,
            StreamError::Reset(code) | StreamError::Stopped(code) => {
                Self::Failed(TransferError::Reset { code: Some(code) })
            }
            StreamError::TooLarge { .. } => Self::Failed(TransferError::Overrun),
            StreamError::ResetUnknown(_) | StreamError::StoppedUnknown(_) | StreamError::Closed => {
                Self::Failed(TransferError::Reset { code: None })
            }
        }
    }
}

/// Awaits one exchange with the server, which may not take longer than
/// [`TRANSFER_STALL_TIMEOUT`].
async fn moving<T, E: Into<StreamFailure>>(
    exchange: impl Future<Output = Result<T, E>>,
) -> Result<T, StreamFailure> {
    match timeout(TRANSFER_STALL_TIMEOUT, exchange).await {
        Ok(result) => result.map_err(Into::into),
        Err(_) => Err(StreamFailure::Failed(TransferError::TimedOut)),
    }
}

async fn open(
    connection: &Connection,
    stream_type: StreamType,
) -> Result<(SendStream, Replies), StreamFailure> {
    let opened = moving(async {
        connection
            .open_stream(stream_type)
            .await
            .map_err(|error| match error {
                OpenStreamError::Stream(error) => StreamFailure::from(error),
                OpenStreamError::NotAllowed(_) => StreamFailure::Failed(TransferError::Malformed),
            })
    })
    .await?;
    let (send, recv) = opened;
    Ok((
        send,
        Replies {
            stream: recv,
            buffer: BytesMut::new(),
        },
    ))
}

/// Writes the header of a transfer stream as one frame.
async fn write_header<H: Message>(send: &mut SendStream, header: &H) -> Result<(), StreamFailure> {
    let mut frame = BytesMut::new();
    FrameCodec::TRANSFER
        .encode(header, &mut frame)
        .map_err(|_| TransferError::Malformed)?;
    moving(send.write_all(&frame)).await
}

/// What the server writes on a transfer stream: frames first, then, on a
/// download, the bytes of the file.
struct Replies {
    stream: RecvStream,
    /// What was read and is not a whole frame yet, or bytes of the file
    /// that came in the same read as the frame before them. At most one
    /// frame and one read.
    buffer: BytesMut,
}

impl Replies {
    /// The next frame; `None` when the stream ended between two frames.
    async fn frame<M: Message + Default>(&mut self) -> Result<Option<M>, StreamFailure> {
        loop {
            match FrameCodec::TRANSFER.decode_message::<M>(&mut self.buffer) {
                Ok(Some(message)) => return Ok(Some(message)),
                Ok(None) => {}
                Err(_) => return Err(TransferError::Malformed.into()),
            }
            match moving(self.stream.read_chunk(MAX_TRANSFER_FRAME_LEN)).await? {
                Some(chunk) => self.buffer.extend_from_slice(&chunk),
                None if self.buffer.is_empty() => return Ok(None),
                None => return Err(TransferError::Malformed.into()),
            }
        }
    }

    /// The next bytes behind the frames, at most `max`; `None` at the end
    /// of the stream.
    async fn bytes(&mut self, max: usize) -> Result<Option<Bytes>, StreamFailure> {
        if !self.buffer.is_empty() {
            let len = self.buffer.len().min(max);
            return Ok(Some(self.buffer.split_to(len).freeze()));
        }
        moving(self.stream.read_chunk(max)).await
    }
}

/// The error a status of the server stands for.
fn refused(status: &v2::Status, kind: RequestKind) -> StreamFailure {
    let error = if status.code == StatusCode::Ok as i32 {
        TransferError::Malformed
    } else {
        TransferError::Refused(RequestError::from_status(status, kind.rate_class()))
    };
    StreamFailure::Failed(error)
}

// ---------------------------------------------------------------------
// Reading the source of an upload
// ---------------------------------------------------------------------

/// What a file is announced with.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Hashed {
    /// SHA-512 of the file.
    pub sha512: Hash,
    /// Its length in bytes.
    pub size: u64,
}

fn hash_file(path: &Path, cancelled: &AtomicBool) -> Result<Hashed, TransferError> {
    let mut file = std::fs::File::open(path)?;
    let mut buffer = vec![0; TRANSFER_CHUNK_LEN];
    let mut hasher = Sha512::new();
    let mut size = 0_u64;
    loop {
        if cancelled.load(Ordering::Relaxed) {
            return Err(TransferError::Disconnected);
        }
        let read = file.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
        size += read as u64;
    }
    Ok(Hashed {
        sha512: hasher.finalize().into(),
        size,
    })
}

/// Reads the source of an upload once, for its hash and its size, on the
/// blocking pool. `cancelled` ends the reading early.
pub(crate) async fn hash_source(
    source: UploadSource,
    cancelled: Arc<AtomicBool>,
) -> Result<Hashed, TransferError> {
    tokio::task::spawn_blocking(move || match source {
        UploadSource::Path(path) => hash_file(&path, &cancelled),
        UploadSource::Bytes(bytes) => Ok(Hashed {
            sha512: Sha512::digest(&bytes).into(),
            size: bytes.len() as u64,
        }),
    })
    .await
    // The runtime is shutting down.
    .unwrap_or(Err(TransferError::Disconnected))
}

/// The source of an upload, read in pieces.
enum Source {
    File {
        file: tokio::fs::File,
        buffer: Vec<u8>,
    },
    Bytes {
        bytes: Bytes,
        position: usize,
    },
}

impl Source {
    async fn open(source: &UploadSource) -> Result<Self, TransferError> {
        Ok(match source {
            UploadSource::Path(path) => Self::File {
                file: tokio::fs::File::open(path).await?,
                buffer: vec![0; TRANSFER_CHUNK_LEN],
            },
            UploadSource::Bytes(bytes) => Self::Bytes {
                bytes: bytes.clone(),
                position: 0,
            },
        })
    }

    /// The next piece, at most `max` bytes; empty at the end.
    async fn next(&mut self, max: usize) -> Result<&[u8], TransferError> {
        match self {
            Self::File { file, buffer } => {
                let max = max.min(buffer.len());
                let read = file.read(&mut buffer[..max]).await?;
                Ok(&buffer[..read])
            }
            Self::Bytes { bytes, position } => {
                let end = bytes.len().min(position.saturating_add(max));
                let piece = &bytes[*position..end];
                *position = end;
                Ok(piece)
            }
        }
    }
}

// ---------------------------------------------------------------------
// Upload
// ---------------------------------------------------------------------

/// Sends a file on an upload stream and returns the attachment the server
/// made of it.
///
/// The hash is computed again while the bytes are read: a file that no
/// longer is what was announced ends the upload before the server has to
/// find out. With `resume` the server says how much it holds; the bytes
/// before that are read and hashed, and not sent.
pub(crate) async fn upload(
    connection: Connection,
    source: UploadSource,
    token: Token,
    resume: bool,
    announced: Hashed,
    progress: Arc<AtomicU64>,
) -> Result<v2::Attachment, StreamFailure> {
    let (send, mut replies) = open(&connection, StreamType::Upload).await?;
    let mut send = Cancelling(send);
    let send = &mut send.0;
    let header = UploadHeader {
        token: Bytes::copy_from_slice(&token),
        resume,
    };
    write_header(send, &header).await?;

    let offset = if resume {
        match replies
            .frame::<UploadReply>()
            .await?
            .and_then(|reply| reply.kind)
        {
            Some(upload_reply::Kind::Accepted(accepted)) if accepted.offset <= announced.size => {
                accepted.offset
            }
            Some(upload_reply::Kind::Refused(status)) => {
                return Err(refused(&status, RequestKind::BeginUpload));
            }
            _ => return Err(TransferError::Malformed.into()),
        }
    } else {
        0
    };
    progress.store(offset, Ordering::Relaxed);

    let sent = send_source(send, &source, offset, announced, &progress).await;
    if let Err(failure) = sent {
        // The server stopped the stream: its reply says why.
        if let StreamFailure::Failed(TransferError::Reset { .. }) = &failure
            && let Ok(Some(reply)) = replies.frame::<UploadReply>().await
            && let Some(upload_reply::Kind::Refused(status)) = reply.kind
        {
            return Err(refused(&status, RequestKind::BeginUpload));
        }
        return Err(failure);
    }
    send.finish().map_err(StreamFailure::from)?;

    loop {
        match replies
            .frame::<UploadReply>()
            .await?
            .and_then(|reply| reply.kind)
        {
            Some(upload_reply::Kind::Accepted(_)) => {}
            Some(upload_reply::Kind::Completed(completed)) => {
                return completed
                    .attachment
                    .ok_or_else(|| TransferError::Malformed.into());
            }
            Some(upload_reply::Kind::Refused(status)) => {
                return Err(refused(&status, RequestKind::BeginUpload));
            }
            None => return Err(TransferError::Malformed.into()),
        }
    }
}

/// The sending half of an upload stream, which says `CANCELLED` when it is
/// dropped, also after its last byte: an upload that is given up while the
/// server still checks it is not left behind as a finished one. Resetting
/// a stream the server has taken whole changes nothing.
struct Cancelling(SendStream);

impl Drop for Cancelling {
    fn drop(&mut self) {
        self.0.reset(StreamResetCode::Cancelled);
    }
}

/// Reads the source from its first byte to its last, hashing all of it and
/// writing what lies at or behind `offset`.
async fn send_source(
    send: &mut SendStream,
    source: &UploadSource,
    offset: u64,
    announced: Hashed,
    progress: &AtomicU64,
) -> Result<(), StreamFailure> {
    let mut reader = Source::open(source).await?;
    let mut hasher = Sha512::new();
    let mut position = 0_u64;
    while position < announced.size {
        let left = announced.size - position;
        let max =
            usize::try_from(left).map_or(TRANSFER_CHUNK_LEN, |left| left.min(TRANSFER_CHUNK_LEN));
        let piece = reader.next(max).await?;
        if piece.is_empty() {
            // The file is shorter than it was.
            return Err(TransferError::SourceChanged.into());
        }
        hasher.update(piece);
        let end = position + piece.len() as u64;
        if end > offset {
            // The part of the piece the server does not hold yet.
            let skip = usize::try_from(offset.saturating_sub(position)).unwrap_or(0);
            moving(send.write_all(&piece[skip..])).await?;
            progress.store(end, Ordering::Relaxed);
        }
        position = end;
    }
    let longer = !reader.next(1).await?.is_empty();
    let hash: Hash = hasher.finalize().into();
    if longer || hash != announced.sha512 {
        return Err(TransferError::SourceChanged.into());
    }
    Ok(())
}

/// Tells the server that an upload it holds a token for is not coming: a
/// stream that names the token and is reset with `CANCELLED`.
pub(crate) async fn cancel_upload(connection: Connection, token: Token) {
    let Ok((mut send, _replies)) = open(&connection, StreamType::Upload).await else {
        return;
    };
    let header = UploadHeader {
        token: Bytes::copy_from_slice(&token),
        resume: true,
    };
    if write_header(&mut send, &header).await.is_ok() {
        send.reset(StreamResetCode::Cancelled);
    }
}

/// Sends the user's profile picture on a picture upload stream
/// (`docs/architecture/13-profiles-access-and-hardware-keys.md`
/// section 3.2).
pub(crate) async fn upload_picture(
    connection: Connection,
    sha512: Hash,
    format: PictureFormat,
    bytes: Bytes,
) -> Result<(), StreamFailure> {
    let (mut send, mut replies) = open(&connection, StreamType::PictureUpload).await?;
    let header = PictureUploadHeader {
        sha512: Bytes::copy_from_slice(&sha512),
        format: format as i32,
        size: u32::try_from(bytes.len()).map_err(|_| TransferError::Malformed)?,
        preview_track_id: 0,
    };
    write_header(&mut send, &header).await?;
    moving(send.write_chunk(bytes)).await?;
    send.finish().map_err(StreamFailure::from)?;
    loop {
        match replies
            .frame::<UploadReply>()
            .await?
            .and_then(|reply| reply.kind)
        {
            Some(upload_reply::Kind::Accepted(_)) => {}
            Some(upload_reply::Kind::Completed(_)) => return Ok(()),
            Some(upload_reply::Kind::Refused(status)) => {
                return Err(refused(&status, RequestKind::UpdateProfile));
            }
            None => return Err(TransferError::Malformed.into()),
        }
    }
}

/// Sends a preview picture of a share of the user: a picture upload
/// stream whose header names the track
/// (`docs/architecture/03-protocol-v2.md` section 6.6). The server keeps
/// it in memory for the members who do not watch the stream.
pub(crate) async fn upload_preview(
    connection: Connection,
    track_id: u32,
    png: Bytes,
) -> Result<(), StreamFailure> {
    let size = u32::try_from(png.len()).map_err(|_| TransferError::Malformed)?;
    let (mut send, mut replies) = open(&connection, StreamType::PictureUpload).await?;
    write_header(&mut send, &transfer::preview_header(track_id, size)).await?;
    moving(send.write_chunk(png)).await?;
    send.finish().map_err(StreamFailure::from)?;
    loop {
        match replies
            .frame::<UploadReply>()
            .await?
            .and_then(|reply| reply.kind)
        {
            Some(upload_reply::Kind::Accepted(_)) => {}
            Some(upload_reply::Kind::Completed(_)) => return Ok(()),
            Some(upload_reply::Kind::Refused(status)) => {
                return Err(refused(&status, RequestKind::PublishTrack));
            }
            None => return Err(TransferError::Malformed.into()),
        }
    }
}

// ---------------------------------------------------------------------
// Download
// ---------------------------------------------------------------------

/// Where a download is written until it is whole: the path of the caller
/// with `.part` appended.
pub(crate) fn part_path(path: &Path) -> PathBuf {
    let mut name = OsString::from(path.as_os_str());
    name.push(".part");
    PathBuf::from(name)
}

/// What a download is of.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Wanted {
    /// The attachment.
    pub attachment_id: u64,
    /// Its length in bytes, as the attachment record says.
    pub size: u64,
    /// Its SHA-512, as the attachment record says.
    pub sha512: Hash,
    /// Where the caller wants the file.
    pub path: PathBuf,
}

/// Opens the partial file of a download and reads what it holds, to
/// continue behind it. A partial file that is longer than the attachment
/// starts over.
async fn open_partial(
    part: &Path,
    size: u64,
) -> Result<(tokio::fs::File, Sha512, u64), TransferError> {
    let mut file = tokio::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(part)
        .await?;
    let mut hasher = Sha512::new();
    if file.metadata().await?.len() > size {
        file.set_len(0).await?;
        return Ok((file, hasher, 0));
    }
    let mut buffer = vec![0; TRANSFER_CHUNK_LEN];
    let mut held = 0_u64;
    loop {
        let read = file.read(&mut buffer).await?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
        held += read as u64;
    }
    Ok((file, hasher, held))
}

/// Fetches an attachment to the path of the caller.
///
/// The bytes are written to the partial file as they arrive and hashed on
/// the way. Only a file that is whole and has the hash of its attachment
/// gets the caller's path. A server that sends other bytes, or more than
/// it announced, leaves no file behind; a connection that is lost leaves
/// the partial file for the next attempt.
pub(crate) async fn download(
    connection: Connection,
    wanted: Wanted,
    progress: Arc<AtomicU64>,
) -> Result<(), StreamFailure> {
    let part = part_path(&wanted.path);
    let (mut file, mut hasher, offset) = open_partial(&part, wanted.size).await?;
    progress.store(offset, Ordering::Relaxed);

    if offset < wanted.size {
        let fetched = fetch(
            &connection,
            &wanted,
            offset,
            Sink::File(&mut file),
            &mut hasher,
            &progress,
        )
        .await;
        if let Err(failure) = fetched {
            drop(file);
            // What a server broke is not worth keeping. What a lost
            // connection or a stream that ended early left is.
            let keep = matches!(
                failure,
                StreamFailure::Lost
                    | StreamFailure::Failed(
                        TransferError::Truncated
                            | TransferError::TimedOut
                            | TransferError::Reset { .. }
                    )
            );
            if !keep {
                let _ = tokio::fs::remove_file(&part).await;
            }
            return Err(failure);
        }
    }

    file.flush().await?;
    drop(file);
    let hash: Hash = hasher.finalize().into();
    if hash != wanted.sha512 {
        let _ = tokio::fs::remove_file(&part).await;
        return Err(TransferError::HashMismatch.into());
    }
    #[cfg(windows)]
    mark_as_downloaded(&part).await;
    tokio::fs::rename(&part, &wanted.path).await?;
    Ok(())
}

/// Writes the mark that says a file came from the internet, which Windows
/// asks for before it opens a program or a document: the stream
/// `Zone.Identifier` of the file. It is written before the file has its
/// name, so that the file is never there without it. It does not say which
/// server the file is from: whoever gets the file next would read that.
///
/// A file system without streams (a memory stick) takes no mark. That is
/// no reason to lose the download.
#[cfg(windows)]
async fn mark_as_downloaded(path: &Path) {
    let mut stream = OsString::from(path.as_os_str());
    stream.push(":Zone.Identifier");
    if let Err(error) = tokio::fs::write(&stream, "[ZoneTransfer]\r\nZoneId=3\r\n").await {
        tracing::debug!(%error, "a download could not be marked as one");
    }
}

/// Where the bytes of a download go as they arrive.
enum Sink<'a> {
    /// The partial file of a download to a path.
    File(&'a mut tokio::fs::File),
    /// Memory: an attachment that is shown in place. The caller has
    /// checked that the file is short enough to be held whole.
    Memory(&'a mut Vec<u8>),
}

impl Sink<'_> {
    async fn write(&mut self, chunk: &[u8]) -> Result<(), StreamFailure> {
        match self {
            Self::File(file) => file.write_all(chunk).await?,
            Self::Memory(held) => held.extend_from_slice(chunk),
        }
        Ok(())
    }
}

/// What is fetched into memory.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct WantedInline {
    /// The attachment.
    pub attachment_id: u64,
    /// Its length in bytes, as the attachment record says: at most
    /// [`MAX_INLINE_LEN`](crate::limits::MAX_INLINE_LEN).
    pub size: u64,
    /// Its SHA-512, as the attachment record says.
    pub sha512: Hash,
}

/// Fetches an attachment into memory, whole; `received` counts its bytes.
///
/// The checks are those of a download to a path: the server must announce
/// the size and the hash of the attachment record, send exactly that many
/// bytes, and the bytes must have that hash. No more than the announced
/// size is ever held, and nothing is handed out that does not pass.
pub(crate) async fn fetch_inline(
    connection: Connection,
    wanted: WantedInline,
    received: &AtomicU64,
) -> Result<Bytes, StreamFailure> {
    let len = usize::try_from(wanted.size).map_err(|_| TransferError::Malformed)?;
    let mut held = Vec::with_capacity(len);
    let mut hasher = Sha512::new();
    let target = Wanted {
        attachment_id: wanted.attachment_id,
        size: wanted.size,
        sha512: wanted.sha512,
        // No file is written: the path names nothing.
        path: PathBuf::new(),
    };
    fetch(
        &connection,
        &target,
        0,
        Sink::Memory(&mut held),
        &mut hasher,
        received,
    )
    .await?;
    let hash: Hash = hasher.finalize().into();
    if hash != wanted.sha512 {
        return Err(TransferError::HashMismatch.into());
    }
    Ok(Bytes::from(held))
}

/// Asks for the bytes of an attachment from `offset` on and writes them.
async fn fetch(
    connection: &Connection,
    wanted: &Wanted,
    offset: u64,
    mut sink: Sink<'_>,
    hasher: &mut Sha512,
    progress: &AtomicU64,
) -> Result<(), StreamFailure> {
    let (mut send, mut replies) = open(connection, StreamType::Download).await?;
    let header = DownloadHeader {
        attachment_id: wanted.attachment_id,
        offset,
    };
    write_header(&mut send, &header).await?;
    send.finish().map_err(StreamFailure::from)?;

    match replies
        .frame::<DownloadReply>()
        .await?
        .and_then(|reply| reply.kind)
    {
        // The file the server sends is the one of the attachment record,
        // from where it was asked to start.
        Some(download_reply::Kind::Accepted(accepted))
            if accepted.size == wanted.size
                && accepted.offset == offset
                && accepted.sha512.as_ref() == wanted.sha512.as_slice() => {}
        Some(download_reply::Kind::Accepted(_)) | None => {
            return Err(TransferError::Malformed.into());
        }
        Some(download_reply::Kind::Refused(status)) => {
            return Err(refused(&status, RequestKind::FetchHistory));
        }
    }

    let mut counted =
        TransferProgress::new(wanted.size, offset).map_err(|_| TransferError::Malformed)?;
    while !counted.is_complete() {
        // Never more than what is left: what follows the file is looked
        // at below.
        let Some(chunk) = replies.bytes(counted.next_chunk_len()).await? else {
            return Err(TransferError::Truncated.into());
        };
        counted
            .advance(chunk.len())
            .map_err(|_| TransferError::Overrun)?;
        hasher.update(&chunk);
        sink.write(&chunk).await?;
        progress.store(counted.transferred(), Ordering::Relaxed);
    }
    // The stream carries exactly the bytes announced: one more is refused
    // as it arrives.
    if replies.bytes(1).await?.is_some() {
        replies.stream.stop(StreamResetCode::TooLarge);
        return Err(TransferError::Overrun.into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_partial_file_is_the_path_with_part_appended() {
        assert_eq!(
            part_path(Path::new("dir/report.pdf")),
            PathBuf::from("dir/report.pdf.part")
        );
        assert_eq!(part_path(Path::new("noext")), PathBuf::from("noext.part"));
    }

    #[tokio::test]
    async fn bytes_are_hashed_with_their_length() {
        let bytes = Bytes::from_static(b"abc");
        let hashed = hash_source(UploadSource::Bytes(bytes), Arc::default())
            .await
            .unwrap();
        assert_eq!(hashed.size, 3);
        // The first bytes of SHA-512("abc").
        assert_eq!(hashed.sha512[..4], [0xdd, 0xaf, 0x35, 0xa1]);
    }

    #[tokio::test]
    async fn a_file_that_is_not_there_is_an_error_of_the_file() {
        let missing = UploadSource::Path(PathBuf::from("this/file/does/not/exist"));
        assert_eq!(
            hash_source(missing, Arc::default()).await,
            Err(TransferError::Io(std::io::ErrorKind::NotFound))
        );
    }

    #[tokio::test]
    async fn a_source_is_read_in_pieces() {
        let source = UploadSource::Bytes(Bytes::from_static(b"hello world"));
        let mut reader = Source::open(&source).await.unwrap();
        assert_eq!(reader.next(5).await.unwrap(), b"hello");
        assert_eq!(reader.next(100).await.unwrap(), b" world");
        assert!(reader.next(100).await.unwrap().is_empty());
    }

    #[test]
    fn a_status_becomes_the_typed_refusal() {
        let status = v2::Status {
            code: StatusCode::LimitExceeded as i32,
            message: "quota".to_owned(),
            ..v2::Status::default()
        };
        assert_eq!(
            refused(&status, RequestKind::BeginUpload),
            StreamFailure::Failed(TransferError::Refused(RequestError::LimitExceeded {
                message: "quota".to_owned()
            }))
        );
        // A refusal that says OK is not one.
        assert_eq!(
            refused(&v2::Status::default(), RequestKind::BeginUpload),
            StreamFailure::Failed(TransferError::Malformed)
        );
    }
}
