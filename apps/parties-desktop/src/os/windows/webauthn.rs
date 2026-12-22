//! Passkeys and hardware keys through Windows: the
//! [`Authenticator`] of the window on `webauthn.dll`
//! (`docs/rust-rewrite/13-profiles-access-and-hardware-keys.md`, sections
//! 6.7 and 7.5).
//!
//! What is decided here is plain arithmetic and is tested: which version
//! of its structures a system understands, what a code of the system
//! means, the client data of a request. The calls themselves are in
//! [`super::win32::webauthn`].
//!
//! Every step is logged at INFO: the version of the interface, what was
//! asked (the attachment, the extensions, the versions of the
//! structures), what came back (which extensions, how long the id and the
//! secret are), and a failure with its code and its name. **Never the
//! secret, never the id itself.**
//!
//! # What Windows does not tell
//!
//! Windows explains most failures in its own dialog (no key plugged in, a
//! wrong PIN, a key that is locked) and then reports only that the user
//! closed it. The window can say no more than that. The codes for a wrong
//! and a locked PIN are mapped in case a system reports them.
//!
//! **Nothing of [`SystemAuthenticator`] has run in a test**: a request
//! opens a dialog on the user's screen.

use std::sync::{Arc, Mutex, PoisonError};

use parties_identity::passkey::{self, PrfOutput};
use parties_ui::live::authenticator::{
    Answer, AskCredential, Attachment, Authenticator, AuthenticatorError, Made, NewCredential,
};
use parties_ui::model::KEY_INTERFACE_NEEDED;
use windows_sys::Win32::Foundation::{
    ERROR_CANCELLED, ERROR_NOT_SUPPORTED, ERROR_TIMEOUT, NTE_DEVICE_NOT_FOUND, NTE_EXISTS,
    NTE_NOT_FOUND, NTE_NOT_SUPPORTED, NTE_TOKEN_KEYSET_STORAGE_FULL, NTE_USER_CANCELLED,
    SCARD_W_CHV_BLOCKED, SCARD_W_WRONG_CHV,
};

use super::win32::webauthn::{self as system, Asked, CallError, Cancellation};
use crate::os::SystemWindow;

/// How long the dialog of the system waits for the user, in milliseconds.
/// A PIN, a touch, or a phone that is found over Bluetooth first: five
/// minutes, the lower end of what WebAuthn recommends when the user is
/// verified.
pub const REQUEST_TIMEOUT_MS: u32 = 300_000;

/// The origin the client data names. The client is no web page: this is
/// the relying-party id as an origin.
const ORIGIN: &str = "https://parties.internal";

/// Which of the two requests failed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Operation {
    /// `WebAuthNAuthenticatorMakeCredential`.
    Make,
    /// `WebAuthNAuthenticatorGetAssertion`.
    Ask,
}

/// The code of the system for a Win32 error (`HRESULT_FROM_WIN32`).
const fn from_win32(error: u32) -> i32 {
    ((error & 0xFFFF) | 0x8007_0000).cast_signed()
}

/// What a code of the system means for the user.
///
/// The codes are the ones `WebAuthNGetErrorName` documents, and two of
/// the smart-card codes for a PIN. Everything else keeps its code, which
/// the window shows.
#[must_use]
pub const fn error_of(operation: Operation, code: i32) -> AuthenticatorError {
    const CANCELLED: i32 = from_win32(ERROR_CANCELLED);
    const TIMEOUT: i32 = from_win32(ERROR_TIMEOUT);
    const NOT_SUPPORTED: i32 = from_win32(ERROR_NOT_SUPPORTED);
    match code {
        NTE_USER_CANCELLED | CANCELLED => AuthenticatorError::Cancelled,
        TIMEOUT => AuthenticatorError::Timeout,
        NTE_DEVICE_NOT_FOUND => AuthenticatorError::NoAuthenticator,
        // Nothing on what answered matches the request.
        NTE_NOT_FOUND => match operation {
            Operation::Ask => AuthenticatorError::NoCredential,
            Operation::Make => AuthenticatorError::Failed {
                code: code.cast_unsigned(),
            },
        },
        // The authenticator holds a credential the request excluded.
        NTE_EXISTS => AuthenticatorError::Exists,
        NTE_TOKEN_KEYSET_STORAGE_FULL => AuthenticatorError::Full,
        // It cannot keep a discoverable credential, or cannot verify its
        // user.
        NTE_NOT_SUPPORTED | NOT_SUPPORTED => AuthenticatorError::Unsupported,
        SCARD_W_WRONG_CHV => AuthenticatorError::PinInvalid,
        SCARD_W_CHV_BLOCKED => AuthenticatorError::PinBlocked,
        _ => AuthenticatorError::Failed {
            code: code.cast_unsigned(),
        },
    }
}

/// The version of the options of a new credential that a system with
/// this version of the interface understands (`webauthn.h`, the table of
/// `WEBAUTHN_API_VERSION_*`). A later system takes the latest version
/// this client was built with.
#[must_use]
pub const fn make_options_version(api: u32) -> u32 {
    match api {
        0..=2 => 3,
        3 => 4,
        4 | 5 => 5,
        6 => 6,
        _ => 7,
    }
}

/// The same for the options of a request to a credential.
#[must_use]
pub const fn ask_options_version(api: u32) -> u32 {
    match api {
        0..=2 => 4,
        3 => 5,
        4..=6 => 6,
        _ => 7,
    }
}

/// Base64 of the URL alphabet without padding, as the client data wants
/// its challenge.
fn base64url(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut text = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let group = chunk
            .iter()
            .enumerate()
            .fold(0_u32, |group, (index, byte)| {
                group | (u32::from(*byte) << (16 - 8 * index))
            });
        // One more character than there are bytes.
        for index in 0..=chunk.len() {
            let six = (group >> (18 - 6 * index)) & 0x3F;
            text.push(char::from(ALPHABET[six as usize]));
        }
    }
    text
}

/// The client data of a request, as the JSON a browser would make:
/// `kind` is "webauthn.create" or "webauthn.get".
fn client_data(kind: &str, challenge: &[u8]) -> String {
    format!(
        "{{\"type\":\"{kind}\",\"challenge\":\"{}\",\"origin\":\"{ORIGIN}\",\"crossOrigin\":false}}",
        base64url(challenge)
    )
}

/// The name of a transport of the system, for the log.
const fn transport_name(transport: u32) -> &'static str {
    match transport {
        1 => "usb",
        2 => "nfc",
        4 => "ble",
        16 => "internal",
        32 => "hybrid",
        _ => "other",
    }
}

/// The passkeys and the security keys of Windows.
#[derive(Debug)]
pub struct SystemAuthenticator {
    /// The client's window, which the dialogs of the system belong to.
    window: Arc<SystemWindow>,
    /// The request that is under way, to end it from another thread.
    current: Mutex<Option<Cancellation>>,
}

impl SystemAuthenticator {
    /// Nothing is loaded and nothing is asked until the first request.
    #[must_use]
    pub fn new(window: Arc<SystemWindow>) -> Self {
        Self {
            window,
            current: Mutex::new(None),
        }
    }

    /// The version of the interface, when it is one that can give a
    /// secret.
    fn version() -> Result<u32, AuthenticatorError> {
        let Some(version) = system::api_version() else {
            tracing::info!("this system has no passkey interface (webauthn.dll)");
            return Err(AuthenticatorError::Unavailable);
        };
        if version < KEY_INTERFACE_NEEDED {
            tracing::info!(
                version,
                needed = KEY_INTERFACE_NEEDED,
                "the passkey interface of this system is too old to give a secret"
            );
            return Err(AuthenticatorError::TooOld { version });
        }
        Ok(version)
    }

    /// A request begins: the id it can be ended with.
    fn begin(&self) -> Option<Cancellation> {
        let cancellation = system::new_cancellation();
        *self.current.lock().unwrap_or_else(PoisonError::into_inner) = cancellation;
        cancellation
    }

    /// The request is over.
    fn end(&self) {
        *self.current.lock().unwrap_or_else(PoisonError::into_inner) = None;
    }

    /// Logs why a request failed and says what it means.
    fn failed(operation: Operation, error: &CallError) -> AuthenticatorError {
        match error {
            CallError::Unavailable => AuthenticatorError::Unavailable,
            CallError::Malformed => {
                tracing::info!(
                    ?operation,
                    "the request or its answer did not fit the structures of the system"
                );
                AuthenticatorError::Failed { code: 0 }
            }
            CallError::Failed { code, name } => {
                let means = error_of(operation, *code);
                tracing::info!(
                    ?operation,
                    hresult = format_args!("0x{:08X}", code.cast_unsigned()),
                    name = name.as_str(),
                    ?means,
                    "Windows did not finish the request"
                );
                means
            }
        }
    }
}

impl Authenticator for SystemAuthenticator {
    fn make(&self, request: &NewCredential) -> Result<Made, AuthenticatorError> {
        let api = Self::version()?;
        let options_version = make_options_version(api);
        let cross_platform = request.attachment == Attachment::CrossPlatform;
        let client_data = client_data("webauthn.create", &passkey::new_challenge());
        tracing::info!(
            api,
            options_version,
            attachment = if cross_platform {
                "cross-platform"
            } else {
                "any"
            },
            resident_key = "required",
            user_verification = "required",
            extension_hmac_secret = true,
            extension_prf = options_version >= 6,
            excluded = request.exclude.len(),
            "asking Windows to make a credential"
        );
        let cancellation = self.begin();
        let made = system::make_credential(&system::NewCredential {
            window: self.window.native(),
            relying_party_id: passkey::RELYING_PARTY_ID,
            relying_party_name: passkey::RELYING_PARTY_NAME,
            user_handle: &request.user_handle,
            user_name: &request.user_name,
            client_data: client_data.as_bytes(),
            cross_platform,
            exclude: &request.exclude,
            options_version,
            timeout_ms: REQUEST_TIMEOUT_MS,
            cancellation,
        });
        self.end();
        let made = made.map_err(|error| Self::failed(Operation::Make, &error))?;
        tracing::info!(
            answer_version = made.version,
            credential_id_len = made.credential_id.len(),
            hmac_secret = ?made.hmac_secret,
            prf_enabled = ?made.prf_enabled,
            resident_key = ?made.resident_key,
            transport = made.transport.map(transport_name),
            "Windows made a credential"
        );
        // The system was asked for the PRF and says that the credential
        // has none: asking it for a secret would open one more dialog
        // for nothing.
        if options_version >= 6 && made.prf_enabled == Some(false) && made.hmac_secret != Some(true)
        {
            tracing::info!("the credential was made without the PRF: it cannot hold the key");
            return Err(AuthenticatorError::NoPrf);
        }
        Ok(Made {
            credential_id: made.credential_id,
        })
    }

    fn ask(&self, request: &AskCredential) -> Result<Answer, AuthenticatorError> {
        let api = Self::version()?;
        let options_version = ask_options_version(api);
        let cross_platform = request.attachment == Attachment::CrossPlatform;
        let client_data = client_data("webauthn.get", &passkey::new_challenge());
        tracing::info!(
            api,
            options_version,
            attachment = if cross_platform {
                "cross-platform"
            } else {
                "any"
            },
            user_verification = "required",
            prf_input = "global",
            credential = if request.credential.is_some() {
                "named"
            } else {
                "any"
            },
            "asking Windows for the secret of a credential"
        );
        let cancellation = self.begin();
        let answered = system::get_assertion(&Asked {
            window: self.window.native(),
            relying_party_id: passkey::RELYING_PARTY_ID,
            client_data: client_data.as_bytes(),
            cross_platform,
            allow: request.credential.as_deref(),
            prf_input: passkey::PRF_INPUT,
            options_version,
            timeout_ms: REQUEST_TIMEOUT_MS,
            cancellation,
        });
        self.end();
        let answered = answered.map_err(|error| Self::failed(Operation::Ask, &error))?;
        tracing::info!(
            answer_version = answered.version,
            credential_id_len = answered.credential_id.len(),
            secret_len = ?answered.secret_len,
            transport = answered.transport.map(transport_name),
            "a credential answered"
        );
        let Some(secret) = answered.secret else {
            tracing::info!(
                "the credential answered without a secret of 32 bytes: it has no PRF, or its provider does not give it to Windows"
            );
            return Err(AuthenticatorError::NoPrf);
        };
        Ok(Answer {
            credential_id: answered.credential_id,
            prf: PrfOutput::new(*secret),
        })
    }

    fn cancel(&self) {
        let current = *self.current.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(cancellation) = current {
            tracing::info!("ending the request Windows has open");
            system::cancel(&cancellation);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_code_of_the_system_means_one_thing() {
        let both = [Operation::Make, Operation::Ask];
        for operation in both {
            // The two ways Windows says that the dialog was closed.
            assert_eq!(
                error_of(operation, 0x8009_0036_u32.cast_signed()),
                AuthenticatorError::Cancelled
            );
            assert_eq!(
                error_of(operation, 0x8007_04C7_u32.cast_signed()),
                AuthenticatorError::Cancelled
            );
            assert_eq!(
                error_of(operation, 0x8007_05B4_u32.cast_signed()),
                AuthenticatorError::Timeout
            );
            assert_eq!(
                error_of(operation, 0x8009_0035_u32.cast_signed()),
                AuthenticatorError::NoAuthenticator
            );
            assert_eq!(
                error_of(operation, 0x8009_000F_u32.cast_signed()),
                AuthenticatorError::Exists
            );
            assert_eq!(
                error_of(operation, 0x8009_0023_u32.cast_signed()),
                AuthenticatorError::Full
            );
            assert_eq!(
                error_of(operation, 0x8009_0029_u32.cast_signed()),
                AuthenticatorError::Unsupported
            );
            assert_eq!(
                error_of(operation, 0x8007_0032_u32.cast_signed()),
                AuthenticatorError::Unsupported
            );
            assert_eq!(
                error_of(operation, 0x8010_006B_u32.cast_signed()),
                AuthenticatorError::PinInvalid
            );
            assert_eq!(
                error_of(operation, 0x8010_006C_u32.cast_signed()),
                AuthenticatorError::PinBlocked
            );
            // A code without a meaning of its own keeps its number: a
            // parameter Windows did not take, and anything unknown.
            assert_eq!(
                error_of(operation, 0x8009_0027_u32.cast_signed()),
                AuthenticatorError::Failed { code: 0x8009_0027 }
            );
            assert_eq!(
                error_of(operation, 0x8000_4005_u32.cast_signed()),
                AuthenticatorError::Failed { code: 0x8000_4005 }
            );
        }
        // "Not found" is "no credential of this app" only when one was
        // asked for.
        let not_found = 0x8009_0011_u32.cast_signed();
        assert_eq!(
            error_of(Operation::Ask, not_found),
            AuthenticatorError::NoCredential
        );
        assert_eq!(
            error_of(Operation::Make, not_found),
            AuthenticatorError::Failed { code: 0x8009_0011 }
        );
    }

    /// "No security key found" is said for one code only.
    #[test]
    fn only_a_missing_device_is_no_authenticator() {
        let mut said = 0;
        for code in [
            0x8009_0036_u32,
            0x8007_04C7,
            0x8007_05B4,
            0x8009_0035,
            0x8009_000F,
            0x8009_0023,
            0x8009_0029,
            0x8007_0032,
            0x8010_006B,
            0x8010_006C,
            0x8009_0027,
            0x8009_0011,
            0x8000_4005,
        ] {
            for operation in [Operation::Make, Operation::Ask] {
                if error_of(operation, code.cast_signed()) == AuthenticatorError::NoAuthenticator {
                    assert_eq!(code, 0x8009_0035);
                    said += 1;
                }
            }
        }
        assert_eq!(said, 2);
    }

    #[test]
    fn the_structures_are_the_ones_the_system_understands() {
        // `webauthn.h`: what each version of the interface takes.
        let table = [
            (1, 3, 4),
            (2, 3, 4),
            (3, 4, 5),
            (4, 5, 6),
            (5, 5, 6),
            (6, 6, 6),
            (7, 7, 7),
            // A later system takes what this client was built with.
            (8, 7, 7),
            (9, 7, 7),
            (40, 7, 7),
        ];
        for (api, make, ask) in table {
            assert_eq!(make_options_version(api), make, "{api}");
            assert_eq!(ask_options_version(api), ask, "{api}");
        }
        // The secret is asked through a field of version 6 of the
        // options, which every interface that passes the check has.
        assert!(ask_options_version(KEY_INTERFACE_NEEDED) >= 6);
        assert!(ask_options_version(KEY_INTERFACE_NEEDED - 1) < 6);
        // The PRF of a new credential is asked from version 6.
        assert!(make_options_version(5) < 6);
        assert!(make_options_version(6) >= 6);
    }

    #[test]
    fn base64url_is_the_one_of_the_rfc() {
        // RFC 4648, section 10, without the padding.
        let vectors: [(&[u8], &str); 7] = [
            (b"", ""),
            (b"f", "Zg"),
            (b"fo", "Zm8"),
            (b"foo", "Zm9v"),
            (b"foob", "Zm9vYg"),
            (b"fooba", "Zm9vYmE"),
            (b"foobar", "Zm9vYmFy"),
        ];
        for (bytes, text) in vectors {
            assert_eq!(base64url(bytes), text);
        }
        // The two characters that differ from plain Base64.
        assert_eq!(base64url(&[0xFB, 0xFF]), "-_8");
    }

    #[test]
    fn the_client_data_is_what_a_browser_would_send() {
        assert_eq!(
            client_data("webauthn.get", b"foobar"),
            "{\"type\":\"webauthn.get\",\"challenge\":\"Zm9vYmFy\",\"origin\":\"https://parties.internal\",\"crossOrigin\":false}"
        );
        // The origin is the relying party.
        assert_eq!(ORIGIN, format!("https://{}", passkey::RELYING_PARTY_ID));
    }

    #[test]
    fn a_transport_has_a_name_for_the_log() {
        assert_eq!(transport_name(1), "usb");
        assert_eq!(transport_name(2), "nfc");
        assert_eq!(transport_name(16), "internal");
        assert_eq!(transport_name(32), "hybrid");
        assert_eq!(transport_name(3), "other");
    }
}
