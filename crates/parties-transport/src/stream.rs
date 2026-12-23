//! Streams and the framing on them
//! (`docs/architecture/03-protocol-v2.md` sections 2 and 3).
//!
//! [`SendStream`] and [`RecvStream`] are the two halves of a QUIC stream
//! whose type has already been written or read. A stream ends in one of
//! three ways, and the halves make sure it is always a deliberate one:
//!
//! - finished: the writer called [`SendStream::finish`] and the reader read
//!   to the end;
//! - reset or stopped with a [`StreamResetCode`];
//! - dropped: a half that is dropped before its stream ended resets or
//!   stops it with [`StreamResetCode::Cancelled`], so that a frame cut
//!   short by a cancelled task never looks like a complete one.
//!
//! [`FrameWriter`] and [`FrameReader`] carry the frames of a control or
//! bulk stream. A frame that is too long or does not decode is a protocol
//! violation: the reader closes the connection with
//! [`CloseCode::ProtocolViolation`] before it reports the error.

use core::marker::PhantomData;

use parties_proto::bytes::{Buf, Bytes, BytesMut};
use parties_proto::codes::{CloseCode, StreamResetCode};
use parties_proto::frame::{FrameCodec, FrameError};
use parties_proto::prost::Message;
use parties_proto::stream::StreamType;
use parties_proto::varint::VarInt;
use thiserror::Error;

use crate::close::{ConnectionLost, close, lost};

/// The send priority of each kind of stream
/// (`docs/architecture/03-protocol-v2.md` section 2, column "Priority").
/// Data of a stream with a higher priority is sent first. Datagrams are not
/// streams: the QUIC library puts them into a packet ahead of any stream
/// data.
pub mod priority {
    use parties_proto::stream::StreamType;

    /// The control stream: highest.
    pub const CONTROL: i32 = 100;
    /// A video frame stream that carries a keyframe.
    pub const VIDEO_KEYFRAME: i32 = 60;
    /// A video frame stream that carries a delta frame.
    pub const VIDEO_DELTA: i32 = 50;
    /// A bulk request: normal. It is also the priority a stream has when
    /// nothing sets one.
    pub const BULK: i32 = 0;
    /// A file transfer or a profile picture upload: lowest.
    pub const FILE: i32 = -50;

    /// The priority of a stream of the given type. A video frame stream
    /// starts as a delta frame; the keyframe flag of its header raises it.
    #[must_use]
    pub const fn of(stream_type: StreamType) -> i32 {
        match stream_type {
            StreamType::Control => CONTROL,
            StreamType::Bulk => BULK,
            StreamType::Upload | StreamType::Download | StreamType::PictureUpload => FILE,
            StreamType::VideoFrame => VIDEO_DELTA,
        }
    }
}

/// Why an operation on a stream failed. The connection stays open unless
/// the error is [`StreamError::Connection`].
#[derive(Clone, Debug, PartialEq, Eq, Error)]
pub enum StreamError {
    /// The peer reset the stream it was sending on.
    #[error("the peer reset the stream: {}", .0.name())]
    Reset(StreamResetCode),
    /// The peer reset the stream with a code this version does not know.
    #[error("the peer reset the stream with the unknown code {0:#x}")]
    ResetUnknown(u64),
    /// The peer asked this end to stop sending.
    #[error("the peer stopped the stream: {}", .0.name())]
    Stopped(StreamResetCode),
    /// The peer asked this end to stop sending, with a code this version
    /// does not know.
    #[error("the peer stopped the stream with the unknown code {0:#x}")]
    StoppedUnknown(u64),
    /// The stream is longer than its limit. The reader has stopped it with
    /// [`StreamResetCode::TooLarge`].
    #[error("the stream is longer than its limit of {limit} bytes")]
    TooLarge {
        /// The limit, in bytes.
        limit: u64,
    },
    /// The stream was already finished, reset or stopped by this end.
    #[error("the stream is closed")]
    Closed,
    /// The connection is gone.
    #[error(transparent)]
    Connection(#[from] ConnectionLost),
}

impl StreamError {
    /// A code the peer reset the stream with.
    fn reset(code: quinn::VarInt) -> Self {
        let raw = code.into_inner();
        match StreamResetCode::from_code(raw) {
            Ok(code) => Self::Reset(code),
            Err(_) => Self::ResetUnknown(raw),
        }
    }

    /// A code the peer stopped the stream with.
    fn stopped(code: quinn::VarInt) -> Self {
        let raw = code.into_inner();
        match StreamResetCode::from_code(raw) {
            Ok(code) => Self::Stopped(code),
            Err(_) => Self::StoppedUnknown(raw),
        }
    }

    /// The connection is gone.
    pub(crate) fn lost(error: quinn::ConnectionError) -> Self {
        Self::Connection(lost(error))
    }

    fn read(error: quinn::ReadError) -> Self {
        match error {
            quinn::ReadError::Reset(code) => Self::reset(code),
            quinn::ReadError::ConnectionLost(error) => Self::lost(error),
            // No stream of this crate is read unordered or opened in 0-RTT.
            quinn::ReadError::ClosedStream
            | quinn::ReadError::IllegalOrderedRead
            | quinn::ReadError::ZeroRttRejected => Self::Closed,
        }
    }

    fn write(error: quinn::WriteError) -> Self {
        match error {
            quinn::WriteError::Stopped(code) => Self::stopped(code),
            quinn::WriteError::ConnectionLost(error) => Self::lost(error),
            quinn::WriteError::ClosedStream | quinn::WriteError::ZeroRttRejected => Self::Closed,
        }
    }
}

fn wire_code(code: StreamResetCode) -> quinn::VarInt {
    quinn::VarInt::from_u32(code.code())
}

/// The sending half of a stream.
#[derive(Debug)]
pub struct SendStream {
    inner: quinn::SendStream,
    /// Finished or reset by this end: dropping does nothing more.
    ended: bool,
}

impl SendStream {
    pub(crate) fn new(inner: quinn::SendStream) -> Self {
        Self {
            inner,
            ended: false,
        }
    }

    /// Sets the send priority; see [`priority`].
    pub fn set_priority(&self, priority: i32) {
        // Fails only on a stream that is already closed, where the priority
        // no longer matters.
        let _ = self.inner.set_priority(priority);
    }

    /// Writes some of `bytes` and returns how many. Cancel-safe: a call
    /// that is dropped before it returns has written nothing.
    ///
    /// # Errors
    ///
    /// A [`StreamError`] when the peer stopped the stream or the connection
    /// is gone.
    pub async fn write(&mut self, bytes: &[u8]) -> Result<usize, StreamError> {
        self.inner.write(bytes).await.map_err(StreamError::write)
    }

    /// Writes all of `bytes`. Not cancel-safe: a call that is dropped may
    /// have written a part.
    ///
    /// # Errors
    ///
    /// As [`SendStream::write`].
    pub async fn write_all(&mut self, bytes: &[u8]) -> Result<(), StreamError> {
        self.inner
            .write_all(bytes)
            .await
            .map_err(StreamError::write)
    }

    /// Writes a buffer without copying it. Not cancel-safe.
    ///
    /// # Errors
    ///
    /// As [`SendStream::write`].
    pub async fn write_chunk(&mut self, bytes: Bytes) -> Result<(), StreamError> {
        self.inner
            .write_chunk(bytes)
            .await
            .map_err(StreamError::write)
    }

    /// Ends the stream: the peer reads everything written so far and then
    /// the end.
    ///
    /// # Errors
    ///
    /// [`StreamError::Closed`] if the stream was finished or reset before.
    pub fn finish(&mut self) -> Result<(), StreamError> {
        self.ended = true;
        self.inner.finish().map_err(|_| StreamError::Closed)
    }

    /// Abandons the stream: what was not delivered yet is dropped, and the
    /// peer's reads fail with `code`.
    pub fn reset(&mut self, code: StreamResetCode) {
        self.ended = true;
        // Fails only on a stream that is already closed.
        let _ = self.inner.reset(wire_code(code));
    }

    /// Waits until the peer has acknowledged every byte of a finished
    /// stream. This is the signal behind "outstanding bytes"
    /// (`docs/architecture/03-protocol-v2.md` section 6.4): the bytes of a
    /// stream count from the write until this returns.
    ///
    /// # Errors
    ///
    /// [`StreamError::Stopped`] when the peer asked to stop instead, or
    /// [`StreamError::Connection`].
    pub async fn acknowledged(&mut self) -> Result<(), StreamError> {
        match self.inner.stopped().await {
            Ok(None) => Ok(()),
            Ok(Some(code)) => Err(StreamError::stopped(code)),
            Err(quinn::StoppedError::ConnectionLost(error)) => Err(StreamError::lost(error)),
            Err(quinn::StoppedError::ZeroRttRejected) => Err(StreamError::Closed),
        }
    }
}

impl Drop for SendStream {
    fn drop(&mut self) {
        if !self.ended {
            // Without this the QUIC library would finish the stream, and a
            // half-written frame would look complete to the peer.
            let _ = self.inner.reset(wire_code(StreamResetCode::Cancelled));
        }
    }
}

/// The receiving half of a stream.
#[derive(Debug)]
pub struct RecvStream {
    inner: quinn::RecvStream,
    connection: quinn::Connection,
    /// Read to the end, reset by the peer or stopped by this end: dropping
    /// does nothing more.
    ended: bool,
}

impl RecvStream {
    pub(crate) fn new(inner: quinn::RecvStream, connection: quinn::Connection) -> Self {
        Self {
            inner,
            connection,
            ended: false,
        }
    }

    /// Reads the next bytes of the stream, at most `max_len`, without
    /// copying them. Returns `None` at the end of the stream. Cancel-safe.
    ///
    /// # Errors
    ///
    /// A [`StreamError`] when the peer reset the stream or the connection
    /// is gone.
    pub async fn read_chunk(&mut self, max_len: usize) -> Result<Option<Bytes>, StreamError> {
        match self.inner.read_chunk(max_len, true).await {
            Ok(Some(chunk)) => Ok(Some(chunk.bytes)),
            Ok(None) => {
                self.ended = true;
                Ok(None)
            }
            Err(error) => {
                // A reset stream needs no stop; on a lost connection the
                // stop below would be a no-op.
                self.ended = true;
                Err(StreamError::read(error))
            }
        }
    }

    /// Reads the rest of the stream, which may have at most `limit` bytes.
    /// Not cancel-safe.
    ///
    /// # Errors
    ///
    /// [`StreamError::TooLarge`] when the stream is longer; it is then
    /// stopped with [`StreamResetCode::TooLarge`]. Otherwise as
    /// [`RecvStream::read_chunk`].
    pub async fn read_to_end(&mut self, limit: usize) -> Result<Bytes, StreamError> {
        let mut rest = BytesMut::new();
        loop {
            // One byte more than what is left: enough to notice an excess.
            let room = limit - rest.len();
            match self.read_chunk(room.saturating_add(1)).await? {
                None => return Ok(rest.freeze()),
                Some(chunk) if chunk.len() > room => {
                    self.stop(StreamResetCode::TooLarge);
                    return Err(StreamError::TooLarge {
                        limit: u64::try_from(limit).unwrap_or(u64::MAX),
                    });
                }
                Some(chunk) => rest.extend_from_slice(&chunk),
            }
        }
    }

    /// Asks the peer to stop sending: what was not read yet is dropped.
    pub fn stop(&mut self, code: StreamResetCode) {
        self.ended = true;
        // Fails only on a stream that is already closed.
        let _ = self.inner.stop(wire_code(code));
    }
}

impl Drop for RecvStream {
    fn drop(&mut self) {
        if !self.ended {
            // Without this the QUIC library would stop the stream with code
            // 0, which is not a stream code of the protocol.
            let _ = self.inner.stop(wire_code(StreamResetCode::Cancelled));
        }
    }
}

/// Why a frame could not be written.
#[derive(Clone, Debug, PartialEq, Eq, Error)]
pub enum FrameWriteError {
    /// The message is longer than the limit of the stream. Nothing was
    /// written; the stream is still usable.
    #[error(transparent)]
    Frame(#[from] FrameError),
    /// The stream failed.
    #[error(transparent)]
    Stream(#[from] StreamError),
}

/// Why a frame could not be read.
#[derive(Clone, Debug, PartialEq, Eq, Error)]
pub enum FrameReadError {
    /// The frame is longer than the limit of the stream or does not decode.
    /// The connection has been closed with `PROTOCOL_VIOLATION`.
    #[error(transparent)]
    Frame(#[from] FrameError),
    /// The stream ended in the middle of a frame. The connection has been
    /// closed with `PROTOCOL_VIOLATION`.
    #[error("the stream ended in the middle of a frame")]
    Truncated,
    /// The stream failed.
    #[error(transparent)]
    Stream(#[from] StreamError),
}

/// Writes the frames of a control or bulk stream: messages of type `M`.
#[derive(Debug)]
pub struct FrameWriter<M> {
    stream: SendStream,
    codec: FrameCodec,
    /// Encoded frames that are not written yet.
    pending: BytesMut,
    message: PhantomData<fn(&M)>,
}

impl<M: Message> FrameWriter<M> {
    /// A writer of frames of at most `codec.max_len()` bytes on `stream`.
    #[must_use]
    pub fn new(stream: SendStream, codec: FrameCodec) -> Self {
        Self {
            stream,
            codec,
            pending: BytesMut::new(),
            message: PhantomData,
        }
    }

    /// Writes `message` as one frame.
    ///
    /// Cancel-safe in this sense: a call that is dropped before it returns
    /// has queued the whole frame, and the next [`FrameWriter::send`] or
    /// [`FrameWriter::flush`] writes the rest of it first. A frame is never
    /// cut short or interleaved with another.
    ///
    /// # Errors
    ///
    /// [`FrameWriteError::Frame`] when the message is too long for the
    /// stream, [`FrameWriteError::Stream`] when the stream failed.
    pub async fn send(&mut self, message: &M) -> Result<(), FrameWriteError> {
        self.codec.encode(message, &mut self.pending)?;
        self.flush().await
    }

    /// Writes frames that are already encoded, length prefixes included: a
    /// state snapshot split by [`crate::ReadyFrames`], for example.
    /// Cancel-safe like [`FrameWriter::send`].
    ///
    /// # Errors
    ///
    /// [`FrameWriteError::Stream`] when the stream failed.
    pub async fn send_encoded(&mut self, frames: &[u8]) -> Result<(), FrameWriteError> {
        self.pending.extend_from_slice(frames);
        self.flush().await
    }

    /// Writes what an earlier, cancelled call left queued.
    ///
    /// # Errors
    ///
    /// [`FrameWriteError::Stream`] when the stream failed.
    pub async fn flush(&mut self) -> Result<(), FrameWriteError> {
        while !self.pending.is_empty() {
            let written = self.stream.write(&self.pending).await?;
            self.pending.advance(written);
        }
        Ok(())
    }

    /// How many bytes of frames a cancelled call left queued. The owner of
    /// an outbox counts them against its bound.
    #[must_use]
    pub fn pending_len(&self) -> usize {
        self.pending.len()
    }

    /// Changes the longest message a frame may carry, for example when
    /// authentication succeeds.
    pub const fn set_max_len(&mut self, max_len: usize) {
        self.codec.set_max_len(max_len);
    }

    /// The stream, for its priority, to finish it or to reset it.
    pub const fn stream_mut(&mut self) -> &mut SendStream {
        &mut self.stream
    }

    /// The same stream carrying messages of another type from here on: the
    /// control stream after the handshake.
    pub(crate) fn retype<N: Message>(self, codec: FrameCodec) -> FrameWriter<N> {
        FrameWriter {
            stream: self.stream,
            codec,
            pending: self.pending,
            message: PhantomData,
        }
    }
}

/// Reads the frames of a control or bulk stream: messages of type `M`.
#[derive(Debug)]
pub struct FrameReader<M> {
    stream: RecvStream,
    codec: FrameCodec,
    /// What was read from the stream and is not a whole frame yet. It never
    /// holds more than one frame of the longest size and one read.
    buffer: BytesMut,
    message: PhantomData<fn() -> M>,
}

impl<M: Message + Default> FrameReader<M> {
    /// A reader of frames of at most `codec.max_len()` bytes on `stream`.
    #[must_use]
    pub fn new(stream: RecvStream, codec: FrameCodec) -> Self {
        Self {
            stream,
            codec,
            buffer: BytesMut::new(),
            message: PhantomData,
        }
    }

    /// Reads the next frame. Returns `None` when the stream ended between
    /// two frames. Cancel-safe: a call that is dropped loses nothing.
    ///
    /// # Errors
    ///
    /// [`FrameReadError::Frame`] or [`FrameReadError::Truncated`] for a
    /// protocol violation, after which the connection is closed and the
    /// reader must not be used again; [`FrameReadError::Stream`] when the
    /// stream failed.
    pub async fn next(&mut self) -> Result<Option<M>, FrameReadError> {
        loop {
            match self.codec.decode_message::<M>(&mut self.buffer) {
                Ok(Some(message)) => return Ok(Some(message)),
                Ok(None) => {}
                Err(error) => return Err(self.violation(FrameReadError::Frame(error))),
            }
            // The length prefix was checked against the limit above, so the
            // buffer grows to at most one frame plus one read.
            match self.stream.read_chunk(self.codec.max_len().max(1)).await? {
                Some(chunk) => self.buffer.extend_from_slice(&chunk),
                None if self.buffer.is_empty() => return Ok(None),
                None => return Err(self.violation(FrameReadError::Truncated)),
            }
        }
    }

    /// Closes the connection for a protocol violation.
    fn violation(&self, error: FrameReadError) -> FrameReadError {
        close(&self.stream.connection, CloseCode::ProtocolViolation);
        error
    }

    /// Changes the longest message a frame may carry, for example when
    /// authentication succeeds.
    pub const fn set_max_len(&mut self, max_len: usize) {
        self.codec.set_max_len(max_len);
    }

    /// The stream, to stop it.
    pub const fn stream_mut(&mut self) -> &mut RecvStream {
        &mut self.stream
    }

    /// The same stream carrying messages of another type from here on: the
    /// control stream after the handshake. Bytes that were read ahead stay.
    pub(crate) fn retype<N: Message + Default>(self, codec: FrameCodec) -> FrameReader<N> {
        FrameReader {
            stream: self.stream,
            codec,
            buffer: self.buffer,
            message: PhantomData,
        }
    }
}

/// Appends exactly `len` more bytes of the stream to `buffer`. Returns
/// `false` when the stream ended first. It never reads past those bytes, so
/// whatever follows a header stays in the stream for its reader.
pub(crate) async fn read_exact(
    stream: &mut RecvStream,
    buffer: &mut BytesMut,
    len: usize,
) -> Result<bool, StreamError> {
    let target = buffer.len() + len;
    while buffer.len() < target {
        match stream.read_chunk(target - buffer.len()).await? {
            Some(chunk) => buffer.extend_from_slice(&chunk),
            None => return Ok(false),
        }
    }
    Ok(true)
}

/// Appends the bytes of one QUIC variable-length integer to `buffer` and
/// returns its value, or `None` when the stream ended first.
pub(crate) async fn read_varint(
    stream: &mut RecvStream,
    buffer: &mut BytesMut,
) -> Result<Option<u64>, StreamError> {
    let start = buffer.len();
    if !read_exact(stream, buffer, 1).await? {
        return Ok(None);
    }
    let Some(&first) = buffer.get(start) else {
        return Ok(None);
    };
    // The first byte says how long the integer is.
    let len = VarInt::len_from_first_byte(first);
    if !read_exact(stream, buffer, len - 1).await? {
        return Ok(None);
    }
    Ok(buffer
        .get(start..)
        .and_then(|encoded| VarInt::decode(encoded).ok())
        .map(|(value, _)| value.get()))
}

/// Reads the type a stream starts with: the type, or the number of a type
/// this version does not know. Returns `None` when the stream ended before
/// its type was complete.
pub(crate) async fn read_stream_type(
    stream: &mut RecvStream,
) -> Result<Option<Result<StreamType, u64>>, StreamError> {
    let mut buffer = BytesMut::new();
    Ok(read_varint(stream, &mut buffer)
        .await?
        .map(|code| StreamType::from_code(code).map_err(|unknown| unknown.0)))
}
