//! Attachments on disk and the transfer streams
//! (`docs/rust-rewrite/03-protocol-v2.md` section 7,
//! `docs/rust-rewrite/06-server-design.md` section 7).
//!
//! # Layout
//!
//! `files/<xx>/<id>` holds a finished attachment, where `<id>` is the
//! attachment id in 16 hexadecimal digits and `<xx>` its last two; an
//! upload under way is `tmp/<id>.part`, `tmp/` next to `files/` (section
//! 7.3). Nothing a client sends
//! becomes part of a path: the names are the world's ids.
//!
//! # Uploads
//!
//! The stream names an upload token; the world says which upload it is,
//! with its exact size and SHA-512. The bytes go to the part file as they
//! arrive, one chunk of [`TRANSFER_CHUNK_LEN`] at a time, and into the hash;
//! one byte more than announced refuses the upload at once. A resumed
//! upload hashes what the part file holds first, then continues from its
//! end. When every byte is there and the client finished, the hash is
//! compared, the media type is sniffed from the first bytes, and the part
//! file becomes the attachment. A wrong hash or a short stream is refused
//! and the upload cancelled; a stream that breaks or idles leaves the part
//! file for a resume.
//!
//! # Pictures
//!
//! A profile picture is at most [`MAX_PICTURE_LEN`] bytes and is held in
//! memory. Its format and dimensions are read from the image header (the
//! PNG `IHDR` chunk, the JPEG start-of-frame marker) without decoding the
//! image: 256 by 256 pixels of the announced format. The world checks the
//! hash and stores it.
//!
//! # Previews of video tracks
//!
//! The same stream carries the preview picture of a video track
//! (`PictureUploadHeader.preview_track_id`,
//! `docs/rust-rewrite/03-protocol-v2.md` section 6.6): a PNG of at most
//! [`MAX_TRACK_PREVIEW_LEN`] bytes, held in memory. The world is asked
//! before a byte is read whether the session publishes the track and may
//! send a preview of it now; the bytes are read up to the announced size
//! and handed to the world, which reads the header of the PNG and keeps
//! them with the track. Nothing is decoded and nothing touches the disk.

use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::Ordering;

use parties_proto::bytes::{Bytes, BytesMut};
use parties_proto::codes::StreamResetCode;
use parties_proto::frame::{FrameCodec, peek_frame};
use parties_proto::ids::{AttachmentId, SessionId, TrackId};
use parties_proto::limits::{
    CONTENT_HASH_LEN, MAX_PICTURE_LEN, MAX_TRACK_PREVIEW_LEN, MAX_TRANSFER_FRAME_LEN,
    PICTURE_SIDE_PIXELS, TRANSFER_CHUNK_LEN,
};
use parties_proto::prost::Message;
use parties_proto::transfer::{self, TransferProgress};
use parties_proto::v2::{self, PictureFormat};
use parties_transport::{FrameWriter, RecvStream, SendStream, StreamError};
use sha2::{Digest, Sha512};
use tokio::io::{AsyncReadExt, AsyncSeekExt, AsyncWriteExt};
use tokio::sync::oneshot;

use crate::model::{PictureHash, PictureType};
use crate::world::{HostError, UploadTicket};

use super::Shared;
use super::limits::{STREAM_HEADER_TIMEOUT, TRANSFER_IDLE_TIMEOUT};
use super::world_task::Command;

/// The attachments of a server on disk. See the
/// [module documentation](self).
#[derive(Debug)]
pub struct FileStore {
    root: PathBuf,
    tmp: PathBuf,
}

impl FileStore {
    /// The store under `root`, with uploads under way in `tmp`; both are
    /// made if they do not exist. `tmp` must be on the same volume as
    /// `root`: a finished upload is renamed into place.
    ///
    /// # Errors
    ///
    /// When the directories cannot be made.
    pub fn open(root: &Path, tmp: &Path) -> io::Result<Self> {
        std::fs::create_dir_all(root)?;
        std::fs::create_dir_all(tmp)?;
        Ok(Self {
            root: root.to_path_buf(),
            tmp: tmp.to_path_buf(),
        })
    }

    /// Where a finished attachment is.
    #[must_use]
    pub fn path(&self, attachment: AttachmentId) -> PathBuf {
        self.root.join(attachment_file(attachment))
    }

    /// Where an upload under way is.
    #[must_use]
    pub fn part_path(&self, attachment: AttachmentId) -> PathBuf {
        self.tmp.join(format!("{:016x}.part", attachment.0))
    }

    /// Removes an attachment and its part file, if they exist.
    pub fn remove(&self, attachment: AttachmentId) {
        for path in [self.path(attachment), self.part_path(attachment)] {
            match std::fs::remove_file(&path) {
                Ok(()) => {}
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                Err(error) => {
                    tracing::warn!(%error, attachment = attachment.0, "a file cannot be removed")
                }
            }
        }
    }
}

/// Where the file of an attachment is inside `files/`: `<xx>/<id>`, the id
/// in sixteen hexadecimal digits under a directory named by its last two.
/// The low digits of an id spread evenly, so `files/` holds at most 256
/// directories.
#[must_use]
pub fn attachment_file(attachment: AttachmentId) -> PathBuf {
    let name = format!("{:016x}", attachment.0);
    let prefix = name.get(14..).unwrap_or("00").to_owned();
    Path::new(&prefix).join(name)
}

/// Where the file of an attachment is inside the data directory:
/// `files/` and [`attachment_file`]. This is the layout the 1.x importer
/// writes (`Options::file_path` of [`crate::import_v1`]).
#[must_use]
pub fn attachment_path_in_data_dir(attachment: AttachmentId) -> PathBuf {
    Path::new("files").join(attachment_file(attachment))
}

/// How many first bytes of a file [`sniff_media_type`] looks at.
pub const SNIFF_LEN: usize = 16;

/// The media type of a file, from its first bytes. Only formats that say
/// what they are in their first [`SNIFF_LEN`] bytes are named; anything
/// else is `application/octet-stream`.
#[must_use]
pub fn sniff_media_type(head: &[u8]) -> &'static str {
    const SIGNATURES: &[(&[u8], &str)] = &[
        (b"\x89PNG\r\n\x1a\n", "image/png"),
        (b"\xff\xd8\xff", "image/jpeg"),
        (b"GIF87a", "image/gif"),
        (b"GIF89a", "image/gif"),
        (b"%PDF-", "application/pdf"),
        (b"PK\x03\x04", "application/zip"),
        (b"\x1a\x45\xdf\xa3", "video/webm"),
        (b"OggS", "audio/ogg"),
        (b"fLaC", "audio/flac"),
        (b"ID3", "audio/mpeg"),
        (b"\x1f\x8b", "application/gzip"),
        (b"7z\xbc\xaf\x27\x1c", "application/x-7z-compressed"),
    ];
    for (signature, media_type) in SIGNATURES {
        if head.starts_with(signature) {
            return media_type;
        }
    }
    if head.len() >= 12 && head.starts_with(b"RIFF") {
        match head.get(8..12) {
            Some(b"WEBP") => return "image/webp",
            Some(b"WAVE") => return "audio/wav",
            _ => {}
        }
    }
    if head.get(4..8) == Some(b"ftyp") {
        return "video/mp4";
    }
    "application/octet-stream"
}

/// Why a picture is refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PictureError {
    /// The bytes are not an image of the announced format.
    WrongFormat,
    /// The image is not 256 by 256 pixels.
    WrongSize,
}

/// Checks that `data` is an image of `format` of a profile picture's
/// dimensions, from its header alone.
///
/// # Errors
///
/// A [`PictureError`].
pub fn check_picture(format: PictureFormat, data: &[u8]) -> Result<PictureType, PictureError> {
    let (kind, dimensions) = match format {
        PictureFormat::Png => (PictureType::Png, png_dimensions(data)),
        PictureFormat::Jpeg => (PictureType::Jpeg, jpeg_dimensions(data)),
        _ => return Err(PictureError::WrongFormat),
    };
    let (width, height) = dimensions.ok_or(PictureError::WrongFormat)?;
    if width != PICTURE_SIDE_PIXELS || height != PICTURE_SIDE_PIXELS {
        return Err(PictureError::WrongSize);
    }
    Ok(kind)
}

fn be32(bytes: &[u8], at: usize) -> Option<u32> {
    let slice = bytes.get(at..at.checked_add(4)?)?;
    Some(u32::from_be_bytes(slice.try_into().ok()?))
}

fn be16(bytes: &[u8], at: usize) -> Option<u16> {
    let slice = bytes.get(at..at.checked_add(2)?)?;
    Some(u16::from_be_bytes(slice.try_into().ok()?))
}

/// The dimensions in a PNG's `IHDR`, which must be its first chunk.
fn png_dimensions(data: &[u8]) -> Option<(u32, u32)> {
    if !data.starts_with(b"\x89PNG\r\n\x1a\n") || data.get(12..16) != Some(b"IHDR") {
        return None;
    }
    Some((be32(data, 16)?, be32(data, 20)?))
}

/// The dimensions in a JPEG's first start-of-frame marker. Walks the
/// markers by their lengths; never reads past the data.
fn jpeg_dimensions(data: &[u8]) -> Option<(u32, u32)> {
    if !data.starts_with(b"\xff\xd8") {
        return None;
    }
    let mut at = 2_usize;
    loop {
        if *data.get(at)? != 0xff {
            return None;
        }
        let marker = *data.get(at + 1)?;
        match marker {
            // Fill bytes.
            0xff => {
                at += 1;
                continue;
            }
            // Markers without a length.
            0x01 | 0xd0..=0xd7 => {
                at += 2;
                continue;
            }
            // End of image, or start of scan before any frame header.
            0xd9 | 0xda => return None,
            _ => {}
        }
        let len = usize::from(be16(data, at + 2)?);
        let is_frame = matches!(marker, 0xc0..=0xcf) && !matches!(marker, 0xc4 | 0xc8 | 0xcc);
        if is_frame {
            let height = be16(data, at + 5)?;
            let width = be16(data, at + 7)?;
            return Some((u32::from(width), u32::from(height)));
        }
        at = at.checked_add(2)?.checked_add(len)?;
    }
}

/// Reads exactly one frame from `recv`, and not one byte more: the bytes of
/// a file follow the header of a transfer stream unframed.
async fn read_header<M: Message + Default>(recv: &mut RecvStream) -> Result<M, StreamResetCode> {
    let mut buffer = BytesMut::new();
    loop {
        let wanted = match peek_frame(&buffer, MAX_TRANSFER_FRAME_LEN) {
            Ok(Some(_)) => break,
            // The length prefix is incomplete: one byte at a time.
            Ok(None) if buffer.len() < 8 && peek_len(&buffer).is_none() => 1,
            Ok(None) => {
                let (prefix, len) = peek_len(&buffer).ok_or(StreamResetCode::Malformed)?;
                (prefix + len).saturating_sub(buffer.len()).max(1)
            }
            Err(_) => return Err(StreamResetCode::TooLarge),
        };
        match recv.read_chunk(wanted).await {
            Ok(Some(chunk)) => buffer.extend_from_slice(&chunk),
            Ok(None) | Err(_) => return Err(StreamResetCode::Malformed),
        }
    }
    FrameCodec::TRANSFER
        .decode_message::<M>(&mut buffer)
        .ok()
        .flatten()
        .ok_or(StreamResetCode::Malformed)
}

/// The length prefix of a frame: its own length and the message length.
fn peek_len(buffer: &[u8]) -> Option<(usize, usize)> {
    let (len, prefix) = parties_proto::varint::VarInt::decode(buffer).ok()?;
    Some((prefix, usize::try_from(len.get()).ok()?))
}

fn refused(code: v2::StatusCode, message: &str) -> v2::Status {
    v2::Status {
        code: code.into(),
        message: message.to_owned(),
        ..v2::Status::default()
    }
}

/// How an upload stream ended.
enum UploadEnd {
    /// Every byte arrived and checked.
    Complete,
    /// Refused: the reply says why, the upload is cancelled.
    Refused(v2::Status, StreamResetCode),
    /// Broken off: the upload can be resumed.
    Interrupted,
    /// Cancelled by the client or the world.
    Cancelled,
}

/// One transfer stream.
pub(super) struct Transfer {
    pub shared: Arc<Shared>,
    pub session: SessionId,
    pub send: SendStream,
    pub recv: RecvStream,
}

async fn ask<T>(shared: &Shared, command: impl FnOnce(oneshot::Sender<T>) -> Command) -> Option<T> {
    let (reply, answer) = oneshot::channel();
    shared.world.send(command(reply)).await.ok()?;
    answer.await.ok()
}

/// Writes a reply frame, finishes the server's side and stops the client's
/// with `code`.
async fn answer<M: Message>(
    writer: &mut FrameWriter<M>,
    recv: &mut RecvStream,
    reply: &M,
    code: StreamResetCode,
) {
    if writer.send(reply).await.is_ok() {
        let stream = writer.stream_mut();
        if stream.finish().is_ok() {
            let _ = tokio::time::timeout(TRANSFER_IDLE_TIMEOUT, stream.acknowledged()).await;
        }
    }
    recv.stop(code);
}

fn upload_refused(status: v2::Status) -> v2::UploadReply {
    v2::UploadReply {
        kind: Some(v2::upload_reply::Kind::Refused(status)),
    }
}

fn download_refused(status: v2::Status) -> v2::DownloadReply {
    v2::DownloadReply {
        kind: Some(v2::download_reply::Kind::Refused(status)),
    }
}

impl Transfer {
    /// Reads the header of the stream within its deadline, or resets it.
    async fn header<M: Message + Default>(&mut self) -> Option<M> {
        let code =
            match tokio::time::timeout(STREAM_HEADER_TIMEOUT, read_header::<M>(&mut self.recv))
                .await
            {
                Ok(Ok(header)) => return Some(header),
                Ok(Err(code)) => code,
                Err(_) => StreamResetCode::Cancelled,
            };
        self.shared
            .counters
            .transfers_refused
            .fetch_add(1, Ordering::Relaxed);
        self.send.reset(code);
        self.recv.stop(code);
        None
    }

    /// An upload stream (`0x02`).
    pub async fn upload(mut self) {
        let Some(header) = self.header::<v2::UploadHeader>().await else {
            return;
        };
        let Self {
            shared,
            session,
            send,
            mut recv,
        } = self;
        let refusals = &shared.counters.transfers_refused;
        let mut writer = FrameWriter::<v2::UploadReply>::new(send, FrameCodec::TRANSFER);
        let Ok(token) = transfer::upload_token(&header) else {
            refusals.fetch_add(1, Ordering::Relaxed);
            let reply = upload_refused(refused(v2::StatusCode::Invalid, "malformed upload token"));
            return answer(&mut writer, &mut recv, &reply, StreamResetCode::NotAllowed).await;
        };
        let ticket = ask(&shared, |reply| Command::UploadTicket {
            session,
            token,
            reply,
        })
        .await;
        let ticket = match ticket {
            Some(Ok(ticket)) => ticket,
            Some(Err(status)) => {
                refusals.fetch_add(1, Ordering::Relaxed);
                let reply = upload_refused(status);
                return answer(&mut writer, &mut recv, &reply, StreamResetCode::NotAllowed).await;
            }
            None => return,
        };
        let attachment = ticket.attachment;
        let Some(cancel) = shared.start_upload(attachment) else {
            refusals.fetch_add(1, Ordering::Relaxed);
            let reply = upload_refused(refused(
                v2::StatusCode::Conflict,
                "another stream carries this upload",
            ));
            return answer(&mut writer, &mut recv, &reply, StreamResetCode::NotAllowed).await;
        };
        let end = tokio::select! {
            end = receive(&shared, &ticket, header.resume, &mut writer, &mut recv) => end,
            () = cancel.notified() => UploadEnd::Cancelled,
        };
        shared.end_upload(attachment);
        match end {
            UploadEnd::Complete => complete(&shared, attachment, &mut writer, &mut recv).await,
            UploadEnd::Refused(status, code) => {
                refusals.fetch_add(1, Ordering::Relaxed);
                let _ = shared
                    .world
                    .send(Command::UploadCancelled { attachment })
                    .await;
                answer(&mut writer, &mut recv, &upload_refused(status), code).await;
            }
            UploadEnd::Interrupted => {
                let _ = shared
                    .world
                    .send(Command::UploadInterrupted { attachment })
                    .await;
                writer.stream_mut().reset(StreamResetCode::Cancelled);
                recv.stop(StreamResetCode::Cancelled);
            }
            UploadEnd::Cancelled => {
                let _ = shared
                    .world
                    .send(Command::UploadCancelled { attachment })
                    .await;
                writer.stream_mut().reset(StreamResetCode::Cancelled);
                recv.stop(StreamResetCode::Cancelled);
            }
        }
    }

    /// A download stream (`0x03`).
    pub async fn download(mut self) {
        let Some(header) = self.header::<v2::DownloadHeader>().await else {
            return;
        };
        let Self {
            shared,
            session,
            send,
            mut recv,
        } = self;
        let refusals = &shared.counters.transfers_refused;
        let mut writer = FrameWriter::<v2::DownloadReply>::new(send, FrameCodec::TRANSFER);
        let attachment = AttachmentId(header.attachment_id);
        let ticket = ask(&shared, |reply| Command::DownloadTicket {
            session,
            attachment,
            reply,
        })
        .await;
        let ticket = match ticket {
            Some(Ok(ticket)) => ticket,
            Some(Err(status)) => {
                refusals.fetch_add(1, Ordering::Relaxed);
                let reply = download_refused(status);
                return answer(&mut writer, &mut recv, &reply, StreamResetCode::NotAllowed).await;
            }
            None => return,
        };
        let Ok(mut progress) = TransferProgress::new(ticket.size, header.offset) else {
            refusals.fetch_add(1, Ordering::Relaxed);
            let reply = download_refused(refused(
                v2::StatusCode::Invalid,
                "the offset is beyond the end",
            ));
            return answer(&mut writer, &mut recv, &reply, StreamResetCode::NotAllowed).await;
        };
        let opened = tokio::fs::File::open(shared.files.path(attachment)).await;
        let mut file = match opened {
            Ok(file) => file,
            Err(_) => {
                tracing::error!(
                    attachment = attachment.0,
                    "an attachment is missing from the file store"
                );
                let reply =
                    download_refused(refused(v2::StatusCode::Internal, "the file is missing"));
                return answer(&mut writer, &mut recv, &reply, StreamResetCode::NotAllowed).await;
            }
        };
        if file.seek(io::SeekFrom::Start(header.offset)).await.is_err() {
            writer.stream_mut().reset(StreamResetCode::Cancelled);
            return;
        }
        let accepted = v2::DownloadReply {
            kind: Some(v2::download_reply::Kind::Accepted(v2::DownloadAccepted {
                size: ticket.size,
                offset: header.offset,
                sha512: Bytes::copy_from_slice(&ticket.sha512),
            })),
        };
        if writer.send(&accepted).await.is_err() {
            return;
        }
        let send = writer.stream_mut();
        let mut buffer = vec![0_u8; TRANSFER_CHUNK_LEN];
        while !progress.is_complete() {
            let want = progress.next_chunk_len().min(buffer.len());
            let Some(slice) = buffer.get_mut(..want) else {
                return send.reset(StreamResetCode::Cancelled);
            };
            let read = match file.read(slice).await {
                Ok(0) | Err(_) => {
                    tracing::error!(
                        attachment = attachment.0,
                        "an attachment is shorter than its record"
                    );
                    return send.reset(StreamResetCode::Cancelled);
                }
                Ok(read) => read,
            };
            let chunk = Bytes::copy_from_slice(slice.get(..read).unwrap_or_default());
            let written =
                tokio::time::timeout(TRANSFER_IDLE_TIMEOUT, send.write_chunk(chunk)).await;
            if !matches!(written, Ok(Ok(()))) {
                return send.reset(StreamResetCode::Cancelled);
            }
            if progress.advance(read).is_err() {
                return send.reset(StreamResetCode::Cancelled);
            }
        }
        if send.finish().is_ok() {
            let _ = tokio::time::timeout(TRANSFER_IDLE_TIMEOUT, send.acknowledged()).await;
        }
        recv.stop(StreamResetCode::Cancelled);
    }

    /// A profile picture upload stream (`0x04`).
    pub async fn picture(mut self) {
        let Some(header) = self.header::<v2::PictureUploadHeader>().await else {
            return;
        };
        let Self {
            shared,
            session,
            send,
            mut recv,
        } = self;
        let refusals = &shared.counters.transfers_refused;
        let mut writer = FrameWriter::<v2::UploadReply>::new(send, FrameCodec::TRANSFER);
        if transfer::is_preview(&header) {
            return preview(&shared, session, &header, &mut writer, &mut recv).await;
        }
        let format = match transfer::check_picture_header(&header) {
            Ok(format) => format,
            Err(error) => {
                refusals.fetch_add(1, Ordering::Relaxed);
                let reply = upload_refused(refused(
                    error.status_code(),
                    "the picture header is not acceptable",
                ));
                return answer(&mut writer, &mut recv, &reply, error.reset_code()).await;
            }
        };
        let Ok(hash) = <[u8; CONTENT_HASH_LEN]>::try_from(&header.sha512[..]) else {
            writer.stream_mut().reset(StreamResetCode::Malformed);
            recv.stop(StreamResetCode::Malformed);
            return;
        };
        let hash = PictureHash(hash);
        let wanted = ask(&shared, |reply| Command::PictureWanted { session, reply })
            .await
            .flatten();
        if wanted != Some(hash) {
            refusals.fetch_add(1, Ordering::Relaxed);
            let reply = upload_refused(refused(
                v2::StatusCode::FailedPrecondition,
                "this picture was not asked for",
            ));
            return answer(&mut writer, &mut recv, &reply, StreamResetCode::NotAllowed).await;
        }
        // `check_picture_header` bounded the size by MAX_PICTURE_LEN.
        let size = usize::try_from(header.size).unwrap_or(MAX_PICTURE_LEN);
        let mut data = BytesMut::with_capacity(size);
        let read = loop {
            let want = size.saturating_sub(data.len()).saturating_add(1);
            match tokio::time::timeout(TRANSFER_IDLE_TIMEOUT, recv.read_chunk(want)).await {
                Ok(Ok(Some(chunk))) if data.len() + chunk.len() > size => {
                    break Err(StreamResetCode::TooLarge);
                }
                Ok(Ok(Some(chunk))) => data.extend_from_slice(&chunk),
                Ok(Ok(None)) if data.len() == size => break Ok(()),
                Ok(Ok(None)) => break Err(StreamResetCode::Cancelled),
                Ok(Err(_)) | Err(_) => {
                    writer.stream_mut().reset(StreamResetCode::Cancelled);
                    return;
                }
            }
        };
        shared.traffic.add_in(data.len());
        if let Err(code) = read {
            refusals.fetch_add(1, Ordering::Relaxed);
            let reply = upload_refused(refused(
                v2::StatusCode::Invalid,
                "the picture is not as long as announced",
            ));
            return answer(&mut writer, &mut recv, &reply, code).await;
        }
        let Ok(kind) = check_picture(format, &data) else {
            refusals.fetch_add(1, Ordering::Relaxed);
            let reply = upload_refused(refused(
                v2::StatusCode::Invalid,
                "not a 256 by 256 picture of the announced format",
            ));
            return answer(&mut writer, &mut recv, &reply, StreamResetCode::NotAllowed).await;
        };
        let data = data.freeze();
        let result = ask(&shared, |reply| Command::PictureStored {
            session,
            hash,
            format: kind,
            data,
            reply,
        })
        .await;
        let reply = match result {
            None => return,
            Some(Ok(())) => v2::UploadReply {
                kind: Some(v2::upload_reply::Kind::Completed(v2::UploadCompleted {
                    attachment: None,
                })),
            },
            Some(Err(error)) => {
                refusals.fetch_add(1, Ordering::Relaxed);
                let code = match error {
                    HostError::Invalid => v2::StatusCode::Invalid,
                    HostError::LimitExceeded => v2::StatusCode::LimitExceeded,
                    HostError::FailedPrecondition => v2::StatusCode::FailedPrecondition,
                    _ => v2::StatusCode::Internal,
                };
                upload_refused(refused(code, "the picture was not stored"))
            }
        };
        answer(&mut writer, &mut recv, &reply, StreamResetCode::Cancelled).await;
    }
}

/// The preview picture of a video track on a picture upload stream: asks
/// the world whether the session may send one of that track now, reads
/// the announced bytes into memory, and hands them to the world.
async fn preview(
    shared: &Shared,
    session: SessionId,
    header: &v2::PictureUploadHeader,
    writer: &mut FrameWriter<v2::UploadReply>,
    recv: &mut RecvStream,
) {
    let refusals = &shared.counters.transfers_refused;
    let track = match transfer::check_preview_header(header) {
        Ok(track) => TrackId(track),
        Err(error) => {
            refusals.fetch_add(1, Ordering::Relaxed);
            let reply = upload_refused(refused(
                error.status_code(),
                "the header of the preview is not acceptable",
            ));
            return answer(writer, recv, &reply, error.reset_code()).await;
        }
    };
    let ticket = ask(shared, |reply| Command::PreviewTicket {
        session,
        track,
        reply,
    })
    .await;
    match ticket {
        None => return,
        Some(Ok(())) => {}
        Some(Err(status)) => {
            refusals.fetch_add(1, Ordering::Relaxed);
            return answer(
                writer,
                recv,
                &upload_refused(status),
                StreamResetCode::NotAllowed,
            )
            .await;
        }
    }
    // `check_preview_header` bounded the size by MAX_TRACK_PREVIEW_LEN.
    let size = usize::try_from(header.size).unwrap_or(MAX_TRACK_PREVIEW_LEN);
    let mut data = BytesMut::with_capacity(size);
    let read = loop {
        let want = size.saturating_sub(data.len()).saturating_add(1);
        match tokio::time::timeout(TRANSFER_IDLE_TIMEOUT, recv.read_chunk(want)).await {
            Ok(Ok(Some(chunk))) if data.len() + chunk.len() > size => {
                break Err(StreamResetCode::TooLarge);
            }
            Ok(Ok(Some(chunk))) => data.extend_from_slice(&chunk),
            Ok(Ok(None)) if data.len() == size => break Ok(()),
            Ok(Ok(None)) => break Err(StreamResetCode::Cancelled),
            Ok(Err(_)) | Err(_) => {
                writer.stream_mut().reset(StreamResetCode::Cancelled);
                return;
            }
        }
    };
    shared.traffic.add_in(data.len());
    if let Err(code) = read {
        refusals.fetch_add(1, Ordering::Relaxed);
        let reply = upload_refused(refused(
            v2::StatusCode::Invalid,
            "the preview is not as long as announced",
        ));
        return answer(writer, recv, &reply, code).await;
    }
    let stored = ask(shared, |reply| Command::PreviewStored {
        session,
        track,
        data: data.freeze(),
        reply,
    })
    .await;
    let reply = match stored {
        None => return,
        Some(Ok(_)) => v2::UploadReply {
            kind: Some(v2::upload_reply::Kind::Completed(v2::UploadCompleted {
                attachment: None,
            })),
        },
        Some(Err(status)) => {
            refusals.fetch_add(1, Ordering::Relaxed);
            upload_refused(status)
        }
    };
    answer(writer, recv, &reply, StreamResetCode::Cancelled).await;
}

/// Receives the bytes of an upload into its part file.
async fn receive(
    shared: &Shared,
    ticket: &UploadTicket,
    resume: bool,
    writer: &mut FrameWriter<v2::UploadReply>,
    recv: &mut RecvStream,
) -> UploadEnd {
    let attachment = ticket.attachment;
    let part = shared.files.part_path(attachment);
    let opened = tokio::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(&part)
        .await;
    let Ok(mut file) = opened else {
        tracing::error!(
            attachment = attachment.0,
            "an upload's part file cannot be opened"
        );
        return UploadEnd::Interrupted;
    };
    // A resume continues after what the part file holds, which is hashed
    // again; a new start, or a part longer than the file, starts over.
    let mut hash = Sha512::new();
    let mut offset = 0_u64;
    if resume {
        let held = file.metadata().await.map_or(0, |meta| meta.len());
        if held <= ticket.size {
            match hash_prefix(&mut file, held, &mut hash).await {
                Ok(()) => offset = held,
                Err(_) => hash = Sha512::new(),
            }
        }
    }
    if offset == 0 && (file.set_len(0).await.is_err() || file.rewind().await.is_err()) {
        return UploadEnd::Interrupted;
    }
    if file.seek(io::SeekFrom::Start(offset)).await.is_err() {
        return UploadEnd::Interrupted;
    }
    let Ok(mut progress) = TransferProgress::new(ticket.size, offset) else {
        return UploadEnd::Interrupted;
    };
    let accepted = v2::UploadReply {
        kind: Some(v2::upload_reply::Kind::Accepted(v2::UploadAccepted {
            offset,
        })),
    };
    if writer.send(&accepted).await.is_err() {
        return UploadEnd::Interrupted;
    }

    let end = loop {
        // One byte more than what is left: an overrun shows at once.
        let want = progress.next_chunk_len().max(1);
        let chunk = match tokio::time::timeout(TRANSFER_IDLE_TIMEOUT, recv.read_chunk(want)).await {
            Err(_) => break UploadEnd::Interrupted,
            Ok(Err(StreamError::Reset(StreamResetCode::Cancelled))) => break UploadEnd::Cancelled,
            Ok(Err(_)) => break UploadEnd::Interrupted,
            Ok(Ok(chunk)) => chunk,
        };
        let Some(chunk) = chunk else {
            // The client finished its side.
            break if progress.finish().is_ok() {
                UploadEnd::Complete
            } else {
                UploadEnd::Refused(
                    refused(v2::StatusCode::Invalid, "the stream ended before the file"),
                    StreamResetCode::Cancelled,
                )
            };
        };
        if let Err(error) = progress.advance(chunk.len()) {
            break UploadEnd::Refused(
                refused(error.status_code(), "more bytes than announced"),
                error.reset_code(),
            );
        }
        shared.traffic.add_in(chunk.len());
        hash.update(&chunk);
        if file.write_all(&chunk).await.is_err() {
            tracing::error!(attachment = attachment.0, "an upload cannot be written");
            break UploadEnd::Interrupted;
        }
    };
    let flushed = file.flush().await.is_ok() && file.sync_data().await.is_ok();
    match end {
        UploadEnd::Complete if !flushed => UploadEnd::Interrupted,
        UploadEnd::Complete => {
            let digest: [u8; CONTENT_HASH_LEN] = hash.finalize().into();
            if digest == ticket.sha512 {
                UploadEnd::Complete
            } else {
                UploadEnd::Refused(
                    refused(
                        v2::StatusCode::Invalid,
                        "the file does not have the announced hash",
                    ),
                    StreamResetCode::Malformed,
                )
            }
        }
        other => other,
    }
}

/// The part file is whole and checked: it becomes the attachment, and the
/// client is told.
async fn complete(
    shared: &Shared,
    attachment: AttachmentId,
    writer: &mut FrameWriter<v2::UploadReply>,
    recv: &mut RecvStream,
) {
    let part = shared.files.part_path(attachment);
    let path = shared.files.path(attachment);
    let mut head = [0_u8; SNIFF_LEN];
    let head_len = match tokio::fs::File::open(&part).await {
        Ok(mut file) => read_up_to(&mut file, &mut head).await,
        Err(_) => 0,
    };
    let media_type = sniff_media_type(head.get(..head_len).unwrap_or_default());
    let moved = match path.parent() {
        Some(parent) => tokio::fs::create_dir_all(parent).await.is_ok(),
        None => false,
    } && tokio::fs::rename(&part, &path).await.is_ok();
    if !moved {
        tracing::error!(
            attachment = attachment.0,
            "an upload cannot be moved into the file store"
        );
        let _ = shared
            .world
            .send(Command::UploadInterrupted { attachment })
            .await;
        writer.stream_mut().reset(StreamResetCode::Cancelled);
        return;
    }
    let result = ask(shared, |reply| Command::UploadCompleted {
        attachment,
        media_type,
        reply,
    })
    .await;
    let reply = match result {
        None => return,
        Some(Ok(file)) => v2::UploadReply {
            kind: Some(v2::upload_reply::Kind::Completed(v2::UploadCompleted {
                attachment: Some(file),
            })),
        },
        // The record is gone; the world's task removed the file.
        Some(Err(status)) => upload_refused(status),
    };
    answer(writer, recv, &reply, StreamResetCode::Cancelled).await;
}

/// Hashes the first `len` bytes of `file`, a chunk at a time.
async fn hash_prefix(file: &mut tokio::fs::File, len: u64, hash: &mut Sha512) -> io::Result<()> {
    file.rewind().await?;
    let mut left = len;
    let mut buffer = vec![0_u8; TRANSFER_CHUNK_LEN];
    while left > 0 {
        let want = usize::try_from(left)
            .unwrap_or(usize::MAX)
            .min(buffer.len());
        let slice = buffer.get_mut(..want).unwrap_or_default();
        let read = file.read(slice).await?;
        if read == 0 {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        hash.update(slice.get(..read).unwrap_or_default());
        left = left.saturating_sub(u64::try_from(read).unwrap_or(u64::MAX));
    }
    Ok(())
}

async fn read_up_to(file: &mut tokio::fs::File, buffer: &mut [u8]) -> usize {
    let mut filled = 0;
    while filled < buffer.len() {
        let Some(rest) = buffer.get_mut(filled..) else {
            break;
        };
        match file.read(rest).await {
            Ok(0) | Err(_) => break,
            Ok(read) => filled += read,
        }
    }
    filled
}

#[cfg(test)]
mod tests {
    use super::*;

    fn png(width: u32, height: u32) -> Vec<u8> {
        let mut data = b"\x89PNG\r\n\x1a\n\x00\x00\x00\x0dIHDR".to_vec();
        data.extend_from_slice(&width.to_be_bytes());
        data.extend_from_slice(&height.to_be_bytes());
        data.extend_from_slice(&[8, 2, 0, 0, 0]);
        data
    }

    fn jpeg(width: u16, height: u16) -> Vec<u8> {
        let mut data = vec![0xff, 0xd8];
        // An APP0 segment of 16 bytes, then SOF0.
        data.extend_from_slice(&[0xff, 0xe0, 0x00, 0x10]);
        data.extend_from_slice(&[0; 14]);
        data.extend_from_slice(&[0xff, 0xc0, 0x00, 0x11, 0x08]);
        data.extend_from_slice(&height.to_be_bytes());
        data.extend_from_slice(&width.to_be_bytes());
        data.extend_from_slice(&[3, 1, 0x22, 0, 2, 0x11, 1, 3, 0x11, 1]);
        data
    }

    #[test]
    fn a_picture_is_checked_by_its_header() {
        assert_eq!(
            check_picture(PictureFormat::Png, &png(256, 256)),
            Ok(PictureType::Png)
        );
        assert_eq!(
            check_picture(PictureFormat::Png, &png(512, 256)),
            Err(PictureError::WrongSize)
        );
        assert_eq!(
            check_picture(PictureFormat::Jpeg, &jpeg(256, 256)),
            Ok(PictureType::Jpeg)
        );
        assert_eq!(
            check_picture(PictureFormat::Jpeg, &jpeg(256, 255)),
            Err(PictureError::WrongSize)
        );
        // The wrong format, and garbage.
        assert_eq!(
            check_picture(PictureFormat::Jpeg, &png(256, 256)),
            Err(PictureError::WrongFormat)
        );
        assert_eq!(
            check_picture(PictureFormat::Png, b"\x89PNG"),
            Err(PictureError::WrongFormat)
        );
    }

    #[test]
    fn a_jpeg_walk_never_reads_past_the_data() {
        let full = jpeg(256, 256);
        for len in 0..full.len() {
            let _ = jpeg_dimensions(full.get(..len).unwrap_or_default());
        }
        // A segment length that points far beyond the end.
        assert_eq!(jpeg_dimensions(&[0xff, 0xd8, 0xff, 0xe0, 0xff, 0xff]), None);
        assert_eq!(jpeg_dimensions(&[0xff, 0xd8, 0xff, 0xff, 0xff]), None);
    }

    #[test]
    fn media_types_are_sniffed_from_the_first_bytes() {
        assert_eq!(sniff_media_type(&png(1, 1)), "image/png");
        assert_eq!(sniff_media_type(b"\xff\xd8\xff\xe0"), "image/jpeg");
        assert_eq!(sniff_media_type(b"RIFF\0\0\0\0WEBPVP8 "), "image/webp");
        assert_eq!(sniff_media_type(b"\0\0\0\x18ftypmp42"), "video/mp4");
        assert_eq!(sniff_media_type(b"hello"), "application/octet-stream");
        assert_eq!(sniff_media_type(b""), "application/octet-stream");
    }

    #[test]
    fn file_names_are_ids_only() {
        let root = std::env::temp_dir().join(format!("parties-files-{}", std::process::id()));
        let store =
            FileStore::open(&root.join("files"), &root.join("tmp")).expect("a temporary directory");
        let id = AttachmentId(0x0123_4567_89ab_cdef);
        assert!(
            store
                .path(id)
                .ends_with(Path::new("ef").join("0123456789abcdef"))
        );
        assert!(
            store
                .part_path(id)
                .ends_with(Path::new("tmp").join("0123456789abcdef.part"))
        );
        store.remove(id);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[tokio::test]
    async fn hashing_a_prefix_matches_hashing_the_bytes() {
        let root = std::env::temp_dir().join(format!("parties-hash-{}", std::process::id()));
        std::fs::create_dir_all(&root).expect("a temporary directory");
        let path = root.join("part");
        let bytes: Vec<u8> = (0..200_000_u32).map(|n| (n % 251) as u8).collect();
        std::fs::write(&path, &bytes).expect("written");
        let mut file = tokio::fs::File::open(&path).await.expect("opened");
        let mut hash = Sha512::new();
        hash_prefix(&mut file, 150_000, &mut hash)
            .await
            .expect("hashed");
        let mut direct = Sha512::new();
        direct.update(&bytes[..150_000]);
        assert_eq!(hash.finalize(), direct.finalize());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn the_transfer_frame_bound_holds_for_headers() {
        let mut buffer = BytesMut::new();
        buffer.extend_from_slice(&[0x80, 0x01, 0x00, 0x00]);
        assert!(peek_frame(&buffer, MAX_TRANSFER_FRAME_LEN).is_err());
    }
}
