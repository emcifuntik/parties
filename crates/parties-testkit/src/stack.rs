//! The connection a test peer talks through: `parties-transport` as it is,
//! or the same QUIC library configured directly.
//!
//! The kit's server and bots are written once, against [`Conn`] and the
//! stream types here. Behind them is one of two stacks:
//!
//! | [`StackKind`] | What it is | What it can do |
//! |---|---|---|
//! | [`Wrapped`](StackKind::Wrapped) | `parties-transport`: its endpoints, its handshake, its typed streams | Everything later crates will do, with the transport's default congestion controller; reads the connection's statistics |
//! | [`WrappedWith`](StackKind::WrappedWith) | The same, with another of the transport's congestion controllers (`wrapped-media`, `wrapped-bbr`, ...) | As above |
//! | [`Raw`](StackKind::Raw) | Endpoints built on quinn directly, with the transport profile of `parties-transport` copied value by value and no handshake of the protocol | Chooses the congestion controller and reads the connection's statistics |
//!
//! The raw stack exists because the transport spike measured every
//! congestion controller the library offers and fed the send controller
//! with packet loss before `parties-transport` exposed either. It is the
//! same library in the same version, carrying the same bytes: stream types,
//! frame headers, datagrams and control frames are those of `parties-proto`
//! on both stacks. What it leaves out is the handshake of protocol 2.0
//! (`Hello`, `Authenticate`, the state snapshot), which is over before any
//! media flows.

use core::fmt;
use core::net::{Ipv4Addr, SocketAddr};
use core::time::Duration;
use std::sync::Arc;

use parties_identity::SigningKey;
use parties_proto::bytes::{Buf, Bytes, BytesMut};
use parties_proto::codes::{CloseCode, StreamResetCode};
use parties_proto::frame::FrameCodec;
use parties_proto::limits::{
    IDLE_TIMEOUT, KEEP_ALIVE_INTERVAL, MAX_BIDI_STREAMS, MAX_BUFFERED_VIDEO_INGRESS,
    MAX_UNI_STREAMS, MAX_VIDEO_FRAME_STREAM_LEN, UNI_STREAM_RECEIVE_WINDOW,
};
use parties_proto::media::VideoStreamHeader;
use parties_proto::prost::Message;
use parties_proto::stream::StreamType;
use parties_proto::v2::{AuthOk, ClientFrame, JoinPolicy, JoinRequirements, Ready, ServerFrame};
use parties_transport::config::{DEFAULT_DATAGRAM_RECEIVE_BUFFER, DEFAULT_DATAGRAM_SEND_BUFFER};
use parties_transport::handshake::client::{ClientInfo, Login, ServerCheck};
use parties_transport::handshake::server::{Admission, AdmissionRequest, ServerInfo};
use parties_transport::stream::priority;
use parties_transport::{
    ClientConfig, ClientEndpoint, FrameReader, FrameWriter, ReadyFrames, Refusal, ServerConfig,
    ServerEndpoint, ServerIdentity, ServerTrust, TransportProfile,
};
use quinn::crypto::rustls::{QuicClientConfig, QuicServerConfig};
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer, ServerName, UnixTime};
use thiserror::Error;

/// The ALPN token of the raw stack. It is not `parties/2`: the raw stack
/// does not run the handshake of the protocol.
const RAW_ALPN: &[u8] = b"parties-testkit-raw";

/// The name the raw client puts into the TLS handshake. Nothing checks it:
/// trust is the pinned certificate.
const RAW_SERVER_NAME: &str = "localhost";

/// How many bytes the QUIC library counts for a queued datagram besides its
/// payload: the size of its queue entry.
pub const DATAGRAM_QUEUE_OVERHEAD: usize = 4 * size_of::<usize>();

/// A congestion controller of the QUIC library.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum CongestionControl {
    /// CUBIC (RFC 8312): the library's default.
    Cubic,
    /// NewReno (RFC 9002).
    NewReno,
    /// BBR version 1, which the library marks as experimental.
    Bbr,
}

impl CongestionControl {
    /// Every controller the library offers.
    pub const ALL: [Self; 3] = [Self::Cubic, Self::NewReno, Self::Bbr];

    /// A short name, for reports and for the `PARTIES_TESTKIT_STACK`
    /// variable.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Cubic => "cubic",
            Self::NewReno => "newreno",
            Self::Bbr => "bbr",
        }
    }
}

/// Which stack a peer uses. See the [module documentation](self).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum StackKind {
    /// `parties-transport` as it is.
    Wrapped,
    /// `parties-transport` with this congestion controller instead of its
    /// default.
    WrappedWith(parties_transport::CongestionControl),
    /// The QUIC library directly, with this congestion controller.
    Raw(CongestionControl),
}

/// Settings of the raw stack that `parties-transport` does not have: what
/// the spike turns to see what moves a result. `None` leaves the library's
/// default.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RawTuning {
    /// The congestion window a connection starts with, in bytes.
    pub initial_window: Option<u64>,
    /// The round-trip time assumed before the first sample.
    pub initial_rtt: Option<Duration>,
    /// How many bytes of stream data may be buffered unacknowledged.
    pub send_window: Option<u64>,
    /// Ask the peer to acknowledge after this many packets instead of every
    /// second one, and to delay an acknowledgement at most `max_ack_delay`.
    pub ack_eliciting_threshold: Option<u32>,
    /// See `ack_eliciting_threshold`.
    pub max_ack_delay: Option<Duration>,
    /// Whether the library may hand several packets to the operating system
    /// in one call.
    pub segmentation_offload: Option<bool>,
    /// How many later packets must be acknowledged before an earlier one is
    /// declared lost. The library's default is 3 (RFC 9002). Applies to the
    /// wrapped stack too.
    pub packet_threshold: Option<u32>,
    /// How much older than the round-trip time a packet must be before it
    /// is declared lost, in thousandths. RFC 9002 says 1,125. Applies to
    /// the wrapped stack too.
    pub time_threshold_permille: Option<u16>,
    /// How many video frame streams a peer may have open toward this end at
    /// once. The protocol's limit is 64; the C++ line allowed 1024. Applies
    /// to the wrapped stack too.
    pub uni_streams: Option<u64>,
}

/// How a peer's connection is set up.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StackConfig {
    /// Which stack.
    pub kind: StackKind,
    /// How many bytes of datagrams wait to be sent before the oldest are
    /// dropped. The default is that of the transport profile, 32 KiB.
    pub datagram_send_buffer: usize,
    /// Settings of the raw stack; ignored by the wrapped one.
    pub tuning: RawTuning,
}

impl StackConfig {
    /// `parties-transport` with the transport profile's defaults.
    pub const WRAPPED: Self = Self::new(StackKind::Wrapped);

    /// A stack of the given kind with the transport profile's defaults.
    #[must_use]
    pub const fn new(kind: StackKind) -> Self {
        Self {
            kind,
            datagram_send_buffer: DEFAULT_DATAGRAM_SEND_BUFFER,
            tuning: RawTuning {
                initial_window: None,
                initial_rtt: None,
                send_window: None,
                ack_eliciting_threshold: None,
                max_ack_delay: None,
                segmentation_offload: None,
                packet_threshold: None,
                time_threshold_permille: None,
                uni_streams: None,
            },
        }
    }

    /// A short name, for reports: `wrapped`, `wrapped-media`, `raw-cubic`,
    /// `raw-bbr`, ...
    #[must_use]
    pub fn name(&self) -> String {
        match self.kind {
            StackKind::Wrapped => "wrapped".to_owned(),
            StackKind::WrappedWith(controller) => format!("wrapped-{}", controller.name()),
            StackKind::Raw(controller) => format!("raw-{}", controller.name()),
        }
    }

    /// Reads a stack from its short name.
    #[must_use]
    pub fn from_name(name: &str) -> Option<Self> {
        if name == "wrapped" {
            return Some(Self::WRAPPED);
        }
        if let Some(controller) = name.strip_prefix("wrapped-") {
            return parties_transport::CongestionControl::from_name(controller)
                .map(|controller| Self::new(StackKind::WrappedWith(controller)));
        }
        let controller = name.strip_prefix("raw-")?;
        CongestionControl::ALL
            .into_iter()
            .find(|candidate| candidate.name() == controller)
            .map(|controller| Self::new(StackKind::Raw(controller)))
    }

    /// The transport profile of the wrapped stack: the transport's defaults
    /// with this configuration's datagram buffer, controller and tuning.
    /// `wrapped-media` starts from [`TransportProfile::media`], which brings
    /// its own loss detection.
    fn profile(&self) -> TransportProfile {
        let mut profile = match self.kind {
            StackKind::WrappedWith(parties_transport::CongestionControl::Media) => {
                TransportProfile::media()
            }
            StackKind::WrappedWith(controller) => TransportProfile {
                congestion_control: controller,
                ..TransportProfile::default()
            },
            StackKind::Wrapped | StackKind::Raw(_) => TransportProfile::default(),
        };
        profile.datagram_send_buffer = self.datagram_send_buffer;
        if let Some(threshold) = self.tuning.packet_threshold {
            profile.loss_detection.packet_threshold = threshold;
        }
        if let Some(threshold) = self.tuning.time_threshold_permille {
            profile.loss_detection.time_threshold_permille = threshold;
        }
        if let Some(streams) = self.tuning.uni_streams {
            profile.max_uni_streams = streams;
        }
        profile
    }
}

/// Why something on a stack failed. The kit does not act on the cause: a
/// scenario reports it and fails.
#[derive(Clone, Debug, PartialEq, Eq, Error)]
pub enum StackError {
    /// An endpoint could not be created.
    #[error("the endpoint could not be set up: {0}")]
    Endpoint(String),
    /// A client could not connect or sign in.
    #[error("connecting failed: {0}")]
    Connect(String),
    /// The server's side of a handshake failed.
    #[error("the handshake failed: {0}")]
    Handshake(String),
    /// The connection is gone.
    #[error("the connection is gone: {0}")]
    Closed(String),
    /// A stream failed; the connection may still be open.
    #[error("the stream failed: {0}")]
    Stream(String),
    /// A datagram was not queued.
    #[error("the datagram was not queued: {0}")]
    Datagram(String),
    /// The peer sent something that does not decode.
    #[error("the peer broke the protocol: {0}")]
    Protocol(&'static str),
}

fn endpoint_error(error: impl fmt::Display) -> StackError {
    StackError::Endpoint(error.to_string())
}

fn closed(error: impl fmt::Display) -> StackError {
    StackError::Closed(error.to_string())
}

fn stream_error(error: impl fmt::Display) -> StackError {
    StackError::Stream(error.to_string())
}

/// What a connection knows about its path. The wrapped stack knows only the
/// round-trip time.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PathStats {
    /// The smoothed round-trip time.
    pub rtt: Duration,
    /// The smallest round-trip time seen.
    pub min_rtt: Option<Duration>,
    /// Packets sent.
    pub sent_packets: Option<u64>,
    /// Packets the library declared lost.
    pub lost_packets: Option<u64>,
    /// The congestion window, in bytes.
    pub cwnd: Option<u64>,
    /// How often the congestion controller was told of congestion.
    pub congestion_events: Option<u64>,
    /// The media controller's estimate of the bottleneck, in bytes per
    /// second.
    pub bandwidth: Option<u64>,
    /// How often the media controller cut its estimate on a standing
    /// queue, and how often it probed for the round-trip time.
    pub guard_cuts_and_probes: Option<(u64, u64)>,
}

// ---------------------------------------------------------------------------
// The connection
// ---------------------------------------------------------------------------

/// An established connection of either stack. Cloning gives another handle
/// to the same connection.
#[derive(Clone, Debug)]
pub enum Conn {
    /// A connection of `parties-transport`.
    Wrapped(parties_transport::Connection),
    /// A connection of the QUIC library.
    Raw(quinn::Connection),
}

impl Conn {
    /// Queues a datagram that is already encoded. When the send buffer is
    /// full the library drops the oldest queued datagrams to make room.
    ///
    /// # Errors
    ///
    /// [`StackError::Datagram`] when the datagram cannot be sent at all,
    /// [`StackError::Closed`] when the connection is gone.
    pub fn send_datagram(&self, datagram: Bytes) -> Result<(), StackError> {
        match self {
            Self::Wrapped(connection) => connection.send_datagram(datagram).map_err(|error| {
                use parties_transport::SendDatagramError as E;
                match error {
                    E::Connection(lost) => closed(lost),
                    other => StackError::Datagram(other.to_string()),
                }
            }),
            Self::Raw(connection) => connection.send_datagram(datagram).map_err(|error| {
                use quinn::SendDatagramError as E;
                match error {
                    E::ConnectionLost(lost) => closed(lost),
                    other => StackError::Datagram(other.to_string()),
                }
            }),
        }
    }

    /// Waits for the next datagram.
    ///
    /// # Errors
    ///
    /// [`StackError::Closed`] when the connection is gone.
    pub async fn read_datagram(&self) -> Result<Bytes, StackError> {
        match self {
            Self::Wrapped(connection) => connection
                .read_datagram()
                .await
                .map(parties_transport::ReceivedDatagram::into_bytes)
                .map_err(closed),
            Self::Raw(connection) => connection.read_datagram().await.map_err(closed),
        }
    }

    /// How many bytes the datagram send queue can take before it drops the
    /// oldest datagram.
    #[must_use]
    pub fn datagram_send_buffer_space(&self) -> usize {
        match self {
            Self::Wrapped(connection) => connection.datagram_send_buffer_space(),
            Self::Raw(connection) => connection.datagram_send_buffer_space(),
        }
    }

    /// The smoothed round-trip time.
    #[must_use]
    pub fn rtt(&self) -> Duration {
        match self {
            Self::Wrapped(connection) => connection.rtt(),
            Self::Raw(connection) => connection.rtt(),
        }
    }

    /// What the connection knows about its path.
    #[must_use]
    pub fn path_stats(&self) -> PathStats {
        match self {
            Self::Wrapped(connection) => {
                let stats = connection.stats();
                PathStats {
                    rtt: stats.rtt,
                    min_rtt: Some(stats.min_rtt),
                    sent_packets: Some(stats.sent_packets),
                    lost_packets: Some(stats.lost_packets),
                    cwnd: Some(stats.congestion_window),
                    congestion_events: Some(stats.congestion_events),
                    bandwidth: stats.bandwidth_estimate,
                    guard_cuts_and_probes: Some((stats.queue_guard_cuts, stats.round_trip_probes)),
                }
            }
            Self::Raw(connection) => {
                let path = connection.stats().path;
                PathStats {
                    rtt: path.rtt,
                    min_rtt: Some(path.min_rtt),
                    sent_packets: Some(path.sent_packets),
                    lost_packets: Some(path.lost_packets),
                    cwnd: Some(path.cwnd),
                    congestion_events: Some(path.congestion_events),
                    bandwidth: None,
                    guard_cuts_and_probes: None,
                }
            }
        }
    }

    /// Closes the connection.
    pub fn close(&self) {
        match self {
            Self::Wrapped(connection) => connection.close(CloseCode::Normal),
            Self::Raw(connection) => {
                connection.close(quinn::VarInt::from_u32(CloseCode::Normal.code()), &[]);
            }
        }
    }

    /// Whether the connection is gone.
    #[must_use]
    pub fn is_closed(&self) -> bool {
        match self {
            Self::Wrapped(connection) => connection.close_reason().is_some(),
            Self::Raw(connection) => connection.close_reason().is_some(),
        }
    }

    /// Opens the stream of one video frame and writes `raw_header`, the
    /// encoded [`VideoStreamHeader`]. A keyframe gets the higher send
    /// priority. The call waits while the peer allows no more streams.
    ///
    /// # Errors
    ///
    /// A [`StackError`] when the stream or the connection failed.
    pub async fn open_frame(
        &self,
        raw_header: Bytes,
        keyframe: bool,
    ) -> Result<FrameTx, StackError> {
        match self {
            Self::Wrapped(connection) => connection
                .forward_video_frame(raw_header, keyframe)
                .await
                .map(FrameTx::Wrapped)
                .map_err(stream_error),
            Self::Raw(connection) => {
                let stream = connection.open_uni().await.map_err(closed)?;
                let mut stream = RawSend::new(stream);
                stream.set_priority(if keyframe {
                    priority::VIDEO_KEYFRAME
                } else {
                    priority::VIDEO_DELTA
                });
                stream.write(raw_header).await?;
                Ok(FrameTx::Raw(stream))
            }
        }
    }

    /// Waits for the next video frame stream the peer opens. Its header is
    /// not read yet.
    ///
    /// # Errors
    ///
    /// [`StackError::Closed`] when the connection is gone.
    pub async fn accept_frame(&self) -> Result<IncomingFrame, StackError> {
        match self {
            Self::Wrapped(connection) => connection
                .accept_video_frame()
                .await
                .map(IncomingFrame::Wrapped)
                .map_err(closed),
            Self::Raw(connection) => connection
                .accept_uni()
                .await
                .map(IncomingFrame::Raw)
                .map_err(closed),
        }
    }

    /// Opens a bulk stream with the given send priority: a stream that
    /// carries as much as the path takes, for the tests that saturate a
    /// link. Only a client opens these.
    ///
    /// # Errors
    ///
    /// A [`StackError`] when the stream or the connection failed.
    pub async fn open_bulk(&self, send_priority: i32) -> Result<BulkTx, StackError> {
        match self {
            Self::Wrapped(connection) => {
                let (send, recv) = connection
                    .open_stream(StreamType::Bulk)
                    .await
                    .map_err(stream_error)?;
                send.set_priority(send_priority);
                Ok(BulkTx::Wrapped(send, recv))
            }
            Self::Raw(connection) => {
                let (send, recv) = connection.open_bi().await.map_err(closed)?;
                let mut send = RawSend::new(send);
                send.set_priority(send_priority);
                let mut prefix = BytesMut::with_capacity(8);
                StreamType::Bulk.encode(&mut prefix);
                send.write(prefix.freeze()).await?;
                Ok(BulkTx::Raw(send, recv))
            }
        }
    }

    /// Waits for the next bulk stream a client opens.
    ///
    /// # Errors
    ///
    /// A [`StackError`] when the stream or the connection failed.
    pub async fn accept_bulk(&self) -> Result<BulkRx, StackError> {
        match self {
            Self::Wrapped(connection) => {
                let incoming = connection.accept_stream().await.map_err(closed)?;
                let (_, send, recv) = incoming.accept().await.map_err(stream_error)?;
                Ok(BulkRx::Wrapped(send, recv))
            }
            Self::Raw(connection) => {
                let (send, mut recv) = connection.accept_bi().await.map_err(closed)?;
                // The stream type: one byte for every type of the protocol.
                let mut prefix = [0u8; 1];
                recv.read_exact(&mut prefix).await.map_err(stream_error)?;
                Ok(BulkRx::Raw(send, recv))
            }
        }
    }
}

/// A send stream of the raw stack that, like the streams of
/// `parties-transport`, is reset when it is dropped before it was finished:
/// the library would finish it, and a frame cut short by a cancelled task
/// would look complete.
#[derive(Debug)]
pub struct RawSend {
    inner: quinn::SendStream,
    ended: bool,
}

impl RawSend {
    const fn new(inner: quinn::SendStream) -> Self {
        Self {
            inner,
            ended: false,
        }
    }

    fn set_priority(&self, send_priority: i32) {
        let _ = self.inner.set_priority(send_priority);
    }

    async fn write(&mut self, bytes: Bytes) -> Result<(), StackError> {
        self.inner.write_chunk(bytes).await.map_err(stream_error)
    }

    fn finish(&mut self) -> Result<(), StackError> {
        self.ended = true;
        self.inner.finish().map_err(stream_error)
    }

    fn reset(&mut self, code: StreamResetCode) {
        self.ended = true;
        let _ = self.inner.reset(quinn::VarInt::from_u32(code.code()));
    }

    async fn acknowledged(&mut self) -> Result<(), StackError> {
        match self.inner.stopped().await {
            Ok(None) => Ok(()),
            Ok(Some(code)) => Err(StackError::Stream(format!("stopped with {code}"))),
            Err(error) => Err(closed(error)),
        }
    }
}

impl Drop for RawSend {
    fn drop(&mut self) {
        if !self.ended {
            let _ = self
                .inner
                .reset(quinn::VarInt::from_u32(StreamResetCode::Cancelled.code()));
        }
    }
}

/// The stream of one outgoing video frame, after its header.
#[derive(Debug)]
pub enum FrameTx {
    /// A stream of `parties-transport`.
    Wrapped(parties_transport::VideoFrameWriter),
    /// A stream of the QUIC library.
    Raw(RawSend),
}

impl FrameTx {
    /// Writes the next part of the encoded frame without copying it.
    ///
    /// # Errors
    ///
    /// A [`StackError`] when the stream or the connection failed.
    pub async fn write(&mut self, payload: Bytes) -> Result<(), StackError> {
        match self {
            Self::Wrapped(stream) => stream.write(payload).await.map_err(stream_error),
            Self::Raw(stream) => stream.write(payload).await,
        }
    }

    /// Ends the frame.
    ///
    /// # Errors
    ///
    /// [`StackError::Stream`] if the stream was ended before.
    pub fn finish(&mut self) -> Result<(), StackError> {
        match self {
            Self::Wrapped(stream) => stream.finish().map_err(stream_error),
            Self::Raw(stream) => stream.finish(),
        }
    }

    /// Waits until the peer has acknowledged the whole finished frame: the
    /// end of its time as "outstanding bytes".
    ///
    /// # Errors
    ///
    /// A [`StackError`] when the peer stopped the stream instead or the
    /// connection is gone.
    pub async fn acknowledged(&mut self) -> Result<(), StackError> {
        match self {
            Self::Wrapped(stream) => stream.acknowledged().await.map_err(stream_error),
            Self::Raw(stream) => stream.acknowledged().await,
        }
    }

    /// Abandons the frame with `FRAME_DROPPED`: what was not delivered yet
    /// no longer uses the link.
    pub fn abort(self) {
        match self {
            Self::Wrapped(stream) => stream.reset(StreamResetCode::FrameDropped),
            Self::Raw(mut stream) => stream.reset(StreamResetCode::FrameDropped),
        }
    }
}

/// A video frame stream the peer opened, before its header has been read.
#[derive(Debug)]
pub enum IncomingFrame {
    /// A stream of `parties-transport`.
    Wrapped(parties_transport::IncomingVideoFrame),
    /// A stream of the QUIC library.
    Raw(quinn::RecvStream),
}

impl IncomingFrame {
    /// Reads the header of the frame.
    ///
    /// # Errors
    ///
    /// A [`StackError`] when the stream was reset before its header was
    /// complete, or the header does not decode.
    pub async fn read_header(self) -> Result<FrameRx, StackError> {
        match self {
            Self::Wrapped(incoming) => {
                let reader = incoming.read_header().await.map_err(stream_error)?;
                Ok(FrameRx {
                    header: *reader.header(),
                    raw_header: reader.raw_header().clone(),
                    body: FrameBody::Wrapped(reader),
                })
            }
            Self::Raw(mut recv) => {
                // The header has no length of its own: read until it
                // decodes. What was read past it is the start of the
                // payload.
                let mut buffer = BytesMut::with_capacity(VideoStreamHeader::MAX_LEN);
                loop {
                    match VideoStreamHeader::decode(&buffer) {
                        Ok(Some((header, len))) => {
                            let mut buffer = buffer.freeze();
                            let raw_header = buffer.split_to(len);
                            return Ok(FrameRx {
                                header,
                                raw_header,
                                body: FrameBody::Raw {
                                    recv,
                                    prefix: buffer,
                                },
                            });
                        }
                        Ok(None) => {}
                        Err(_) => return Err(StackError::Protocol("a video stream header")),
                    }
                    let room = VideoStreamHeader::MAX_LEN
                        .saturating_sub(buffer.len())
                        .max(1);
                    match recv.read_chunk(room, true).await {
                        Ok(Some(chunk)) => buffer.extend_from_slice(&chunk.bytes),
                        Ok(None) => return Err(StackError::Protocol("a video stream header")),
                        Err(error) => return Err(stream_error(error)),
                    }
                }
            }
        }
    }
}

/// The payload of an incoming frame, still in its stream.
#[derive(Debug)]
enum FrameBody {
    Wrapped(parties_transport::VideoFrameReader),
    Raw {
        recv: quinn::RecvStream,
        /// Payload bytes that were read together with the header.
        prefix: Bytes,
    },
}

/// The stream of one incoming video frame, after its header.
#[derive(Debug)]
pub struct FrameRx {
    header: VideoStreamHeader,
    raw_header: Bytes,
    body: FrameBody,
}

impl FrameRx {
    /// The header of the frame.
    #[must_use]
    pub const fn header(&self) -> &VideoStreamHeader {
        &self.header
    }

    /// The bytes of the header as they arrived: what a server forwards.
    #[must_use]
    pub const fn raw_header(&self) -> &Bytes {
        &self.raw_header
    }

    /// Reads the whole encoded frame.
    ///
    /// # Errors
    ///
    /// A [`StackError`] when the sender reset the stream, the frame is
    /// longer than a video frame stream may be, or the connection is gone.
    pub async fn read_payload(self) -> Result<Bytes, StackError> {
        match self.body {
            FrameBody::Wrapped(reader) => reader.read_payload().await.map_err(stream_error),
            FrameBody::Raw { mut recv, prefix } => {
                let limit = usize::try_from(MAX_VIDEO_FRAME_STREAM_LEN).unwrap_or(usize::MAX);
                let mut payload = BytesMut::from(&prefix[..]);
                loop {
                    let room = limit.saturating_sub(payload.len());
                    match recv.read_chunk(room.saturating_add(1), true).await {
                        Ok(Some(chunk)) if chunk.bytes.len() > room => {
                            let _ = recv
                                .stop(quinn::VarInt::from_u32(StreamResetCode::TooLarge.code()));
                            return Err(StackError::Stream("the frame is too large".to_owned()));
                        }
                        Ok(Some(chunk)) => payload.extend_from_slice(&chunk.bytes),
                        Ok(None) => return Ok(payload.freeze()),
                        Err(error) => return Err(stream_error(error)),
                    }
                }
            }
        }
    }
}

/// The sending half of a bulk stream. The receiving half is kept so that
/// the stream stays whole; nothing is read from it.
#[derive(Debug)]
pub enum BulkTx {
    /// A stream of `parties-transport`.
    Wrapped(parties_transport::SendStream, parties_transport::RecvStream),
    /// A stream of the QUIC library.
    Raw(RawSend, quinn::RecvStream),
}

impl BulkTx {
    /// Writes `bytes`; waits while the transport takes no more.
    ///
    /// # Errors
    ///
    /// A [`StackError`] when the stream or the connection failed.
    pub async fn write(&mut self, bytes: Bytes) -> Result<(), StackError> {
        match self {
            Self::Wrapped(send, _) => send.write_chunk(bytes).await.map_err(stream_error),
            Self::Raw(send, _) => send.write(bytes).await,
        }
    }

    /// Abandons the stream.
    pub fn abort(&mut self) {
        match self {
            Self::Wrapped(send, _) => send.reset(StreamResetCode::Cancelled),
            Self::Raw(send, _) => send.reset(StreamResetCode::Cancelled),
        }
    }
}

/// The receiving half of a bulk stream.
#[derive(Debug)]
pub enum BulkRx {
    /// A stream of `parties-transport`.
    Wrapped(parties_transport::SendStream, parties_transport::RecvStream),
    /// A stream of the QUIC library.
    Raw(quinn::SendStream, quinn::RecvStream),
}

impl BulkRx {
    /// Reads the next bytes of the stream and returns how many there were;
    /// `None` at its end.
    ///
    /// # Errors
    ///
    /// A [`StackError`] when the sender reset the stream or the connection
    /// is gone.
    pub async fn read(&mut self) -> Result<Option<usize>, StackError> {
        const CHUNK: usize = 64 * 1024;
        match self {
            Self::Wrapped(_, recv) => recv
                .read_chunk(CHUNK)
                .await
                .map(|chunk| chunk.map(|bytes| bytes.len()))
                .map_err(stream_error),
            Self::Raw(_, recv) => recv
                .read_chunk(CHUNK, true)
                .await
                .map(|chunk| chunk.map(|chunk| chunk.bytes.len()))
                .map_err(stream_error),
        }
    }
}

// ---------------------------------------------------------------------------
// The control stream
// ---------------------------------------------------------------------------

/// The sending half of the control stream, carrying messages of type `M`.
#[derive(Debug)]
pub enum ControlTx<M> {
    /// The control stream of `parties-transport`.
    Wrapped(FrameWriter<M>),
    /// A bidirectional stream of the QUIC library with the same framing.
    Raw(RawSend),
}

impl<M: Message> ControlTx<M> {
    /// Writes `message` as one frame.
    ///
    /// # Errors
    ///
    /// A [`StackError`] when the stream or the connection failed.
    pub async fn send(&mut self, message: &M) -> Result<(), StackError> {
        match self {
            Self::Wrapped(writer) => writer.send(message).await.map_err(stream_error),
            Self::Raw(stream) => {
                let mut frame = BytesMut::new();
                FrameCodec::CONTROL
                    .encode(message, &mut frame)
                    .map_err(stream_error)?;
                stream.write(frame.freeze()).await
            }
        }
    }
}

/// The receiving half of the control stream, carrying messages of type `M`.
#[derive(Debug)]
pub enum ControlRx<M> {
    /// The control stream of `parties-transport`.
    Wrapped(FrameReader<M>),
    /// A bidirectional stream of the QUIC library with the same framing.
    Raw {
        /// The stream.
        recv: quinn::RecvStream,
        /// What was read and is not a whole frame yet: at most one frame of
        /// the longest size and one read.
        buffer: BytesMut,
    },
}

impl<M: Message + Default> ControlRx<M> {
    /// Reads the next frame; `None` when the stream ended.
    ///
    /// # Errors
    ///
    /// A [`StackError`] when the stream failed or a frame does not decode.
    pub async fn next(&mut self) -> Result<Option<M>, StackError> {
        match self {
            Self::Wrapped(reader) => reader.next().await.map_err(stream_error),
            Self::Raw { recv, buffer } => loop {
                match FrameCodec::CONTROL.decode_message::<M>(buffer) {
                    Ok(Some(message)) => return Ok(Some(message)),
                    Ok(None) => {}
                    Err(_) => return Err(StackError::Protocol("a control frame")),
                }
                match recv.read_chunk(FrameCodec::CONTROL.max_len(), true).await {
                    Ok(Some(chunk)) => buffer.extend_from_slice(&chunk.bytes),
                    Ok(None) if buffer.is_empty() => return Ok(None),
                    Ok(None) => return Err(StackError::Protocol("a control frame")),
                    Err(error) => return Err(stream_error(error)),
                }
            },
        }
    }
}

// ---------------------------------------------------------------------------
// The server's end
// ---------------------------------------------------------------------------

/// The seed of the test server's identity key.
const SERVER_KEY_SEED: [u8; 32] = [0x51; 32];

/// What a client needs to trust the test server.
#[derive(Clone, Debug)]
pub struct ServerPin {
    key: parties_identity::PublicKey,
    certificate: Bytes,
}

/// A session as the server has it after the handshake.
#[derive(Debug)]
pub struct ServerSide {
    /// The connection.
    pub conn: Conn,
    /// The sending half of the control stream: responses and events.
    pub control_tx: ControlTx<ServerFrame>,
    /// The receiving half of the control stream: requests.
    pub control_rx: ControlRx<ClientFrame>,
}

/// The listening end of either stack, on the loopback interface.
#[derive(Debug)]
pub struct Listener {
    inner: ListenerInner,
    address: SocketAddr,
    pin: ServerPin,
}

#[derive(Debug)]
enum ListenerInner {
    Wrapped(ServerEndpoint),
    Raw(quinn::Endpoint),
}

/// A connection attempt the listener accepted, before its handshake.
#[derive(Debug)]
pub struct PendingSession(PendingInner);

#[derive(Debug)]
enum PendingInner {
    Wrapped(parties_transport::Incoming),
    Raw(quinn::Incoming),
}

fn varint(value: u64) -> Result<quinn::VarInt, StackError> {
    quinn::VarInt::from_u64(value).map_err(endpoint_error)
}

/// Which end a raw transport configuration is for.
#[derive(Clone, Copy, PartialEq, Eq)]
enum RawSide {
    Server,
    Client,
}

/// The transport profile of `parties-transport`
/// (`crates/parties-transport/src/endpoint.rs`) for an authenticated
/// connection, value by value, plus the congestion controller.
fn raw_transport(
    config: &StackConfig,
    controller: CongestionControl,
    side: RawSide,
) -> Result<quinn::TransportConfig, StackError> {
    let mut transport = quinn::TransportConfig::default();
    let idle = quinn::IdleTimeout::try_from(IDLE_TIMEOUT).map_err(endpoint_error)?;
    transport
        .max_idle_timeout(Some(idle))
        .stream_receive_window(varint(UNI_STREAM_RECEIVE_WINDOW)?)
        .receive_window(varint(MAX_BUFFERED_VIDEO_INGRESS)?)
        .datagram_receive_buffer_size(Some(DEFAULT_DATAGRAM_RECEIVE_BUFFER))
        .datagram_send_buffer_size(config.datagram_send_buffer)
        .max_concurrent_uni_streams(varint(
            config.tuning.uni_streams.unwrap_or(MAX_UNI_STREAMS),
        )?);
    match side {
        RawSide::Server => {
            transport.max_concurrent_bidi_streams(varint(MAX_BIDI_STREAMS)?);
        }
        RawSide::Client => {
            transport
                .keep_alive_interval(Some(KEEP_ALIVE_INTERVAL))
                .max_concurrent_bidi_streams(quinn::VarInt::from_u32(0));
        }
    }

    let tuning = &config.tuning;
    match controller {
        CongestionControl::Cubic => {
            let mut cubic = quinn::congestion::CubicConfig::default();
            if let Some(window) = tuning.initial_window {
                cubic.initial_window(window);
            }
            transport.congestion_controller_factory(Arc::new(cubic));
        }
        CongestionControl::NewReno => {
            let mut reno = quinn::congestion::NewRenoConfig::default();
            if let Some(window) = tuning.initial_window {
                reno.initial_window(window);
            }
            transport.congestion_controller_factory(Arc::new(reno));
        }
        CongestionControl::Bbr => {
            let mut bbr = quinn::congestion::BbrConfig::default();
            if let Some(window) = tuning.initial_window {
                bbr.initial_window(window);
            }
            transport.congestion_controller_factory(Arc::new(bbr));
        }
    }
    if let Some(rtt) = tuning.initial_rtt {
        transport.initial_rtt(rtt);
    }
    if let Some(window) = tuning.send_window {
        transport.send_window(window);
    }
    if tuning.ack_eliciting_threshold.is_some() || tuning.max_ack_delay.is_some() {
        let mut acks = quinn::AckFrequencyConfig::default();
        if let Some(threshold) = tuning.ack_eliciting_threshold {
            acks.ack_eliciting_threshold(quinn::VarInt::from_u32(threshold));
        }
        acks.max_ack_delay(tuning.max_ack_delay);
        transport.ack_frequency_config(Some(acks));
    }
    if let Some(offload) = tuning.segmentation_offload {
        transport.enable_segmentation_offload(offload);
    }
    if let Some(threshold) = tuning.packet_threshold {
        transport.packet_threshold(threshold);
    }
    if let Some(permille) = tuning.time_threshold_permille {
        transport.time_threshold(f32::from(permille) / 1000.0);
    }
    Ok(transport)
}

/// The TLS provider of both stacks.
fn provider() -> Arc<rustls::crypto::CryptoProvider> {
    Arc::new(rustls::crypto::ring::default_provider())
}

/// The PKCS #8 form (RFC 8410) of an Ed25519 key given by its seed.
fn ed25519_pkcs8(seed: &[u8; 32]) -> Vec<u8> {
    const PREFIX: [u8; 16] = [
        0x30, 0x2e, 0x02, 0x01, 0x00, 0x30, 0x05, 0x06, 0x03, 0x2b, 0x65, 0x70, 0x04, 0x22, 0x04,
        0x20,
    ];
    let mut der = PREFIX.to_vec();
    der.extend_from_slice(seed);
    der
}

impl Listener {
    /// Binds a socket on the loopback interface, with a port the system
    /// picks, and starts listening. Must be called inside the runtime that
    /// will drive the endpoint.
    ///
    /// # Errors
    ///
    /// [`StackError::Endpoint`] when the endpoint cannot be created.
    pub fn bind(config: &StackConfig) -> Result<Self, StackError> {
        let loopback = SocketAddr::from((Ipv4Addr::LOCALHOST, 0));
        let identity =
            ServerIdentity::self_signed(Arc::new(SigningKey::from_seed(&SERVER_KEY_SEED)))
                .map_err(endpoint_error)?;
        let pin = ServerPin {
            key: *identity.public_key(),
            certificate: Bytes::copy_from_slice(identity.certificate_der()),
        };
        let inner = match config.kind {
            StackKind::Wrapped | StackKind::WrappedWith(_) => {
                let server_config = ServerConfig {
                    profile: config.profile(),
                    ..ServerConfig::default()
                };
                ListenerInner::Wrapped(
                    ServerEndpoint::bind(loopback, identity, server_config)
                        .map_err(endpoint_error)?,
                )
            }
            StackKind::Raw(controller) => {
                let certificate = CertificateDer::from(pin.certificate.to_vec());
                let key =
                    PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(ed25519_pkcs8(&SERVER_KEY_SEED)));
                let mut tls = rustls::ServerConfig::builder_with_provider(provider())
                    .with_protocol_versions(&[&rustls::version::TLS13])
                    .map_err(endpoint_error)?
                    .with_no_client_auth()
                    .with_single_cert(vec![certificate], key)
                    .map_err(endpoint_error)?;
                tls.alpn_protocols = vec![RAW_ALPN.to_vec()];
                let crypto = QuicServerConfig::try_from(tls).map_err(endpoint_error)?;
                let mut server = quinn::ServerConfig::with_crypto(Arc::new(crypto));
                server.transport_config(Arc::new(raw_transport(
                    config,
                    controller,
                    RawSide::Server,
                )?));
                ListenerInner::Raw(
                    quinn::Endpoint::server(server, loopback).map_err(endpoint_error)?,
                )
            }
        };
        let address = match &inner {
            ListenerInner::Wrapped(endpoint) => endpoint.local_addr(),
            ListenerInner::Raw(endpoint) => endpoint.local_addr(),
        }
        .map_err(endpoint_error)?;
        Ok(Self {
            inner,
            address,
            pin,
        })
    }

    /// The address the listener is bound to.
    #[must_use]
    pub const fn local_addr(&self) -> SocketAddr {
        self.address
    }

    /// What a client needs to trust this server.
    #[must_use]
    pub fn pin(&self) -> ServerPin {
        self.pin.clone()
    }

    /// Waits for the next connection attempt; `None` once the endpoint is
    /// closed.
    pub async fn accept(&self) -> Option<PendingSession> {
        match &self.inner {
            ListenerInner::Wrapped(endpoint) => endpoint
                .accept()
                .await
                .map(|incoming| PendingSession(PendingInner::Wrapped(incoming))),
            ListenerInner::Raw(endpoint) => endpoint
                .accept()
                .await
                .map(|incoming| PendingSession(PendingInner::Raw(incoming))),
        }
    }

    /// Closes every connection and stops listening.
    pub fn close(&self) {
        match &self.inner {
            ListenerInner::Wrapped(endpoint) => endpoint.close(CloseCode::ServerShutdown),
            ListenerInner::Raw(endpoint) => endpoint.close(
                quinn::VarInt::from_u32(CloseCode::ServerShutdown.code()),
                &[],
            ),
        }
    }
}

impl PendingSession {
    /// Runs the server's side of the handshake and admits the client as
    /// user and session `id`. The test server admits everyone.
    ///
    /// # Errors
    ///
    /// [`StackError::Handshake`] when the handshake failed.
    pub async fn handshake(self, id: u64) -> Result<ServerSide, StackError> {
        let failed = |error: &dyn fmt::Display| StackError::Handshake(error.to_string());
        match self.0 {
            PendingInner::Wrapped(incoming) => {
                let info = ServerInfo::new(
                    "parties-testkit",
                    JoinRequirements {
                        policy: JoinPolicy::Open.into(),
                        ..JoinRequirements::default()
                    },
                )
                .map_err(|error| failed(&error))?;
                let mut policy = |_request: AdmissionRequest| async move {
                    let ok = AuthOk {
                        user_id: id,
                        session_id: id,
                        picture_wanted: false,
                    };
                    match ReadyFrames::split(Ready::default()) {
                        Ok(ready) => Admission::admit(ok, ready),
                        Err(_) => Admission::Refuse(Refusal::ServerFull),
                    }
                };
                let session = incoming
                    .accept()
                    .handshake(&info, &mut policy)
                    .await
                    .map_err(|error| failed(&error))?;
                Ok(ServerSide {
                    conn: Conn::Wrapped(session.connection),
                    control_tx: ControlTx::Wrapped(session.control_tx),
                    control_rx: ControlRx::Wrapped(session.control_rx),
                })
            }
            PendingInner::Raw(incoming) => {
                let connection = incoming.await.map_err(|error| failed(&error))?;
                // The client's first stream is the control stream.
                let (send, mut recv) = connection
                    .accept_bi()
                    .await
                    .map_err(|error| failed(&error))?;
                let mut prefix = [0u8; 1];
                recv.read_exact(&mut prefix)
                    .await
                    .map_err(|error| failed(&error))?;
                let send = RawSend::new(send);
                send.set_priority(priority::CONTROL);
                Ok(ServerSide {
                    conn: Conn::Raw(connection),
                    control_tx: ControlTx::Raw(send),
                    control_rx: ControlRx::Raw {
                        recv,
                        buffer: BytesMut::new(),
                    },
                })
            }
        }
    }
}

// ---------------------------------------------------------------------------
// The client's end
// ---------------------------------------------------------------------------

/// A session as a client has it after the handshake.
#[derive(Debug)]
pub struct ClientSide {
    /// The connection.
    pub conn: Conn,
    /// The sending half of the control stream: requests.
    pub control_tx: ControlTx<ClientFrame>,
    /// The receiving half of the control stream: responses and events.
    pub control_rx: ControlRx<ServerFrame>,
    /// The endpoint: keep it for as long as the session is used.
    pub endpoint: ClientEndpointGuard,
}

/// The endpoint a client session was made on. It does nothing but live.
#[derive(Debug)]
pub struct ClientEndpointGuard(#[allow(dead_code)] ClientEndpointHandle);

#[derive(Debug)]
enum ClientEndpointHandle {
    Wrapped(#[allow(dead_code)] ClientEndpoint),
    Raw(#[allow(dead_code)] quinn::Endpoint),
}

/// Accepts exactly the pinned certificate: the raw stack's stand-in for the
/// pin check of `parties-transport`.
#[derive(Debug)]
struct PinnedCertificate {
    certificate: Bytes,
    provider: Arc<rustls::crypto::CryptoProvider>,
}

impl rustls::client::danger::ServerCertVerifier for PinnedCertificate {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp_response: &[u8],
        _now: UnixTime,
    ) -> Result<rustls::client::danger::ServerCertVerified, rustls::Error> {
        if end_entity.as_ref() == &self.certificate[..] {
            Ok(rustls::client::danger::ServerCertVerified::assertion())
        } else {
            Err(rustls::Error::General(
                "the server's certificate is not the pinned one".to_owned(),
            ))
        }
    }

    fn verify_tls12_signature(
        &self,
        _message: &[u8],
        _cert: &CertificateDer<'_>,
        _dss: &rustls::DigitallySignedStruct,
    ) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        Err(rustls::Error::General("TLS 1.2 is not spoken".to_owned()))
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &rustls::DigitallySignedStruct,
    ) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls13_signature(
            message,
            cert,
            dss,
            &self.provider.signature_verification_algorithms,
        )
    }

    fn supported_verify_schemes(&self) -> Vec<rustls::SignatureScheme> {
        self.provider
            .signature_verification_algorithms
            .supported_schemes()
    }
}

/// Connects to `server` (the server itself or a relay in front of it),
/// trusting `pin`, and signs in with the identity key of `user_seed`.
/// Must be called inside the runtime that will drive the endpoint.
///
/// # Errors
///
/// [`StackError::Connect`] when the connection or the sign-in failed.
pub async fn connect(
    config: &StackConfig,
    server: SocketAddr,
    pin: &ServerPin,
    user_seed: u8,
) -> Result<ClientSide, StackError> {
    let failed = |error: &dyn fmt::Display| StackError::Connect(error.to_string());
    let loopback = SocketAddr::from((Ipv4Addr::LOCALHOST, 0));
    match config.kind {
        StackKind::Wrapped | StackKind::WrappedWith(_) => {
            let client_config = ClientConfig {
                profile: config.profile(),
                ..ClientConfig::default()
            };
            let endpoint =
                ClientEndpoint::bind(loopback, client_config).map_err(|error| failed(&error))?;
            let check = endpoint
                .connect(server, &ServerTrust::pinned(pin.key))
                .await
                .map_err(|error| failed(&error))?;
            let ServerCheck::Trusted(trusted) = check else {
                return Err(StackError::Connect("the pinned key is unknown".to_owned()));
            };
            let greeted = trusted
                .hello(&ClientInfo {
                    name: "parties-testkit".to_owned(),
                    version: "0".to_owned(),
                    platform: "loopback".to_owned(),
                })
                .await
                .map_err(|error| failed(&error))?;
            let user_key = SigningKey::from_seed(&[user_seed; 32]);
            let session = greeted
                .authenticate(&user_key, &Login::default())
                .await
                .map_err(|error| failed(&error))?
                .accepted()
                .map_err(|error| failed(&error))?;
            Ok(ClientSide {
                conn: Conn::Wrapped(session.connection),
                control_tx: ControlTx::Wrapped(session.control_tx),
                control_rx: ControlRx::Wrapped(session.control_rx),
                endpoint: ClientEndpointGuard(ClientEndpointHandle::Wrapped(endpoint)),
            })
        }
        StackKind::Raw(controller) => {
            let provider = provider();
            let verifier = PinnedCertificate {
                certificate: pin.certificate.clone(),
                provider: Arc::clone(&provider),
            };
            let mut tls = rustls::ClientConfig::builder_with_provider(provider)
                .with_protocol_versions(&[&rustls::version::TLS13])
                .map_err(|error| failed(&error))?
                .dangerous()
                .with_custom_certificate_verifier(Arc::new(verifier))
                .with_no_client_auth();
            tls.alpn_protocols = vec![RAW_ALPN.to_vec()];
            let crypto = QuicClientConfig::try_from(tls).map_err(|error| failed(&error))?;
            let mut client = quinn::ClientConfig::new(Arc::new(crypto));
            client.transport_config(Arc::new(raw_transport(
                config,
                controller,
                RawSide::Client,
            )?));
            let endpoint = quinn::Endpoint::client(loopback).map_err(|error| failed(&error))?;
            let connection = endpoint
                .connect_with(client, server, RAW_SERVER_NAME)
                .map_err(|error| failed(&error))?
                .await
                .map_err(|error| failed(&error))?;
            // The first stream is the control stream, as in the protocol.
            let (send, recv) = connection.open_bi().await.map_err(|error| failed(&error))?;
            let mut send = RawSend::new(send);
            send.set_priority(priority::CONTROL);
            let mut prefix = BytesMut::with_capacity(8);
            StreamType::Control.encode(&mut prefix);
            debug_assert_eq!(prefix.remaining(), 1);
            send.write(prefix.freeze()).await?;
            Ok(ClientSide {
                conn: Conn::Raw(connection),
                control_tx: ControlTx::Raw(send),
                control_rx: ControlRx::Raw {
                    recv,
                    buffer: BytesMut::new(),
                },
                endpoint: ClientEndpointGuard(ClientEndpointHandle::Raw(endpoint)),
            })
        }
    }
}
