//! The handshake on the control stream
//! (`docs/rust-rewrite/03-protocol-v2.md` section 4).
//!
//! ```text
//! client                                   server
//!   | QUIC + TLS 1.3, ALPN parties/2         |
//!   | pin check on the certificate's key     |
//!   | -- open control stream, Hello -------> |
//!   | <------- HelloAck (identity, proof) -- |
//!   | verify proof, same key as TLS          |
//!   | -- Authenticate (key, signature) ----> |
//!   |                  verify, ask the policy|
//!   | <------------------- AuthResult(ok) -- |   limits raised
//!   | <----------- Ready, in 1 to 16 frames -|
//! ```
//!
//! Every proof covers the TLS exporter of the connection
//! ([`exporter`](parties_identity::handshake::Exporter)), so nothing signed
//! here is worth anything on another connection. The labels and the
//! formulas are those of `parties-identity`; this module only moves the
//! messages and enforces their order.
//!
//! The two sides are [`client`] and [`server`]. What they share is here:
//! the refusals a login can get and the ways a peer can break the
//! handshake.

pub mod client;
pub mod server;

use parties_identity::handshake::{EXPORTER_CONTEXT, EXPORTER_LABEL, EXPORTER_LEN, Exporter};
use parties_proto::frame::FrameError;
use parties_proto::snapshot::SnapshotError;
use parties_proto::v2::{AuthRefusal, AuthRefusalReason};
use thiserror::Error;

use crate::close::ConnectionLost;
use crate::stream::{FrameReadError, FrameWriteError, StreamError};

/// Why a server refused a login: the typed form of `AuthRefusal`
/// (`docs/rust-rewrite/03-protocol-v2.md` section 4.2).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Error)]
pub enum Refusal {
    /// The signature, the proof or the key does not verify.
    #[error("the signature, the proof or the key does not verify")]
    BadSignature,
    /// The identity is not a member, and the join credential is missing or
    /// wrong. This is the one refusal after which the same connection may
    /// try again.
    #[error("a join credential is required")]
    JoinRequired,
    /// The request to join waits for a moderator.
    #[error("the request to join waits for approval")]
    PendingApproval,
    /// The identity or its address is banned.
    #[error("banned")]
    Banned {
        /// When the ban ends, in milliseconds since the Unix epoch; 0 when
        /// it does not end.
        expires_at_ms: u64,
    },
    /// The server has no free session.
    #[error("the server is full")]
    ServerFull,
    /// The member has too many sessions.
    #[error("too many sessions of this member")]
    SessionLimit,
    /// The identity level is below the server's minimum.
    #[error("the identity level is too low")]
    IdentityLevelTooLow,
    /// The server does not speak a minor version this client supports.
    #[error("no common protocol version")]
    UnsupportedVersion,
    /// A reason this version does not know, as its number on the wire.
    #[error("refused for the unknown reason {0}")]
    Unknown(i32),
}

impl Refusal {
    /// Whether the connection stays open for another `Authenticate` after
    /// this refusal, as long as attempts are left. Only
    /// [`Refusal::JoinRequired`]: after any other refusal the server closes
    /// the connection with `AUTH_FAILED`.
    #[must_use]
    pub const fn allows_retry(self) -> bool {
        matches!(self, Self::JoinRequired)
    }

    /// Whether this refusal is a failed authentication, which a server
    /// counts against the address it came from
    /// (`docs/rust-rewrite/04-connection-security.md` section 6.1): a
    /// signature that does not verify, a ban, and a join credential that is
    /// missing or wrong. The other refusals say how the server is, not who
    /// the peer is: a full server, a member with too many sessions, a
    /// request that waits for approval, an identity level, a version. They
    /// must not delay everybody else behind the same address.
    #[must_use]
    pub const fn is_failed_authentication(self) -> bool {
        matches!(
            self,
            Self::BadSignature | Self::Banned { .. } | Self::JoinRequired
        )
    }

    /// The refusal as the message that carries it.
    #[must_use]
    pub fn to_message(self) -> AuthRefusal {
        let (reason, ban_expires_at_ms) = match self {
            Self::BadSignature => (AuthRefusalReason::BadSignature as i32, 0),
            Self::JoinRequired => (AuthRefusalReason::JoinRequired as i32, 0),
            Self::PendingApproval => (AuthRefusalReason::PendingApproval as i32, 0),
            Self::Banned { expires_at_ms } => (AuthRefusalReason::Banned as i32, expires_at_ms),
            Self::ServerFull => (AuthRefusalReason::ServerFull as i32, 0),
            Self::SessionLimit => (AuthRefusalReason::SessionLimit as i32, 0),
            Self::IdentityLevelTooLow => (AuthRefusalReason::IdentityLevelTooLow as i32, 0),
            Self::UnsupportedVersion => (AuthRefusalReason::UnsupportedVersion as i32, 0),
            Self::Unknown(reason) => (reason, 0),
        };
        AuthRefusal {
            reason,
            ban_expires_at_ms,
        }
    }

    /// Reads a refusal a server sent. A reason this version does not know,
    /// the unspecified one included, is kept as [`Refusal::Unknown`].
    #[must_use]
    pub fn from_message(message: &AuthRefusal) -> Self {
        match AuthRefusalReason::try_from(message.reason) {
            Ok(AuthRefusalReason::BadSignature) => Self::BadSignature,
            Ok(AuthRefusalReason::JoinRequired) => Self::JoinRequired,
            Ok(AuthRefusalReason::PendingApproval) => Self::PendingApproval,
            Ok(AuthRefusalReason::Banned) => Self::Banned {
                expires_at_ms: message.ban_expires_at_ms,
            },
            Ok(AuthRefusalReason::ServerFull) => Self::ServerFull,
            Ok(AuthRefusalReason::SessionLimit) => Self::SessionLimit,
            Ok(AuthRefusalReason::IdentityLevelTooLow) => Self::IdentityLevelTooLow,
            Ok(AuthRefusalReason::UnsupportedVersion) => Self::UnsupportedVersion,
            Ok(AuthRefusalReason::Unspecified) | Err(_) => Self::Unknown(message.reason),
        }
    }
}

/// How a peer broke the handshake. The end that notices closes the
/// connection with `PROTOCOL_VIOLATION`.
#[derive(Clone, Debug, PartialEq, Eq, Error)]
pub enum ProtocolViolation {
    /// A frame is longer than the limit before authentication, or does not
    /// decode.
    #[error(transparent)]
    Frame(#[from] FrameError),
    /// The control stream ended in the middle of a frame.
    #[error("the control stream ended in the middle of a frame")]
    TruncatedFrame,
    /// The control stream was finished or reset before the handshake was
    /// over.
    #[error("the control stream ended during the handshake")]
    ControlStreamEnded,
    /// The first stream of the connection is not the control stream.
    #[error("the first stream is not the control stream")]
    NotControlStream,
    /// A message arrived where the handshake expects another one, or a
    /// frame holds no message this version knows.
    #[error("a handshake message arrived out of place")]
    UnexpectedMessage,
    /// `HelloAck` names a protocol minor version above the one `Hello`
    /// offered.
    #[error("the server negotiated a version the client did not offer")]
    BadNegotiation,
    /// The state snapshot is larger than a client accepts.
    #[error(transparent)]
    Snapshot(#[from] SnapshotError),
}

/// Why reading or writing the control stream stopped the handshake: the
/// part the errors of both sides share.
pub(crate) enum Interrupted {
    Violation(ProtocolViolation),
    Connection(ConnectionLost),
    /// A message of this end does not fit its frame.
    TooLong(FrameError),
}

impl From<StreamError> for Interrupted {
    fn from(error: StreamError) -> Self {
        match error {
            StreamError::Connection(lost) => Self::Connection(lost),
            // The peer reset or stopped the one stream the handshake needs.
            _ => Self::Violation(ProtocolViolation::ControlStreamEnded),
        }
    }
}

impl From<FrameReadError> for Interrupted {
    fn from(error: FrameReadError) -> Self {
        match error {
            FrameReadError::Frame(error) => Self::Violation(ProtocolViolation::Frame(error)),
            FrameReadError::Truncated => Self::Violation(ProtocolViolation::TruncatedFrame),
            FrameReadError::Stream(error) => error.into(),
        }
    }
}

impl From<FrameWriteError> for Interrupted {
    fn from(error: FrameWriteError) -> Self {
        match error {
            FrameWriteError::Frame(error) => Self::TooLong(error),
            FrameWriteError::Stream(error) => error.into(),
        }
    }
}

/// The TLS exporter could not be derived. It can be on every connection
/// whose TLS handshake is complete, so this is a defect of the TLS library.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Error)]
#[error("the TLS exporter of the connection is not available")]
pub struct ExporterUnavailable;

/// The channel binding of a connection
/// (`docs/rust-rewrite/03-protocol-v2.md` section 4.1): 32 bytes of the TLS
/// exporter with the label and the empty context of `parties-identity`.
pub(crate) fn exporter(connection: &quinn::Connection) -> Result<Exporter, ExporterUnavailable> {
    let mut value = [0u8; EXPORTER_LEN];
    connection
        .export_keying_material(&mut value, EXPORTER_LABEL, EXPORTER_CONTEXT)
        .map_err(|_| ExporterUnavailable)?;
    Ok(Exporter::from_bytes(value))
}
