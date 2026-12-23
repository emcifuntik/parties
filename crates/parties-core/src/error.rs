//! The errors of the engine. The status codes of the wire map to
//! [`RequestError`] here and nowhere else
//! (`docs/architecture/02-target-architecture.md` section 7).

use core::time::Duration;

use parties_identity::handshake::{KdfError, KdfParamsError};
use parties_identity::{Fingerprint, KeyHash, PublicKey, SixWords};
use parties_perm::{Permissions, Rule};
use parties_proto::codes::StreamResetCode;
use parties_proto::limits::RateClass;
use parties_proto::request::RequestKind;
use parties_proto::v2::{self, HierarchyRule, StatusCode};
use parties_store::{StoreError, Timestamp};
use parties_transport::handshake::client::ServerGreeting;
use parties_transport::{ClientHandshakeError, EndpointError, Refusal};
use thiserror::Error;

use crate::engine::SessionId;

/// Why a request did not succeed.
///
/// The first group is what the server answered: one variant per status
/// code of `docs/architecture/03-protocol-v2.md` section 5.1. The `message`
/// of a status is text of the server for logs and developers: untrusted,
/// not for parsing and not for showing as it is. The second group is what
/// went wrong on this end before an answer arrived.
#[derive(Clone, Debug, PartialEq, Eq, Error)]
pub enum RequestError {
    /// A permission is missing, or a hierarchy rule refused.
    #[error("permission denied")]
    PermissionDenied {
        /// The permission bits the member lacks; empty when a rule refused.
        missing: Permissions,
        /// The hierarchy rule that refused, if one did.
        rule: Option<Rule>,
        /// The server's message.
        message: String,
    },
    /// The target does not exist, or the member may not see it.
    #[error("not found")]
    NotFound {
        /// The server's message.
        message: String,
    },
    /// The request is over the budget of its rate class.
    #[error("rate limited: try again in {retry_after:?}")]
    RateLimited {
        /// When to try again.
        retry_after: Duration,
        /// The rate class the request counts against.
        class: RateClass,
    },
    /// The request is malformed or a value failed validation.
    #[error("the server found the request invalid")]
    Invalid {
        /// The server's message.
        message: String,
    },
    /// The object changed since the revision the request was based on, or
    /// the request contradicts the current state.
    #[error("the request conflicts with the current state")]
    Conflict {
        /// The server's message.
        message: String,
    },
    /// A role limit, a quota or a capacity would be exceeded.
    #[error("a limit would be exceeded")]
    LimitExceeded {
        /// The server's message.
        message: String,
    },
    /// The request needs a state the session is not in, for example a
    /// voice channel.
    #[error("the session is not in the state the request needs")]
    FailedPrecondition {
        /// The server's message.
        message: String,
    },
    /// The server does not know this request.
    #[error("the server does not know this request")]
    Unsupported,
    /// The server failed. Nothing was changed.
    #[error("the server failed")]
    Internal {
        /// The server's message.
        message: String,
    },
    /// A status code this version does not know.
    #[error("the server answered with the unknown status {code}")]
    UnknownStatus {
        /// The code on the wire.
        code: i32,
        /// The server's message.
        message: String,
    },

    /// The session is not connected right now.
    #[error("the session is not connected")]
    NotConnected,
    /// The connection was lost before the answer arrived. Whether the
    /// server carried the request out is not known.
    #[error("the connection was lost before the answer arrived")]
    Disconnected,
    /// No answer arrived in time. Whether the server carried the request
    /// out is not known.
    #[error("the server did not answer in time")]
    TimedOut,
    /// Too many requests wait for their answer or for the network; see
    /// [`crate::limits`]. Nothing was sent.
    #[error("too many requests are under way")]
    Busy,
    /// The request does not fit a frame. Nothing was sent.
    #[error("the request is too long for a frame")]
    TooLarge,
    /// A bulk request names more entries than a request may. Nothing was
    /// sent.
    #[error("the request asks for more than a request may")]
    BadRequest,
    /// The server reset the stream of a bulk request.
    #[error("the server reset the stream of the request")]
    Aborted {
        /// The code the server gave, when this version knows it.
        code: Option<StreamResetCode>,
    },
    /// The answer does not hold what the request's result must hold.
    #[error("the answer of the server is malformed")]
    MalformedResponse,
    /// There is no session with this id: it was never there, or it was
    /// disconnected.
    #[error("no such session")]
    NoSuchSession,
}

impl RequestError {
    /// The error a status other than OK stands for. `kind` is the request
    /// that was refused; it names the rate class.
    #[must_use]
    pub fn from_status(status: &v2::Status, kind: RequestKind) -> Self {
        let message = status.message.clone();
        match StatusCode::try_from(status.code) {
            Ok(StatusCode::PermissionDenied) => Self::PermissionDenied {
                missing: Permissions::from_bits_truncate(status.missing_permissions),
                rule: rule_of(status.rule),
                message,
            },
            Ok(StatusCode::NotFound) => Self::NotFound { message },
            Ok(StatusCode::RateLimited) => Self::RateLimited {
                retry_after: Duration::from_millis(u64::from(status.retry_after_ms)),
                class: kind.rate_class(),
            },
            Ok(StatusCode::Invalid) => Self::Invalid { message },
            Ok(StatusCode::Conflict) => Self::Conflict { message },
            Ok(StatusCode::LimitExceeded) => Self::LimitExceeded { message },
            Ok(StatusCode::FailedPrecondition) => Self::FailedPrecondition { message },
            Ok(StatusCode::Unsupported) => Self::Unsupported,
            Ok(StatusCode::Internal) => Self::Internal { message },
            // OK is not an error; a caller that asks anyway gets the code.
            Ok(StatusCode::Ok) | Err(_) => Self::UnknownStatus {
                code: status.code,
                message,
            },
        }
    }

    /// Whether the server answered the request (and refused it), as
    /// opposed to a failure on the way.
    #[must_use]
    pub const fn is_refusal(&self) -> bool {
        matches!(
            self,
            Self::PermissionDenied { .. }
                | Self::NotFound { .. }
                | Self::RateLimited { .. }
                | Self::Invalid { .. }
                | Self::Conflict { .. }
                | Self::LimitExceeded { .. }
                | Self::FailedPrecondition { .. }
                | Self::Unsupported
                | Self::Internal { .. }
                | Self::UnknownStatus { .. }
        )
    }
}

/// The hierarchy rule a status names.
fn rule_of(rule: i32) -> Option<Rule> {
    Some(match HierarchyRule::try_from(rule).ok()? {
        HierarchyRule::Unspecified => return None,
        HierarchyRule::H1 => Rule::H1,
        HierarchyRule::H2 => Rule::H2,
        HierarchyRule::H3 => Rule::H3,
        HierarchyRule::H4 => Rule::H4,
        HierarchyRule::H5 => Rule::H5,
        HierarchyRule::H6 => Rule::H6,
        HierarchyRule::H7 => Rule::H7,
        HierarchyRule::H8 => Rule::H8,
        HierarchyRule::H10 => Rule::H10,
    })
}

/// How the key a server must present is named
/// (`docs/architecture/04-connection-security.md` section 4).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NamedKey {
    /// The whole key: the pin of a party's record, or a key the caller
    /// vouches for ([`ServerRef::with_server_key`](crate::ServerRef::with_server_key)).
    Key(PublicKey),
    /// The 128-bit hash of the key: what a join code, or its link, carries
    /// ([`ServerRef::link`](crate::ServerRef::link)). A server is the one
    /// named exactly when its key has this hash.
    Hash(KeyHash),
}

impl NamedKey {
    /// Whether `key` is the key that is named.
    #[must_use]
    pub fn is(&self, key: &PublicKey) -> bool {
        match self {
            Self::Key(named) => named == key,
            Self::Hash(hash) => hash.matches(key),
        }
    }

    /// The key, when it is named whole.
    #[must_use]
    pub const fn key(&self) -> Option<&PublicKey> {
        match self {
            Self::Key(key) => Some(key),
            Self::Hash(_) => None,
        }
    }

    /// The fingerprint of the key, when it is named whole: a hash names a
    /// key and does not say what its fingerprint is.
    #[must_use]
    pub fn fingerprint(&self) -> Option<Fingerprint> {
        self.key().map(PublicKey::fingerprint)
    }
}

/// A server presented another key than the one the client trusts
/// (`docs/architecture/04-connection-security.md` section 4). There is no
/// way to go on from here in the connect path: trusting the new key is a
/// deliberate action on the party's entry
/// ([`parties_store::Store::repin_party`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct KeyChange {
    /// The key the client trusts: the whole key of a pin or of a caller
    /// who vouched for one, or the hash a join code names it by.
    pub trusted: NamedKey,
    /// The key the server presented.
    pub presented_key: PublicKey,
    /// Since when the pinned key is trusted, when the pin is on record.
    /// `None` when the client had no pin for the party and the key came
    /// with what the user was handed: a join code, or its link.
    pub pinned_at: Option<Timestamp>,
}

impl KeyChange {
    /// Whether the key the server failed to present is the key of a join
    /// code (or its link) and not a pin of the client's own: the code
    /// names another server than the one that answers at its address.
    #[must_use]
    pub const fn came_with_the_code(&self) -> bool {
        self.pinned_at.is_none()
    }

    /// The key the client trusts, when it knows it whole: always for a pin
    /// on record. `None` for the key of a join code, of which the code
    /// holds the hash.
    #[must_use]
    pub const fn pinned_key(&self) -> Option<&PublicKey> {
        self.trusted.key()
    }

    /// The fingerprint of the key the client trusts, when it knows the key
    /// whole.
    #[must_use]
    pub fn pinned(&self) -> Option<Fingerprint> {
        self.trusted.fingerprint()
    }

    /// The fingerprint of the key the server presented.
    #[must_use]
    pub fn presented(&self) -> Fingerprint {
        self.presented_key.fingerprint()
    }

    /// The six words of the key the client trusts, when it knows the key
    /// whole.
    #[must_use]
    pub fn pinned_words(&self) -> Option<SixWords> {
        self.pinned().map(|fingerprint| fingerprint.words())
    }

    /// The six words of the key the server presented.
    #[must_use]
    pub fn presented_words(&self) -> SixWords {
        self.presented().words()
    }
}

/// Why connecting to a server failed.
#[derive(Debug, Error)]
pub enum ConnectError {
    /// The party is not in the list of the client database.
    #[error("the party is not in the list")]
    UnknownParty,
    /// The client has no identity key yet.
    #[error("there is no identity key to sign in with")]
    NoIdentity,
    /// The identity key could not be read: its secret is not on this
    /// device, or the keystore refused.
    #[error("the identity key cannot be used: {0}")]
    Identity(#[source] StoreError),
    /// The client database failed. When this happens after the server
    /// admitted the session, the connection is closed again: a party whose
    /// pin could not be written must not look trusted.
    #[error("the client database failed: {0}")]
    Store(#[source] StoreError),
    /// The address of the server does not resolve.
    #[error("the address of the server does not resolve")]
    Address,
    /// The socket to connect from could not be opened.
    #[error(transparent)]
    Endpoint(#[from] EndpointError),
    /// The server was not reached, or the connection failed before the
    /// handshake of the protocol began.
    #[error(transparent)]
    Unreachable(parties_transport::ConnectError),
    /// The server presented another key than the trusted one: the pin of
    /// the party's record, or the key the join code the user was handed
    /// names by its hash ([`KeyChange::came_with_the_code`]). Nothing was
    /// sent to it: the check is part of the TLS handshake.
    #[error("the server presented another key than the trusted one")]
    KeyChanged(KeyChange),
    /// A join code (or its link) names another key than the one pinned
    /// for the party at that address. Nothing was sent. The pinned key was
    /// held against what the code names, its hash or the whole key; the
    /// fingerprint is for showing the pin.
    #[error("the link names another key than the one trusted for this address")]
    LinkContradictsPin {
        /// The fingerprint of the key the client trusts.
        pinned: Fingerprint,
        /// The key the link names, as it names it.
        link: NamedKey,
    },
    /// The server refused the sign-in. After
    /// [`Refusal::JoinRequired`] the caller asks for a join code or the
    /// password and connects again, with
    /// [`ServerRef::with_server_key`](crate::ServerRef::with_server_key)
    /// so that the user is not asked about the key twice.
    #[error("the server refused: {refusal}")]
    Refused {
        /// Why.
        refusal: Refusal,
        /// What the server announced: its key, its name and what a new
        /// identity needs to become a member.
        server: Box<ServerGreeting>,
    },
    /// The handshake failed.
    #[error(transparent)]
    Handshake(ClientHandshakeError),
    /// The server asks for a password proof with parameters outside the
    /// bounds a client accepts.
    #[error("the server's password parameters are not acceptable: {0}")]
    PasswordParameters(#[from] KdfParamsError),
    /// The key of the join password could not be derived.
    #[error("the join password could not be processed: {0}")]
    Password(#[from] KdfError),
    /// The engine already holds as many sessions as it may.
    #[error("too many sessions")]
    TooManySessions,
    /// The engine already has a session with this server.
    #[error("already connected to this server")]
    AlreadyConnected(SessionId),
    /// The engine is shutting down.
    #[error("the engine is shutting down")]
    ShuttingDown,
}

/// Why an engine could not be made.
#[derive(Debug, Error)]
pub enum EngineError {
    /// [`Engine::new`](crate::Engine::new) was called outside a tokio
    /// runtime, and the configuration names none.
    #[error("there is no tokio runtime to run the sessions on")]
    NoRuntime,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn status(code: StatusCode) -> v2::Status {
        v2::Status {
            code: code as i32,
            message: "why".to_owned(),
            retry_after_ms: 1500,
            missing_permissions: Permissions::KICK_MEMBERS.bits(),
            rule: HierarchyRule::H5 as i32,
        }
    }

    #[test]
    fn every_status_code_has_its_error() {
        let kind = RequestKind::KickMember;
        let why = || "why".to_owned();
        let cases = [
            (
                StatusCode::PermissionDenied,
                RequestError::PermissionDenied {
                    missing: Permissions::KICK_MEMBERS,
                    rule: Some(Rule::H5),
                    message: why(),
                },
            ),
            (
                StatusCode::NotFound,
                RequestError::NotFound { message: why() },
            ),
            (
                StatusCode::RateLimited,
                RequestError::RateLimited {
                    retry_after: Duration::from_millis(1500),
                    class: RateClass::Admin,
                },
            ),
            (
                StatusCode::Invalid,
                RequestError::Invalid { message: why() },
            ),
            (
                StatusCode::Conflict,
                RequestError::Conflict { message: why() },
            ),
            (
                StatusCode::LimitExceeded,
                RequestError::LimitExceeded { message: why() },
            ),
            (
                StatusCode::FailedPrecondition,
                RequestError::FailedPrecondition { message: why() },
            ),
            (StatusCode::Unsupported, RequestError::Unsupported),
            (
                StatusCode::Internal,
                RequestError::Internal { message: why() },
            ),
        ];
        for (code, expected) in cases {
            let error = RequestError::from_status(&status(code), kind);
            assert_eq!(error, expected);
            assert!(error.is_refusal());
        }
    }

    #[test]
    fn an_unknown_status_keeps_its_code() {
        let mut unknown = status(StatusCode::Internal);
        unknown.code = 77;
        assert_eq!(
            RequestError::from_status(&unknown, RequestKind::JoinVoice),
            RequestError::UnknownStatus {
                code: 77,
                message: "why".to_owned()
            }
        );
        assert!(!RequestError::Disconnected.is_refusal());
    }

    #[test]
    fn an_unknown_rule_is_no_rule() {
        assert_eq!(rule_of(0), None);
        assert_eq!(rule_of(9), None);
        assert_eq!(rule_of(10), Some(Rule::H10));
        assert_eq!(rule_of(-4), None);
    }
}
