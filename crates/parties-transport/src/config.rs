//! The transport profile as configuration
//! (`docs/rust-rewrite/03-protocol-v2.md` section 1).
//!
//! The defaults are the values of the design documents, taken from
//! `parties_proto::limits` wherever a constant exists there. Every value is
//! a field, so that a test can shorten a deadline and an operator's ceiling
//! can lower a buffer; none of them changes what is on the wire.

use core::time::Duration;

use parties_proto::limits::{
    AUTH_DEADLINE, IDLE_TIMEOUT, KEEP_ALIVE_INTERVAL, MAX_BIDI_STREAMS, MAX_BUFFERED_VIDEO_INGRESS,
    MAX_CONTROL_FRAME_LEN_PRE_AUTH, MAX_UNI_STREAMS, UNI_STREAM_RECEIVE_WINDOW,
};
use parties_proto::version::{ALPN, PROTOCOL_MINOR};

use crate::congestion::CongestionControl;

/// How many bytes of datagrams wait to be sent, per connection, before the
/// oldest are dropped (`docs/rust-rewrite/03-protocol-v2.md` section 6.2,
/// "Send queue"; `docs/rust-rewrite/06-server-design.md` section 6.1).
///
/// 32 KiB is roughly 200 ms of eight speakers at 128 kbit/s: 10 frames of
/// 20 ms each, 320 bytes of Opus plus the header, and the 32 bytes the QUIC
/// library counts per queued datagram.
pub const DEFAULT_DATAGRAM_SEND_BUFFER: usize = 32 * 1024;

/// How many bytes of received datagrams wait to be read, per connection,
/// before the oldest are dropped. It is also the largest datagram a peer
/// may send, so it must not go below a full audio datagram.
pub const DEFAULT_DATAGRAM_RECEIVE_BUFFER: usize = 64 * 1024;

/// How many bytes of stream data a connection may have in flight toward the
/// server before it has authenticated: four control frames of the
/// pre-authentication size. With it, the memory an unauthenticated
/// connection can claim is a small constant
/// (`docs/rust-rewrite/04-connection-security.md` section 8, rule 3).
pub const PRE_AUTH_RECEIVE_WINDOW: u64 = 4 * MAX_CONTROL_FRAME_LEN_PRE_AUTH as u64;

/// How long the server waits for a refused client to acknowledge the
/// `AuthResult` before it closes the connection.
pub const DEFAULT_REFUSAL_LINGER: Duration = Duration::from_secs(1);

/// When the loss detection declares a packet lost (RFC 9002 section 6.1):
/// once this many later packets are acknowledged, or once it is this much
/// older than the round-trip time. Larger values tell reordering from loss
/// better and retransmit later.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct LossDetection {
    /// How many later packets must be acknowledged; RFC 9002's
    /// `kPacketThreshold` is 3. At least 3.
    pub packet_threshold: u32,
    /// How much older than the round-trip time a packet must be, in
    /// thousandths; RFC 9002's `kTimeThreshold` is 9/8, 1,125. At least
    /// 1,000.
    pub time_threshold_permille: u16,
}

impl LossDetection {
    /// The values of RFC 9002, which are also the QUIC library's.
    pub const RFC_9002: Self = Self {
        packet_threshold: 3,
        time_threshold_permille: 1125,
    };

    /// The loss detection of [`TransportProfile::media`]: a packet threshold
    /// of 6 and RFC 9002's time threshold. Paths with a few milliseconds of jitter reorder packets;
    /// with a threshold of 3 the test kit's link that loses 2 % had 17 %
    /// declared lost and sent again, with 6 about 4 %
    /// (`docs/rust-rewrite/12-decisions.md`, D-02, 2026-11-14).
    pub const MEDIA: Self = Self {
        packet_threshold: 6,
        time_threshold_permille: 1125,
    };
}

impl Default for LossDetection {
    fn default() -> Self {
        Self::RFC_9002
    }
}

/// What both ends of a connection configure the same way.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TransportProfile {
    /// The ALPN protocol identifiers, most preferred first. The default is
    /// the one token of protocol 2.x. The field exists so that a later
    /// major version can be offered next to this one, and for tests.
    pub alpn_protocols: Vec<Vec<u8>>,
    /// The QUIC idle timeout. The effective timeout of a connection is the
    /// lower of the two sides'.
    pub idle_timeout: Duration,
    /// See [`DEFAULT_DATAGRAM_SEND_BUFFER`].
    pub datagram_send_buffer: usize,
    /// See [`DEFAULT_DATAGRAM_RECEIVE_BUFFER`].
    pub datagram_receive_buffer: usize,
    /// How many bytes one stream may have in flight toward this end. The
    /// default is the receive window of a unidirectional stream, which fits
    /// one video frame; the QUIC library has one value for every kind of
    /// stream.
    pub stream_receive_window: u64,
    /// How many bytes all streams together may have in flight toward this
    /// end once the connection has authenticated. The default is the cap on
    /// buffered video ingress per session.
    pub receive_window: u64,
    /// How many unidirectional streams (video frame streams) the peer may
    /// have open toward this end at once, once the connection has
    /// authenticated. The default is the protocol's limit.
    pub max_uni_streams: u64,
    /// The congestion controller of what this end sends.
    pub congestion_control: CongestionControl,
    /// When a packet this end sent counts as lost.
    pub loss_detection: LossDetection,
}

impl TransportProfile {
    /// The defaults with this crate's controller for live media
    /// ([`CongestionControl::Media`]) and the loss detection measured with it
    /// ([`LossDetection::MEDIA`]). On the test kit's scenarios it passes
    /// nine of ten in every run, where the default passes three; the tenth,
    /// 300 ms with 3 % loss, passed in 11 runs of 15
    /// (`docs/rust-rewrite/12-decisions.md`, D-02, 2026-11-14).
    #[must_use]
    pub fn media() -> Self {
        Self {
            congestion_control: CongestionControl::Media,
            loss_detection: LossDetection::MEDIA,
            ..Self::default()
        }
    }
}

impl Default for TransportProfile {
    fn default() -> Self {
        Self {
            alpn_protocols: vec![ALPN.to_vec()],
            idle_timeout: IDLE_TIMEOUT,
            datagram_send_buffer: DEFAULT_DATAGRAM_SEND_BUFFER,
            datagram_receive_buffer: DEFAULT_DATAGRAM_RECEIVE_BUFFER,
            stream_receive_window: UNI_STREAM_RECEIVE_WINDOW,
            receive_window: MAX_BUFFERED_VIDEO_INGRESS,
            max_uni_streams: MAX_UNI_STREAMS,
            congestion_control: CongestionControl::default(),
            loss_detection: LossDetection::default(),
        }
    }
}

/// The configuration of a server endpoint.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ServerConfig {
    /// What both ends configure the same way.
    pub profile: TransportProfile,
    /// The time from accepting a connection to a successful `AuthResult`.
    /// It covers the TLS handshake too and does not depend on keep-alives.
    pub auth_deadline: Duration,
    /// See [`PRE_AUTH_RECEIVE_WINDOW`]. It also bounds what is buffered for
    /// a connection attempt that has not been accepted yet.
    pub pre_auth_receive_window: u64,
    /// See [`DEFAULT_REFUSAL_LINGER`].
    pub refusal_linger: Duration,
    /// How long an admitted client may take to read `AuthResult` and the
    /// state snapshot. A client that takes longer is closed with
    /// `SLOW_CONSUMER`.
    pub ready_timeout: Duration,
    /// The lowest protocol minor version of a client this server serves. A
    /// client below it gets the refusal `UNSUPPORTED_VERSION` in answer to
    /// its `Hello`.
    pub min_protocol_minor: u32,
    /// How many bidirectional streams an authenticated client may have open
    /// at once: the control stream, bulk requests and file transfers. The
    /// default is the protocol's limit.
    pub max_bidi_streams: u64,
}

impl Default for ServerConfig {
    fn default() -> Self {
        Self {
            profile: TransportProfile::default(),
            auth_deadline: AUTH_DEADLINE,
            pre_auth_receive_window: PRE_AUTH_RECEIVE_WINDOW,
            refusal_linger: DEFAULT_REFUSAL_LINGER,
            ready_timeout: IDLE_TIMEOUT,
            min_protocol_minor: 0,
            max_bidi_streams: MAX_BIDI_STREAMS,
        }
    }
}

/// The configuration of a client endpoint.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ClientConfig {
    /// What both ends configure the same way.
    pub profile: TransportProfile,
    /// How often a QUIC keep-alive is sent on an otherwise silent
    /// connection. Only the client sends them.
    pub keep_alive_interval: Duration,
    /// How long the client waits for each step of connecting: the TLS
    /// handshake, `HelloAck`, and the answer to `Authenticate` with the
    /// state snapshot. The default is the server's deadline to
    /// authenticate: a server that has not answered by then has closed the
    /// connection anyway.
    pub handshake_timeout: Duration,
    /// The protocol minor version put into `Hello`.
    pub protocol_minor: u32,
}

impl Default for ClientConfig {
    fn default() -> Self {
        Self {
            profile: TransportProfile::default(),
            keep_alive_interval: KEEP_ALIVE_INTERVAL,
            handshake_timeout: AUTH_DEADLINE,
            protocol_minor: PROTOCOL_MINOR,
        }
    }
}
