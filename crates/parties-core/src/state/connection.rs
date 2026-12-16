//! The state of a session's connection, and why a session is not
//! connected.

use core::time::Duration;

use parties_identity::Fingerprint;
use parties_proto::codes::CloseCode;
use parties_transport::Refusal;

/// Where a session's connection stands.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ConnectionState {
    /// Signed in: requests are sent and events arrive.
    Connected,
    /// The connection was lost and the session comes back by itself.
    Reconnecting {
        /// Which attempt comes next, counted from 1.
        attempt: u32,
        /// How long the session waits before that attempt, counted from the
        /// moment this state was published; zero while the attempt runs.
        retry_in: Duration,
    },
    /// The session stays disconnected until
    /// [`Engine::reconnect`](crate::Engine::reconnect) is called.
    Disconnected(DisconnectReason),
}

impl ConnectionState {
    /// Whether requests can be sent right now.
    #[must_use]
    pub const fn is_connected(&self) -> bool {
        matches!(self, Self::Connected)
    }
}

/// Why a session does not come back by itself.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DisconnectReason {
    /// The user disconnected.
    Local,
    /// The server closed the connection with a code after which a client
    /// stays away (`docs/rust-rewrite/03-protocol-v2.md` section 10).
    Closed(CloseCode),
    /// The server closed the connection with a code this version does not
    /// know.
    UnknownClose(u64),
    /// A moderator removed the member; the server said so before it closed
    /// the connection.
    Removed(Removal),
    /// The server refused the sign-in of a reconnect.
    Refused(Refusal),
    /// The server presented another key than the trusted one while
    /// reconnecting.
    KeyChanged {
        /// The fingerprint of the key the server presented.
        presented: Fingerprint,
    },
    /// The server broke the protocol.
    ServerFault,
    /// The server no longer speaks a version of the protocol this client
    /// speaks.
    Incompatible,
    /// The session was signed in several times in a row and lost each time
    /// within seconds, for example because another device signs the same
    /// session in again and again.
    Flapping,
    /// The identity key could not be read from the keystore.
    Identity,
    /// A defect on this end, which trying again would not change.
    Internal,
}

/// How a member was removed from a server.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum RemovalKind {
    /// Kicked: the member may come back.
    Kicked,
    /// Banned.
    Banned,
    /// The member left by themself (`LeaveServer`).
    Left,
    /// A kind this version does not know.
    Other,
}

/// What the server said in `Removed`, just before it closed the
/// connection.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Removal {
    /// Kicked or banned.
    pub kind: RemovalKind,
    /// The moderator's reason. Text of the server: untrusted.
    pub reason: String,
    /// When a ban ends, in milliseconds since the Unix epoch; 0 when it
    /// does not end or for a kick.
    pub ban_expires_at_ms: u64,
}
