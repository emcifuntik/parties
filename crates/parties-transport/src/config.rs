//! The transport profile as configuration
//! (`docs/rust-rewrite/03-protocol-v2.md` section 1).
//!
//! The defaults are the values of the design documents, taken from
//! `parties_proto::limits` wherever a constant exists there. Every value is
//! a field, so that a test can shorten a deadline and an operator's ceiling
//! can lower a buffer; none of them changes what is on the wire.

use core::time::Duration;

use parties_proto::limits::{
    AUTH_DEADLINE, IDLE_TIMEOUT, KEEP_ALIVE_INTERVAL, MAX_BUFFERED_VIDEO_INGRESS,
    MAX_CONTROL_FRAME_LEN_PRE_AUTH, UNI_STREAM_RECEIVE_WINDOW,
};
use parties_proto::version::{ALPN, PROTOCOL_MINOR};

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
