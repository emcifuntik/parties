//! Why a command did not succeed, and the exit code that says so.
//!
//! | Code | Meaning |
//! |---|---|
//! | 0 | Done. Also when standard output was closed by its reader |
//! | 1 | Failed on this side: the key file, a file, an answer that cannot be read |
//! | 2 | Bad arguments |
//! | 3 | Could not connect, or the server did not admit the identity |
//! | 4 | Trust refused: the server's key is unknown, or it is not the trusted one. Nothing was sent |
//! | 5 | Refused by the server: a status other than OK, with the missing permissions |
//! | 6 | No answer: the connection was lost or timed out. Whether the request was carried out is not known |

use parties_core::{NamedKey, RequestError};
use parties_identity::{Fingerprint, KeyHash, SixWords};
use serde_json::{Map, Value, json};
use thiserror::Error;

use crate::text::visible;
use crate::values::permission_names;

/// The command was carried out.
pub const EXIT_OK: u8 = 0;
/// Something failed on this side.
pub const EXIT_FAILED: u8 = 1;
/// The arguments do not form a command.
pub const EXIT_USAGE: u8 = 2;
/// The server was not reached, or it did not admit the identity.
pub const EXIT_CONNECT: u8 = 3;
/// The key of the server is not trusted.
pub const EXIT_TRUST: u8 = 4;
/// The server refused the request.
pub const EXIT_REFUSED: u8 = 5;
/// No answer arrived.
pub const EXIT_NO_ANSWER: u8 = 6;

/// Why the key of a server is not trusted. In every case nothing was sent
/// to the server.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TrustFailure {
    /// Nothing vouches for the key the server presented.
    Unknown {
        /// Where the server was reached.
        address: String,
        /// The fingerprint of the key it presented.
        fingerprint: Fingerprint,
        /// Its six words.
        words: SixWords,
    },
    /// The server presented another key than the trusted one.
    Changed {
        /// The fingerprint of the trusted key.
        trusted: Fingerprint,
        /// The six words of the trusted key.
        trusted_words: SixWords,
        /// The fingerprint of the key the server presented.
        presented: Fingerprint,
        /// The six words of the key the server presented.
        presented_words: SixWords,
    },
    /// The server presented another key than the one a join code, or its
    /// link, names by its hash: the client never held that key, and has
    /// no fingerprint of it to show.
    NotTheNamedKey {
        /// The hash by which the code names the key.
        named: KeyHash,
        /// The fingerprint of the key the server presented.
        presented: Fingerprint,
        /// The six words of the key the server presented.
        presented_words: SixWords,
    },
    /// The link names another key than the one on record for the address.
    Contradiction {
        /// The fingerprint of the key on record.
        trusted: Fingerprint,
        /// The key the link names, as it names it.
        link: NamedKey,
    },
    /// `--local`: the server that answers on loopback presented another
    /// key than the one the data directory records. The local token was
    /// not sent.
    LocalMismatch {
        /// Where the server was reached.
        address: String,
        /// The fingerprint of the key the data directory records.
        recorded: Fingerprint,
        /// The fingerprint of the key the server presented.
        presented: Fingerprint,
    },
}

/// Why a command did not succeed.
#[derive(Clone, Debug, PartialEq, Eq, Error)]
pub enum CtlError {
    /// The arguments do not form a command. The text is ready to print.
    #[error("{0}")]
    Usage(String),
    /// Something failed on this side: a file, the identity, an answer that
    /// cannot be read.
    #[error("{0}")]
    Local(String),
    /// The server was not reached, or it did not admit the identity.
    #[error("{message}")]
    Connect {
        /// What kind of failure: `unreachable`, `sign_in_refused`,
        /// `timeout`; for `--local`, `local_unavailable` (no server offers
        /// local access in the data directory).
        kind: &'static str,
        /// A sentence for the user.
        message: String,
        /// Why the server refused the sign-in, by the name of the
        /// protocol; `None` when it was not reached.
        refusal: Option<&'static str>,
    },
    /// The key of the server is not trusted. Nothing was sent.
    #[error("the server's key is not trusted")]
    Trust(TrustFailure),
    /// A request did not succeed: the server refused it, or no answer
    /// arrived.
    #[error("{0}")]
    Request(RequestError),
    /// The state the server sent at the sign-in holds no such object, or
    /// the identity may not see it. Reported as the server's NOT_FOUND:
    /// that state is the server's word.
    #[error("the server has no such {what}, or the identity may not see it")]
    Missing {
        /// What kind of object: `channel`, `role`, `member`.
        what: &'static str,
        /// Its id.
        id: u64,
    },
    /// Standard output was closed by its reader. Not a failure: the
    /// command ends quietly.
    #[error("standard output is closed")]
    OutputClosed,
}

impl From<RequestError> for CtlError {
    fn from(error: RequestError) -> Self {
        Self::Request(error)
    }
}

/// The name of the status a request was refused with, as the protocol
/// writes it; `None` for a failure that is not an answer of the server.
#[must_use]
pub const fn status_name(error: &RequestError) -> Option<&'static str> {
    Some(match error {
        RequestError::PermissionDenied { .. } => "PERMISSION_DENIED",
        RequestError::NotFound { .. } => "NOT_FOUND",
        RequestError::RateLimited { .. } => "RATE_LIMITED",
        RequestError::Invalid { .. } => "INVALID",
        RequestError::Conflict { .. } => "CONFLICT",
        RequestError::LimitExceeded { .. } => "LIMIT_EXCEEDED",
        RequestError::FailedPrecondition { .. } => "FAILED_PRECONDITION",
        RequestError::Unsupported => "UNSUPPORTED",
        RequestError::Internal { .. } => "INTERNAL",
        RequestError::UnknownStatus { .. } => "UNKNOWN",
        RequestError::Aborted { .. } => "ABORTED",
        _ => return None,
    })
}

/// The text the server sent with a status. Untrusted.
fn server_message(error: &RequestError) -> &str {
    match error {
        RequestError::PermissionDenied { message, .. }
        | RequestError::NotFound { message }
        | RequestError::Invalid { message }
        | RequestError::Conflict { message }
        | RequestError::LimitExceeded { message }
        | RequestError::FailedPrecondition { message }
        | RequestError::Internal { message }
        | RequestError::UnknownStatus { message, .. } => message,
        _ => "",
    }
}

impl CtlError {
    /// The exit code of the process.
    #[must_use]
    pub const fn exit_code(&self) -> u8 {
        match self {
            Self::Usage(_) => EXIT_USAGE,
            Self::Local(_) => EXIT_FAILED,
            Self::Connect { .. } => EXIT_CONNECT,
            Self::Trust(_) => EXIT_TRUST,
            Self::Missing { .. } => EXIT_REFUSED,
            Self::Request(error) => {
                if status_name(error).is_some() {
                    EXIT_REFUSED
                } else if matches!(
                    error,
                    RequestError::NotConnected
                        | RequestError::Disconnected
                        | RequestError::TimedOut
                        | RequestError::NoSuchSession
                ) {
                    EXIT_NO_ANSWER
                } else {
                    EXIT_FAILED
                }
            }
            Self::OutputClosed => EXIT_OK,
        }
    }

    /// The kind of the failure, as the JSON form names it.
    #[must_use]
    pub const fn kind(&self) -> &'static str {
        match self {
            Self::Usage(_) => "usage",
            Self::Local(_) => "local",
            Self::Connect { .. } => "connect",
            Self::Trust(_) => "trust",
            Self::Missing { .. } => "refused",
            Self::Request(_) => match self.exit_code() {
                EXIT_REFUSED => "refused",
                EXIT_NO_ANSWER => "no_answer",
                _ => "local",
            },
            Self::OutputClosed => "output_closed",
        }
    }

    /// The failure as lines for a person. Text of the server in it has its
    /// control characters made visible.
    #[must_use]
    pub fn human(&self) -> String {
        match self {
            Self::Usage(text) => text.trim_end().to_owned(),
            Self::Local(message) => format!("error: {message}"),
            Self::Connect { message, .. } => format!("error: {message}"),
            Self::Trust(failure) => trust_text(failure),
            Self::Request(error) => request_text(error),
            Self::Missing { what, id } => format!(
                "error: refused by the server: NOT_FOUND\n  the server has no {what} {id}, or the identity may not see it"
            ),
            Self::OutputClosed => String::new(),
        }
    }

    /// The failure as the JSON object `--json` writes to standard error:
    /// `{"error": {"kind", "exit_code", "message", ...}}`.
    #[must_use]
    pub fn json(&self) -> Value {
        let mut error = Map::new();
        error.insert("kind".to_owned(), json!(self.kind()));
        error.insert("exit_code".to_owned(), json!(self.exit_code()));
        error.insert("message".to_owned(), json!(self.to_string()));
        match self {
            Self::Connect { kind, refusal, .. } => {
                error.insert("reason".to_owned(), json!(kind));
                error.insert("refusal".to_owned(), json!(refusal));
            }
            Self::Trust(failure) => trust_json(failure, &mut error),
            Self::Request(request) => request_json(request, &mut error),
            Self::Missing { .. } => {
                error.insert("status".to_owned(), json!("NOT_FOUND"));
                error.insert("server_message".to_owned(), json!(""));
                error.insert("missing_permissions".to_owned(), json!([]));
                error.insert("rule".to_owned(), Value::Null);
            }
            Self::Usage(_) | Self::Local(_) | Self::OutputClosed => {}
        }
        json!({ "error": error })
    }
}

fn trust_text(failure: &TrustFailure) -> String {
    match failure {
        TrustFailure::Unknown {
            address,
            fingerprint,
            words,
        } => format!(
            "error: the key of the server at {address} is not known, and nothing was sent to it.\n\
             \x20 Six words:   {words}\n\
             \x20 Fingerprint: {fingerprint}\n\
             Compare them with what the server's operator shows. Then either give the server as a\n\
             join code or its link (parties://{address}#h=<key hash>), or run again with\n\
             --trust-on-first-use to trust this key from now on."
        ),
        TrustFailure::Changed {
            trusted,
            trusted_words,
            presented,
            presented_words,
        } => format!(
            "error: the server presented another key than the trusted one, and nothing was sent to it.\n\
             \x20 Trusted:   {trusted_words}\n\
             \x20            {trusted}\n\
             \x20 Presented: {presented_words}\n\
             \x20            {presented}\n\
             Either this is not the server it claims to be, or its key was replaced. Ask its operator."
        ),
        TrustFailure::NotTheNamedKey {
            named,
            presented,
            presented_words,
        } => format!(
            "error: the server presented another key than the one the join code names, and nothing was sent to it.\n\
             \x20 The code:  key hash {named}\n\
             \x20 Presented: {presented_words}\n\
             \x20            {presented}\n\
             Either this is not the server the code was made for, or its key was replaced since. Ask for a new join code."
        ),
        TrustFailure::Contradiction { trusted, link } => format!(
            "error: the link names another key than the one on record for this address, and nothing was sent.\n\
             \x20 On record: {trusted}\n\
             \x20 The link:  {link}\n\
             One of the two is wrong. Ask the server's operator which.",
            link = match link {
                NamedKey::Key(key) => key.fingerprint().to_string(),
                NamedKey::Hash(hash) => format!("key hash {hash}"),
            }
        ),
        TrustFailure::LocalMismatch {
            address,
            recorded,
            presented,
        } => format!(
            "error: the server at {address} presented another key than the one its data directory records, and nothing was sent to it: the local token stays where it is.\n\
             \x20 On record: {recorded}\n\
             \x20 Presented: {presented}\n\
             Another program answers on that address, or this is the data directory of another server."
        ),
    }
}

fn trust_json(failure: &TrustFailure, error: &mut Map<String, Value>) {
    match failure {
        TrustFailure::Unknown {
            address,
            fingerprint,
            words,
        } => {
            error.insert("reason".to_owned(), json!("unknown_key"));
            error.insert("address".to_owned(), json!(address));
            error.insert("fingerprint".to_owned(), json!(fingerprint.to_string()));
            error.insert("words".to_owned(), json!(words.to_string()));
        }
        TrustFailure::Changed {
            trusted,
            trusted_words,
            presented,
            presented_words,
        } => {
            error.insert("reason".to_owned(), json!("key_changed"));
            error.insert("trusted_fingerprint".to_owned(), json!(trusted.to_string()));
            error.insert("trusted_words".to_owned(), json!(trusted_words.to_string()));
            error.insert("fingerprint".to_owned(), json!(presented.to_string()));
            error.insert("words".to_owned(), json!(presented_words.to_string()));
        }
        TrustFailure::NotTheNamedKey {
            named,
            presented,
            presented_words,
        } => {
            error.insert("reason".to_owned(), json!("not_the_named_key"));
            error.insert("named_key_hash".to_owned(), json!(named.to_string()));
            error.insert("fingerprint".to_owned(), json!(presented.to_string()));
            error.insert("words".to_owned(), json!(presented_words.to_string()));
        }
        TrustFailure::Contradiction { trusted, link } => {
            error.insert("reason".to_owned(), json!("link_contradicts_record"));
            error.insert("trusted_fingerprint".to_owned(), json!(trusted.to_string()));
            match link {
                NamedKey::Key(key) => {
                    error.insert(
                        "fingerprint".to_owned(),
                        json!(key.fingerprint().to_string()),
                    );
                }
                NamedKey::Hash(hash) => {
                    error.insert("named_key_hash".to_owned(), json!(hash.to_string()));
                }
            }
        }
        TrustFailure::LocalMismatch {
            address,
            recorded,
            presented,
        } => {
            error.insert("reason".to_owned(), json!("local_key_mismatch"));
            error.insert("address".to_owned(), json!(address));
            error.insert(
                "trusted_fingerprint".to_owned(),
                json!(recorded.to_string()),
            );
            error.insert("fingerprint".to_owned(), json!(presented.to_string()));
        }
    }
}

fn request_text(error: &RequestError) -> String {
    let Some(status) = status_name(error) else {
        return format!("error: {error}");
    };
    let mut text = format!("error: refused by the server: {status}");
    match error {
        RequestError::PermissionDenied { missing, rule, .. } => {
            if !missing.is_empty() {
                text.push_str("\n  missing permissions: ");
                text.push_str(&permission_names(*missing).join(", "));
            }
            if let Some(rule) = rule {
                text.push_str(&format!("\n  hierarchy rule: {rule:?}"));
            }
        }
        RequestError::RateLimited { retry_after, .. } => {
            text.push_str(&format!("\n  try again in {} ms", retry_after.as_millis()));
        }
        RequestError::UnknownStatus { code, .. } => {
            text.push_str(&format!("\n  status code: {code}"));
        }
        _ => {}
    }
    let message = server_message(error);
    if !message.is_empty() {
        text.push_str("\n  the server says: ");
        text.push_str(&visible(message));
    }
    text
}

fn request_json(request: &RequestError, error: &mut Map<String, Value>) {
    let Some(status) = status_name(request) else {
        return;
    };
    error.insert("status".to_owned(), json!(status));
    error.insert("server_message".to_owned(), json!(server_message(request)));
    let (missing, rule) = match request {
        RequestError::PermissionDenied { missing, rule, .. } => (
            permission_names(*missing),
            rule.map(|rule| format!("{rule:?}")),
        ),
        _ => (Vec::new(), None),
    };
    error.insert("missing_permissions".to_owned(), json!(missing));
    error.insert("rule".to_owned(), json!(rule));
    match request {
        RequestError::RateLimited { retry_after, .. } => {
            error.insert(
                "retry_after_ms".to_owned(),
                json!(u64::try_from(retry_after.as_millis()).unwrap_or(u64::MAX)),
            );
        }
        RequestError::UnknownStatus { code, .. } => {
            error.insert("status_code".to_owned(), json!(code));
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use core::time::Duration;

    use parties_identity::SigningKey;
    use parties_perm::{Permissions, Rule};
    use parties_proto::limits::RateClass;

    use super::*;

    fn denied() -> CtlError {
        CtlError::Request(RequestError::PermissionDenied {
            missing: Permissions::KICK_MEMBERS | Permissions::BAN_MEMBERS,
            rule: Some(Rule::H5),
            message: "no\u{1b}[2J".to_owned(),
        })
    }

    #[test]
    fn exit_codes_tell_the_failures_apart() {
        assert_eq!(CtlError::Usage(String::new()).exit_code(), 2);
        assert_eq!(CtlError::Local(String::new()).exit_code(), 1);
        assert_eq!(
            CtlError::Connect {
                kind: "unreachable",
                message: String::new(),
                refusal: None
            }
            .exit_code(),
            3
        );
        let fingerprint = SigningKey::from_seed(&[1; 32]).fingerprint();
        assert_eq!(
            CtlError::Trust(TrustFailure::Contradiction {
                trusted: fingerprint,
                link: NamedKey::Key(SigningKey::from_seed(&[1; 32]).public_key())
            })
            .exit_code(),
            4
        );
        assert_eq!(denied().exit_code(), 5);
        for refused in [
            RequestError::NotFound {
                message: String::new(),
            },
            RequestError::RateLimited {
                retry_after: Duration::from_secs(1),
                class: RateClass::Admin,
            },
            RequestError::Invalid {
                message: String::new(),
            },
            RequestError::Conflict {
                message: String::new(),
            },
            RequestError::LimitExceeded {
                message: String::new(),
            },
            RequestError::FailedPrecondition {
                message: String::new(),
            },
            RequestError::Unsupported,
            RequestError::Internal {
                message: String::new(),
            },
            RequestError::UnknownStatus {
                code: 77,
                message: String::new(),
            },
            RequestError::Aborted { code: None },
        ] {
            assert_eq!(
                CtlError::Request(refused.clone()).exit_code(),
                5,
                "{refused:?}"
            );
            assert_eq!(CtlError::Request(refused).kind(), "refused");
        }
        for lost in [
            RequestError::NotConnected,
            RequestError::Disconnected,
            RequestError::TimedOut,
            RequestError::NoSuchSession,
        ] {
            assert_eq!(CtlError::Request(lost.clone()).exit_code(), 6, "{lost:?}");
            assert_eq!(CtlError::Request(lost).kind(), "no_answer");
        }
        for local in [
            RequestError::Busy,
            RequestError::TooLarge,
            RequestError::BadRequest,
            RequestError::MalformedResponse,
        ] {
            assert_eq!(CtlError::Request(local).exit_code(), 1);
        }
        assert_eq!(CtlError::OutputClosed.exit_code(), 0);
        let missing = CtlError::Missing {
            what: "channel",
            id: 9,
        };
        assert_eq!(missing.exit_code(), 5);
        assert!(missing.human().contains("NOT_FOUND"));
        assert!(missing.human().contains("no channel 9"));
        assert_eq!(missing.json()["error"]["status"], "NOT_FOUND");
        assert_eq!(missing.json()["error"]["kind"], "refused");
    }

    #[test]
    fn a_refusal_names_the_status_and_the_missing_permissions() {
        let text = denied().human();
        assert!(text.contains("PERMISSION_DENIED"));
        assert!(text.contains("missing permissions: KickMembers, BanMembers"));
        assert!(text.contains("hierarchy rule: H5"));
        // The text of the server is shown, not obeyed.
        assert!(text.contains("no\\u{1b}[2J"));
        assert!(!text.contains('\u{1b}'));

        let json = denied().json();
        let error = &json["error"];
        assert_eq!(error["kind"], "refused");
        assert_eq!(error["exit_code"], 5);
        assert_eq!(error["status"], "PERMISSION_DENIED");
        assert_eq!(
            error["missing_permissions"],
            json!(["KickMembers", "BanMembers"])
        );
        assert_eq!(error["rule"], "H5");
        assert_eq!(error["server_message"], "no\u{1b}[2J");
    }

    #[test]
    fn every_refusal_has_the_same_fields_in_json() {
        let json = CtlError::Request(RequestError::NotFound {
            message: "gone".to_owned(),
        })
        .json();
        let error = &json["error"];
        assert_eq!(error["status"], "NOT_FOUND");
        assert_eq!(error["missing_permissions"], json!([]));
        assert_eq!(error["rule"], Value::Null);
        assert_eq!(error["server_message"], "gone");

        let json = CtlError::Request(RequestError::RateLimited {
            retry_after: Duration::from_millis(1500),
            class: RateClass::Admin,
        })
        .json();
        assert_eq!(json["error"]["retry_after_ms"], 1500);

        let json = CtlError::Request(RequestError::TimedOut).json();
        assert_eq!(json["error"]["kind"], "no_answer");
        assert_eq!(json["error"]["exit_code"], 6);
        assert!(json["error"].get("status").is_none());
    }

    #[test]
    fn a_trust_failure_shows_the_words_and_says_nothing_was_sent() {
        let key = SigningKey::from_seed(&[1; 32]);
        let failure = CtlError::Trust(TrustFailure::Unknown {
            address: "voice.example.org:7800".to_owned(),
            fingerprint: key.fingerprint(),
            words: key.fingerprint().words(),
        });
        let text = failure.human();
        assert!(text.contains(&key.fingerprint().words().to_string()));
        assert!(text.contains(&key.fingerprint().to_string()));
        assert!(text.contains("nothing was sent"));
        assert!(text.contains("--trust-on-first-use"));
        let json = failure.json();
        assert_eq!(json["error"]["kind"], "trust");
        assert_eq!(json["error"]["reason"], "unknown_key");
        assert_eq!(json["error"]["exit_code"], 4);
        assert_eq!(
            json["error"]["words"],
            key.fingerprint().words().to_string()
        );

        let other = SigningKey::from_seed(&[2; 32]);
        let changed = CtlError::Trust(TrustFailure::Changed {
            trusted: key.fingerprint(),
            trusted_words: key.fingerprint().words(),
            presented: other.fingerprint(),
            presented_words: other.fingerprint().words(),
        });
        assert!(changed.human().contains("another key"));
        assert_eq!(changed.json()["error"]["reason"], "key_changed");
        assert_eq!(
            changed.json()["error"]["trusted_fingerprint"],
            key.fingerprint().to_string()
        );

        // The key of a join code is known by its hash: that is what is
        // shown, with the key that was presented.
        let named = KeyHash::of(&key.public_key());
        let not_named = CtlError::Trust(TrustFailure::NotTheNamedKey {
            named,
            presented: other.fingerprint(),
            presented_words: other.fingerprint().words(),
        });
        let text = not_named.human();
        assert!(text.contains("another key than the one the join code names"));
        assert!(text.contains("nothing was sent"));
        assert!(text.contains(&format!("key hash {named}")));
        assert!(text.contains(&other.fingerprint().words().to_string()));
        assert_eq!(not_named.exit_code(), 4);
        let json = not_named.json();
        assert_eq!(json["error"]["kind"], "trust");
        assert_eq!(json["error"]["reason"], "not_the_named_key");
        assert_eq!(json["error"]["named_key_hash"], named.to_string());
        assert_eq!(
            json["error"]["fingerprint"],
            other.fingerprint().to_string()
        );
        assert!(json["error"].get("trusted_fingerprint").is_none());

        let contradiction = CtlError::Trust(TrustFailure::Contradiction {
            trusted: other.fingerprint(),
            link: NamedKey::Hash(named),
        });
        assert!(
            contradiction
                .human()
                .contains(&format!("The link:  key hash {named}"))
        );
        assert_eq!(
            contradiction.json()["error"]["named_key_hash"],
            named.to_string()
        );
    }
}
