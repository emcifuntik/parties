//! An authenticated connection: datagrams and typed streams
//! (`docs/rust-rewrite/03-protocol-v2.md` sections 2 and 6).
//!
//! A [`Connection`] exists only after the handshake of section 4 has
//! succeeded, so everything here is something an authenticated peer may do
//! as far as the transport is concerned. Whether a session may publish a
//! track, read a channel or open one more bulk request is decided by the
//! server; this module only carries the streams and resets them with the
//! code it is told.
//!
//! Accepting a stream and reading its header are two steps on purpose
//! ([`IncomingStream::accept`], [`IncomingVideoFrame::read_header`]). A
//! header can be delayed by a lost packet while later streams are already
//! complete, and one frame must never wait for another: the caller reads
//! each header in a task of its own.

use core::net::SocketAddr;
use core::time::Duration;

use parties_proto::bytes::{Bytes, BytesMut};
use parties_proto::codes::{CloseCode, StreamResetCode};
use parties_proto::limits::MAX_VIDEO_FRAME_STREAM_LEN;
use parties_proto::media::{
    AudioDatagram, AudioHeader, Datagram, DatagramError, KeyframeRequest, VideoFrameHeader,
    VideoStreamHeader,
};
use parties_proto::stream::{StreamDirection, StreamType};
use thiserror::Error;

use parties_identity::handshake::Exporter;

use crate::close::{ConnectionLost, close, lost};
use crate::handshake::ExporterUnavailable;
use crate::stats::{self, ConnectionStats};
use crate::stream::{
    RecvStream, SendStream, StreamError, priority, read_exact, read_stream_type, read_varint,
};

/// Which end of a connection this is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Side {
    /// The end that connected and authenticated.
    Client,
    /// The end that accepted and admitted.
    Server,
}

/// Why a datagram was not queued.
#[derive(Clone, Debug, PartialEq, Eq, Error)]
pub enum SendDatagramError {
    /// The datagram is larger than the path or the send buffer allows; see
    /// [`Connection::max_datagram_len`].
    #[error("the datagram is too large")]
    TooLarge,
    /// The peer accepts no datagrams.
    #[error("the peer accepts no datagrams")]
    Unsupported,
    /// The datagram is not a valid one of the protocol.
    #[error(transparent)]
    Invalid(#[from] DatagramError),
    /// The connection is gone.
    #[error(transparent)]
    Connection(#[from] ConnectionLost),
}

/// Why a stream could not be opened.
#[derive(Clone, Debug, PartialEq, Eq, Error)]
pub enum OpenStreamError {
    /// This end does not open streams of that type this way: only a client
    /// opens bulk and file streams, the control stream exists already, and
    /// a video frame stream is opened with
    /// [`Connection::open_video_frame`].
    #[error("a {0:?} stream cannot be opened here")]
    NotAllowed(StreamType),
    /// The stream failed while its header was written.
    #[error(transparent)]
    Stream(#[from] StreamError),
}

/// Why an incoming stream was turned away. The stream has been reset with
/// [`IncomingStreamError::reset_code`]; the connection stays open.
#[derive(Clone, Debug, PartialEq, Eq, Error)]
pub enum IncomingStreamError {
    /// The stream starts with a type this version does not know.
    #[error("unknown stream type {0:#x}")]
    UnknownType(u64),
    /// The stream starts with a type that may not be opened this way.
    #[error("a {0:?} stream is not allowed here")]
    NotAllowed(StreamType),
    /// The stream ended inside its header, or the header does not decode.
    #[error("the header of the stream does not decode")]
    Malformed,
    /// The stream failed while its header was read.
    #[error(transparent)]
    Stream(#[from] StreamError),
}

impl IncomingStreamError {
    /// The code the stream was reset with, unless the stream had failed by
    /// itself.
    #[must_use]
    pub const fn reset_code(&self) -> Option<StreamResetCode> {
        match self {
            Self::UnknownType(_) => Some(StreamResetCode::UnknownStreamType),
            Self::NotAllowed(_) => Some(StreamResetCode::NotAllowed),
            Self::Malformed => Some(StreamResetCode::Malformed),
            Self::Stream(_) => None,
        }
    }
}

/// A datagram as it arrived. The server forwards these bytes unchanged.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReceivedDatagram(Bytes);

impl ReceivedDatagram {
    /// Decodes the datagram. An audio payload is borrowed, not copied.
    ///
    /// # Errors
    ///
    /// A [`DatagramError`] for a datagram that is cut short or too long.
    /// Such a datagram is dropped; the connection stays open.
    pub fn decode(&self) -> Result<Datagram<'_>, DatagramError> {
        Datagram::decode(&self.0)
    }

    /// The bytes of the datagram.
    #[must_use]
    pub const fn bytes(&self) -> &Bytes {
        &self.0
    }

    /// The bytes of the datagram, to forward them without a copy.
    #[must_use]
    pub fn into_bytes(self) -> Bytes {
        self.0
    }
}

/// An authenticated connection. Cloning gives another handle to the same
/// connection; it closes with [`CloseCode::Normal`] when the last handle
/// and the last stream are dropped.
#[derive(Clone, Debug)]
pub struct Connection {
    inner: quinn::Connection,
    side: Side,
}

impl Connection {
    pub(crate) const fn new(inner: quinn::Connection, side: Side) -> Self {
        Self { inner, side }
    }

    /// Which end of the connection this is.
    #[must_use]
    pub const fn side(&self) -> Side {
        self.side
    }

    /// The address of the peer. It changes when a client moves to another
    /// network.
    #[must_use]
    pub fn remote_address(&self) -> SocketAddr {
        self.inner.remote_address()
    }

    /// The current estimate of the round-trip time.
    #[must_use]
    pub fn rtt(&self) -> Duration {
        self.inner.rtt()
    }

    /// What the connection knows about its path: round-trip times, the
    /// congestion window, packets and bytes sent, lost and acknowledged.
    /// It copies the congestion controller's state; call it a few times a
    /// second, not per packet.
    #[must_use]
    pub fn stats(&self) -> ConnectionStats {
        stats::of(&self.inner)
    }

    /// Closes the connection with a code of the protocol. Data that was
    /// written and not delivered yet may be lost: finish and await what
    /// must arrive first ([`SendStream::acknowledged`]).
    pub fn close(&self, code: CloseCode) {
        close(&self.inner, code);
    }

    /// Waits until the connection is gone and says why.
    pub async fn closed(&self) -> ConnectionLost {
        lost(self.inner.closed().await)
    }

    /// Why the connection is gone, or `None` while it is open.
    #[must_use]
    pub fn close_reason(&self) -> Option<ConnectionLost> {
        self.inner.close_reason().map(lost)
    }

    /// The channel binding of this connection
    /// (`docs/rust-rewrite/03-protocol-v2.md` section 4.1): what the
    /// handshake signed, and what a proof that is made later for this
    /// connection names, such as the proof of `LinkKey`.
    ///
    /// # Errors
    ///
    /// [`ExporterUnavailable`], which a connection whose TLS handshake is
    /// complete does not give.
    pub fn exporter(&self) -> Result<Exporter, ExporterUnavailable> {
        crate::handshake::exporter(&self.inner)
    }

    // -----------------------------------------------------------------
    // Datagrams (section 6.1)
    // -----------------------------------------------------------------

    /// Queues a datagram that is already encoded: what the server does with
    /// a datagram it forwards, sharing one buffer among all recipients.
    ///
    /// The queue is bounded in bytes. When it is full the oldest datagrams
    /// are dropped to make room: a peer that falls behind hears the newest
    /// audio, not a growing backlog (section 6.2, "Send queue").
    ///
    /// # Errors
    ///
    /// A [`SendDatagramError`]; nothing was queued.
    pub fn send_datagram(&self, datagram: Bytes) -> Result<(), SendDatagramError> {
        self.inner.send_datagram(datagram).map_err(|error| {
            use quinn::SendDatagramError as E;
            match error {
                E::TooLarge => SendDatagramError::TooLarge,
                E::UnsupportedByPeer | E::Disabled => SendDatagramError::Unsupported,
                E::ConnectionLost(error) => SendDatagramError::Connection(lost(error)),
            }
        })
    }

    /// Queues one audio frame.
    ///
    /// # Errors
    ///
    /// [`SendDatagramError::Invalid`] when the payload is longer than the
    /// protocol allows, otherwise as [`Connection::send_datagram`].
    pub fn send_audio(
        &self,
        header: &AudioHeader,
        payload: &[u8],
    ) -> Result<(), SendDatagramError> {
        let mut datagram = BytesMut::with_capacity(header.encoded_len() + payload.len());
        AudioDatagram {
            header: *header,
            payload,
        }
        .encode(&mut datagram)?;
        self.send_datagram(datagram.freeze())
    }

    /// Queues a keyframe request.
    ///
    /// # Errors
    ///
    /// As [`Connection::send_datagram`].
    pub fn send_keyframe_request(&self, request: KeyframeRequest) -> Result<(), SendDatagramError> {
        let mut datagram = BytesMut::with_capacity(request.encoded_len());
        request.encode(&mut datagram);
        self.send_datagram(datagram.freeze())
    }

    /// Waits for the next datagram. Datagrams that are not read in time are
    /// dropped, oldest first, once the receive buffer is full.
    ///
    /// # Errors
    ///
    /// [`ConnectionLost`] when the connection is gone.
    pub async fn read_datagram(&self) -> Result<ReceivedDatagram, ConnectionLost> {
        self.inner
            .read_datagram()
            .await
            .map(ReceivedDatagram)
            .map_err(lost)
    }

    /// The largest datagram that can be sent right now, or `None` when the
    /// peer accepts none. It follows the path's MTU.
    #[must_use]
    pub fn max_datagram_len(&self) -> Option<usize> {
        self.inner.max_datagram_size()
    }

    /// How many bytes the datagram send queue can take before it drops the
    /// oldest datagram. The server's age check on stale queues builds on
    /// this (section 6.2).
    #[must_use]
    pub fn datagram_send_buffer_space(&self) -> usize {
        self.inner.datagram_send_buffer_space()
    }

    // -----------------------------------------------------------------
    // Typed bidirectional streams (section 2)
    // -----------------------------------------------------------------

    /// Opens a bulk or file stream: writes its type and returns the two
    /// halves. Only a client opens these. The call waits while the
    /// connection has as many streams open as the server allows.
    ///
    /// # Errors
    ///
    /// [`OpenStreamError::NotAllowed`] on a server, for the control stream
    /// and for a video frame stream.
    pub async fn open_stream(
        &self,
        stream_type: StreamType,
    ) -> Result<(SendStream, RecvStream), OpenStreamError> {
        let allowed = self.side == Side::Client
            && stream_type != StreamType::Control
            && stream_type.direction() == StreamDirection::Bidirectional;
        if !allowed {
            return Err(OpenStreamError::NotAllowed(stream_type));
        }
        let (send, recv) = self.inner.open_bi().await.map_err(StreamError::lost)?;
        let mut send = SendStream::new(send);
        send.set_priority(priority::of(stream_type));
        let mut prefix = BytesMut::with_capacity(8);
        stream_type.encode(&mut prefix);
        send.write_all(&prefix).await?;
        Ok((send, RecvStream::new(recv, self.inner.clone())))
    }

    /// Waits for the next bidirectional stream the peer opens. Its type is
    /// not read yet: see [`IncomingStream::accept`].
    ///
    /// A client grants its server no bidirectional stream, so on a client
    /// this returns only when the connection is gone.
    ///
    /// # Errors
    ///
    /// [`ConnectionLost`] when the connection is gone.
    pub async fn accept_stream(&self) -> Result<IncomingStream, ConnectionLost> {
        let (send, recv) = self.inner.accept_bi().await.map_err(lost)?;
        Ok(IncomingStream {
            send: SendStream::new(send),
            recv: RecvStream::new(recv, self.inner.clone()),
        })
    }

    // -----------------------------------------------------------------
    // Video frame streams (section 6.3)
    // -----------------------------------------------------------------

    /// Opens the stream of one video frame and writes its header. A
    /// keyframe gets a higher send priority than a delta frame. The call
    /// waits while the connection has as many unidirectional streams open
    /// as the peer allows.
    ///
    /// # Errors
    ///
    /// A [`StreamError`] when the stream failed.
    pub async fn open_video_frame(
        &self,
        header: &VideoStreamHeader,
    ) -> Result<VideoFrameWriter, StreamError> {
        let mut raw = BytesMut::with_capacity(header.encoded_len());
        header.encode(&mut raw);
        self.forward_video_frame(raw.freeze(), header.frame.is_keyframe())
            .await
    }

    /// Opens the stream of a video frame that is forwarded: `raw_header` is
    /// [`VideoFrameReader::raw_header`] of the frame as it arrived, so that
    /// a viewer receives the publisher's bytes unchanged.
    ///
    /// # Errors
    ///
    /// A [`StreamError`] when the stream failed.
    pub async fn forward_video_frame(
        &self,
        raw_header: Bytes,
        keyframe: bool,
    ) -> Result<VideoFrameWriter, StreamError> {
        let send = self.inner.open_uni().await.map_err(StreamError::lost)?;
        let mut stream = SendStream::new(send);
        stream.set_priority(if keyframe {
            priority::VIDEO_KEYFRAME
        } else {
            priority::VIDEO_DELTA
        });
        let remaining = payload_room(raw_header.len());
        stream.write_chunk(raw_header).await?;
        Ok(VideoFrameWriter { stream, remaining })
    }

    /// Waits for the next unidirectional stream the peer opens. Its header
    /// is not read yet: see [`IncomingVideoFrame::read_header`].
    ///
    /// # Errors
    ///
    /// [`ConnectionLost`] when the connection is gone.
    pub async fn accept_video_frame(&self) -> Result<IncomingVideoFrame, ConnectionLost> {
        let recv = self.inner.accept_uni().await.map_err(lost)?;
        Ok(IncomingVideoFrame {
            stream: RecvStream::new(recv, self.inner.clone()),
        })
    }
}

/// How many bytes of payload fit a video frame stream whose header took
/// `header_len` bytes.
fn payload_room(header_len: usize) -> u64 {
    MAX_VIDEO_FRAME_STREAM_LEN.saturating_sub(u64::try_from(header_len).unwrap_or(u64::MAX))
}

/// A bidirectional stream the peer opened, before its type has been read.
#[derive(Debug)]
pub struct IncomingStream {
    send: SendStream,
    recv: RecvStream,
}

impl IncomingStream {
    /// Reads the type of the stream and returns it with the two halves.
    ///
    /// # Errors
    ///
    /// An [`IncomingStreamError`]. The stream has then been reset: a type
    /// this version does not know with `UNKNOWN_STREAM_TYPE`, the control
    /// stream or a video frame stream with `NOT_ALLOWED`. The connection
    /// stays open, and the caller goes on accepting.
    pub async fn accept(self) -> Result<(StreamType, SendStream, RecvStream), IncomingStreamError> {
        let Self { mut send, mut recv } = self;
        let refusal = match read_stream_type(&mut recv).await? {
            Some(Ok(stream_type))
                if stream_type != StreamType::Control
                    && stream_type.direction() == StreamDirection::Bidirectional =>
            {
                send.set_priority(priority::of(stream_type));
                return Ok((stream_type, send, recv));
            }
            Some(Ok(stream_type)) => IncomingStreamError::NotAllowed(stream_type),
            Some(Err(unknown)) => IncomingStreamError::UnknownType(unknown),
            None => IncomingStreamError::Malformed,
        };
        if let Some(code) = refusal.reset_code() {
            send.reset(code);
            recv.stop(code);
        }
        Err(refusal)
    }
}

/// The stream of one outgoing video frame, after its header.
#[derive(Debug)]
pub struct VideoFrameWriter {
    stream: SendStream,
    /// How many bytes of payload the stream may still carry.
    remaining: u64,
}

impl VideoFrameWriter {
    /// Writes the next part of the encoded frame without copying it.
    ///
    /// # Errors
    ///
    /// [`StreamError::TooLarge`] when the stream would exceed the limit of
    /// a video frame stream; it is then reset with `TOO_LARGE`. Otherwise
    /// the stream failed: a viewer or the server stopped it, or the
    /// connection is gone.
    pub async fn write(&mut self, payload: Bytes) -> Result<(), StreamError> {
        let len = u64::try_from(payload.len()).unwrap_or(u64::MAX);
        if len > self.remaining {
            self.stream.reset(StreamResetCode::TooLarge);
            return Err(StreamError::TooLarge {
                limit: MAX_VIDEO_FRAME_STREAM_LEN,
            });
        }
        self.remaining -= len;
        self.stream.write_chunk(payload).await
    }

    /// Ends the frame: the receiver has the whole frame once it has read to
    /// the end of the stream.
    ///
    /// # Errors
    ///
    /// [`StreamError::Closed`] if the stream was finished or reset before.
    pub fn finish(&mut self) -> Result<(), StreamError> {
        self.stream.finish()
    }

    /// Waits until the peer has acknowledged the whole finished frame; see
    /// [`SendStream::acknowledged`].
    ///
    /// # Errors
    ///
    /// As [`SendStream::acknowledged`].
    pub async fn acknowledged(&mut self) -> Result<(), StreamError> {
        self.stream.acknowledged().await
    }

    /// Abandons the frame, for example with `FRAME_DROPPED` when a queued
    /// frame is no longer useful.
    pub fn reset(mut self, code: StreamResetCode) {
        self.stream.reset(code);
    }
}

/// A unidirectional stream the peer opened, before its header has been
/// read.
#[derive(Debug)]
pub struct IncomingVideoFrame {
    stream: RecvStream,
}

impl IncomingVideoFrame {
    /// Reads the header of the frame: the stream type, the track and the
    /// frame header. Exactly those bytes are read; the payload stays in the
    /// stream.
    ///
    /// # Errors
    ///
    /// An [`IncomingStreamError`]. The stream has then been stopped with
    /// the code of that error; the connection stays open.
    pub async fn read_header(self) -> Result<VideoFrameReader, IncomingStreamError> {
        let Self { mut stream } = self;
        match read_video_header(&mut stream).await {
            Ok((header, raw_header)) => Ok(VideoFrameReader {
                header,
                remaining: payload_room(raw_header.len()),
                raw_header,
                stream,
            }),
            Err(error) => {
                if let Some(code) = error.reset_code() {
                    stream.stop(code);
                }
                Err(error)
            }
        }
    }
}

/// Reads the header of a video frame stream and returns it with its bytes
/// as they arrived.
async fn read_video_header(
    stream: &mut RecvStream,
) -> Result<(VideoStreamHeader, Bytes), IncomingStreamError> {
    let mut raw = BytesMut::with_capacity(VideoStreamHeader::MAX_LEN);
    // The lengths are read here; what the bytes mean is decided by the one
    // decoder of the header, below.
    let Some(stream_type) = read_varint(stream, &mut raw).await? else {
        return Err(IncomingStreamError::Malformed);
    };
    match StreamType::from_code(stream_type) {
        Ok(StreamType::VideoFrame) => {}
        Ok(other) => return Err(IncomingStreamError::NotAllowed(other)),
        Err(unknown) => return Err(IncomingStreamError::UnknownType(unknown.0)),
    }
    if read_varint(stream, &mut raw).await?.is_none()
        || !read_exact(stream, &mut raw, VideoFrameHeader::LEN).await?
    {
        return Err(IncomingStreamError::Malformed);
    }
    match VideoStreamHeader::decode(&raw) {
        Ok(Some((header, _))) => Ok((header, raw.freeze())),
        // A track id that does not fit 32 bits.
        Ok(None) | Err(_) => Err(IncomingStreamError::Malformed),
    }
}

/// The stream of one incoming video frame, after its header.
#[derive(Debug)]
pub struct VideoFrameReader {
    header: VideoStreamHeader,
    raw_header: Bytes,
    stream: RecvStream,
    /// How many bytes of payload the stream may still carry.
    remaining: u64,
}

impl VideoFrameReader {
    /// The header of the frame.
    #[must_use]
    pub const fn header(&self) -> &VideoStreamHeader {
        &self.header
    }

    /// The bytes of the header as they arrived, stream type included: what
    /// [`Connection::forward_video_frame`] sends on to a viewer.
    #[must_use]
    pub const fn raw_header(&self) -> &Bytes {
        &self.raw_header
    }

    /// Reads the next part of the encoded frame without copying it. Returns
    /// `None` at the end of the frame. Cancel-safe.
    ///
    /// # Errors
    ///
    /// [`StreamError::TooLarge`] when the stream exceeds the limit of a
    /// video frame stream; it is then stopped with `TOO_LARGE`. Otherwise
    /// the sender reset the stream or the connection is gone.
    pub async fn read_chunk(&mut self) -> Result<Option<Bytes>, StreamError> {
        // One byte more than what is left: enough to notice an excess.
        let room = usize::try_from(self.remaining).unwrap_or(usize::MAX);
        let Some(chunk) = self.stream.read_chunk(room.saturating_add(1)).await? else {
            return Ok(None);
        };
        let len = u64::try_from(chunk.len()).unwrap_or(u64::MAX);
        if len > self.remaining {
            self.stream.stop(StreamResetCode::TooLarge);
            return Err(StreamError::TooLarge {
                limit: MAX_VIDEO_FRAME_STREAM_LEN,
            });
        }
        self.remaining -= len;
        Ok(Some(chunk))
    }

    /// Reads the whole encoded frame into one buffer. Not cancel-safe.
    ///
    /// # Errors
    ///
    /// As [`VideoFrameReader::read_chunk`].
    pub async fn read_payload(mut self) -> Result<Bytes, StreamError> {
        let Some(first) = self.read_chunk().await? else {
            return Ok(Bytes::new());
        };
        let Some(second) = self.read_chunk().await? else {
            // The common case of a small frame: no copy at all.
            return Ok(first);
        };
        let mut payload = BytesMut::with_capacity(first.len() + second.len());
        payload.extend_from_slice(&first);
        payload.extend_from_slice(&second);
        while let Some(chunk) = self.read_chunk().await? {
            payload.extend_from_slice(&chunk);
        }
        Ok(payload.freeze())
    }

    /// Turns the frame away: the sender is asked to stop with `code`, for
    /// example `NOT_ALLOWED` when the session does not publish the track.
    pub fn reject(mut self, code: StreamResetCode) {
        self.stream.stop(code);
    }
}
