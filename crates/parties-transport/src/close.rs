//! How a connection ends (`docs/architecture/03-protocol-v2.md` section 10).
//!
//! This crate closes a connection only with a [`CloseCode`], and reports
//! the peer's close as one: [`ConnectionLost::ClosedByPeer`]. The reconnect
//! policy of a client keys off that code
//! ([`CloseCode::client_reaction`]), never off an error string.
//!
//! Two closes cannot carry a code of the protocol, because the QUIC layer
//! makes them itself: a connection that ends before the TLS handshake is
//! done, and a peer that breaks QUIC's own rules (for example by opening a
//! stream beyond its limit). Both arrive as [`ConnectionLost::Transport`].

use parties_proto::codes::CloseCode;
use thiserror::Error;

/// Why a connection is gone.
#[derive(Clone, Debug, PartialEq, Eq, Error)]
pub enum ConnectionLost {
    /// The peer closed the connection with a code of the protocol.
    #[error("closed by the peer: {}", .0.name())]
    ClosedByPeer(CloseCode),
    /// The peer closed the connection with a code this version does not
    /// know.
    #[error("closed by the peer with the unknown code {0}")]
    ClosedByPeerUnknown(u64),
    /// This end closed the connection.
    #[error("closed by this end")]
    ClosedLocally,
    /// Nothing arrived for longer than the idle timeout.
    #[error("timed out")]
    TimedOut,
    /// The peer lost the state of the connection, usually because it
    /// restarted.
    #[error("reset by the peer")]
    Reset,
    /// The QUIC or TLS layer ended the connection: `code` is the QUIC
    /// transport error code (RFC 9000 section 20.1), where `0x100` plus a
    /// TLS alert is a TLS failure.
    #[error("transport error {code:#x}: {reason}")]
    Transport {
        /// The QUIC transport error code.
        code: u64,
        /// What the layer that failed said, escaped and truncated when it
        /// comes from the peer.
        reason: String,
        /// Whether the peer's QUIC stack reported the error. Otherwise this
        /// end detected it.
        by_peer: bool,
    },
    /// The peer speaks no QUIC version this end speaks.
    #[error("no common QUIC version")]
    VersionMismatch,
}

impl ConnectionLost {
    /// The close code of the protocol the peer gave, if it gave one.
    #[must_use]
    pub const fn close_code(&self) -> Option<CloseCode> {
        match self {
            Self::ClosedByPeer(code) => Some(*code),
            _ => None,
        }
    }

    /// The TLS alert that ended the connection, if one did (RFC 8446
    /// section 6): for example 120, `no_application_protocol`.
    #[must_use]
    pub fn tls_alert(&self) -> Option<u8> {
        match self {
            Self::Transport { code, .. } => code
                .checked_sub(TLS_ALERT_BASE)
                .and_then(|alert| u8::try_from(alert).ok()),
            _ => None,
        }
    }
}

/// QUIC transport error codes `0x100` to `0x1ff` carry a TLS alert.
const TLS_ALERT_BASE: u64 = 0x100;

/// The longest reason kept from a peer, in characters.
const MAX_REASON_CHARS: usize = 96;

/// A peer's reason as text that is safe to log: escaped and truncated
/// (`docs/architecture/02-target-architecture.md` section 7, "Logging").
fn sanitize(reason: &[u8]) -> String {
    String::from_utf8_lossy(reason)
        .chars()
        .take(MAX_REASON_CHARS)
        .flat_map(char::escape_default)
        .collect()
}

/// Why the QUIC library says a connection is gone, in the terms of the
/// protocol.
pub(crate) fn lost(error: quinn::ConnectionError) -> ConnectionLost {
    use quinn::ConnectionError as E;
    match error {
        E::ApplicationClosed(close) => {
            let raw = close.error_code.into_inner();
            match CloseCode::from_code(raw) {
                Ok(code) => ConnectionLost::ClosedByPeer(code),
                Err(_) => ConnectionLost::ClosedByPeerUnknown(raw),
            }
        }
        E::ConnectionClosed(close) => ConnectionLost::Transport {
            code: u64::from(close.error_code),
            reason: sanitize(&close.reason),
            by_peer: true,
        },
        E::TransportError(error) => ConnectionLost::Transport {
            code: u64::from(error.code),
            reason: error.reason,
            by_peer: false,
        },
        E::LocallyClosed => ConnectionLost::ClosedLocally,
        E::TimedOut => ConnectionLost::TimedOut,
        E::Reset => ConnectionLost::Reset,
        E::VersionMismatch => ConnectionLost::VersionMismatch,
        // Connection identifiers ran out before the connection existed: an
        // internal error of the QUIC layer.
        E::CidsExhausted => ConnectionLost::Transport {
            code: INTERNAL_ERROR,
            reason: "connection identifiers exhausted".to_owned(),
            by_peer: false,
        },
    }
}

/// The QUIC transport error code `INTERNAL_ERROR`.
const INTERNAL_ERROR: u64 = 0x1;

/// Closes `connection` with a code of the protocol. The reason phrase stays
/// empty: the code says everything a peer may know.
pub(crate) fn close(connection: &quinn::Connection, code: CloseCode) {
    connection.close(quinn::VarInt::from_u32(code.code()), &[]);
}
