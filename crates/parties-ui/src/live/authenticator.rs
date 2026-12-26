//! The seam to the passkeys and the security keys of the system.
//!
//! An identity key can be kept in a passkey or on a hardware key
//! (`docs/architecture/13-profiles-access-and-hardware-keys.md` sections
//! 6.7 and 7). Either way the key is derived from 32 secret bytes a FIDO2
//! credential gives for a fixed input: the PRF extension of WebAuthn, CTAP
//! `hmac-secret`. What must be the same on every system (the relying-party
//! id, the input, the derivation) is in [`parties_identity::passkey`]. What
//! differs is how the system is asked, and that is this trait: the shell
//! gives the core an implementation over the interface of its system
//! ([`LiveOptions::authenticator`](super::LiveOptions::authenticator)), and
//! the tests give it [`FakeAuthenticator`].
//!
//! Both calls block until the user has answered. The core calls them on a
//! thread that may block, one at a time, and only after the user asked for
//! it with a click: never on its own at start.
//!
//! # Who speaks with the user
//!
//! Where the system has a dialog for its keys (Windows), that dialog does:
//! the implementation opens it and has nothing to say to the window, which
//! waits. Where it has none (a security key on a Mac), the window does it:
//! the implementation says so ([`Authenticator::asks_in_window`]), tells
//! each step as it comes ([`KeyTalk::tell`]) and hears what the user
//! answers ([`KeyTalk::hear`]). What a step is, is in [`KeyStep`]; which
//! follows which is the key's to say, and so the implementation's:
//!
//! | The key | Its step |
//! |---|---|
//! | None is plugged in, or it was taken out in the middle | [`KeyStep::PlugIn`], until one is there |
//! | Several are plugged in | [`KeyStep::Choose`]; the choice holds for the whole [`KeyTalk`] |
//! | It reads fingers and knows one | [`KeyStep::Finger`], and [`KeyStep::Pin`] when it recognises none or the user asks for that ([`KeyReply::UsePin`]) |
//! | It has a PIN | [`KeyStep::Pin`], once for both touches of a new key |
//! | It has none, for a new credential | [`KeyStep::NewPin`] |
//! | It has none, for a credential that exists | None: [`AuthenticatorError::NoCredential`], as a key of Parties always has one |
//! | It refused three PINs in a row | [`KeyStep::Replug`], then [`KeyStep::PlugIn`] while it is out |
//! | It takes no more PINs | None: [`AuthenticatorError::PinBlocked`] |
//! | It waits for a touch | [`KeyStep::Touch`], the second one where [`KeyTalk::reads_new_credential`] says so |
//! | Its PIN has to be changed first | None: [`AuthenticatorError::Unsupported`] |
//!
//! | The kind of key | [`Attachment`] | What the system offers |
//! |---|---|---|
//! | A passkey | [`Attachment::Any`] | Its own store (Windows Hello), a passkey provider the user installed (a password manager), a phone, a security key |
//! | A hardware key | [`Attachment::CrossPlatform`] | A security key by USB or NFC, and what else the system counts as apart from the device |
//!
//! Every credential is discoverable and asks for user verification, at
//! creation and at every use: a security key answers `hmac-secret` with
//! another secret when it did not verify the user, and that would be
//! another identity.

mod fake;
mod scripted;
mod talk;

use parties_identity::passkey::{PrfOutput, USER_HANDLE_LEN};

pub use self::fake::{FakeAuthenticator, FakeCall};
pub use self::scripted::ScriptedAuthenticator;
pub use self::talk::KeyTalk;
use crate::model::{KeyFault, KeyKind};
pub use crate::model::{KeyReply, KeyStep, PinAsked};

/// Which authenticators the system offers for a request.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Attachment {
    /// Any: the system's own store, a provider, a phone, a security key.
    Any,
    /// Only what is apart from this device: a security key.
    CrossPlatform,
}

impl Attachment {
    /// What a key of `kind` is asked with.
    #[must_use]
    pub const fn of(kind: KeyKind) -> Self {
        match kind {
            KeyKind::Passkey => Self::Any,
            KeyKind::HardwareKey => Self::CrossPlatform,
        }
    }
}

/// A credential to make.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NewCredential {
    pub attachment: Attachment,
    /// The name the provider lists the credential under: the display name
    /// of the user.
    pub user_name: String,
    /// The user handle: random, so that it says nothing about the user.
    pub user_handle: [u8; USER_HANDLE_LEN],
    /// The credentials the identity has already: an authenticator that
    /// holds one of them refuses to make another
    /// ([`AuthenticatorError::Exists`]).
    pub exclude: Vec<Vec<u8>>,
}

/// A credential to ask for its secret.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AskCredential {
    pub attachment: Attachment,
    /// The credential on record. `None` asks for any credential of this
    /// application: the user chooses, as on a device that has no record.
    pub credential: Option<Vec<u8>>,
}

/// A credential that was made. It can give a secret, as far as its
/// authenticator said; [`Authenticator::ask`] is what finds out.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Made {
    pub credential_id: Vec<u8>,
}

/// What a credential answered.
#[derive(Debug)]
pub struct Answer {
    /// The credential that answered.
    pub credential_id: Vec<u8>,
    /// The secret the identity key is derived from.
    pub prf: PrfOutput,
}

/// Why the system did not make a credential, or a credential did not
/// answer.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum AuthenticatorError {
    /// The system has no interface for passkeys and security keys, or the
    /// shell gave the core none.
    Unavailable,
    /// The interface of the system is too old to read a secret from a
    /// credential; `version` is the one it has.
    TooOld { version: u32 },
    /// The credential cannot give a secret: no PRF, no `hmac-secret`.
    NoPrf,
    /// The authenticator cannot do what the request needs: keep a
    /// discoverable credential, or verify the user.
    Unsupported,
    /// The user closed the dialog of the system, or the core cancelled
    /// the request ([`Authenticator::cancel`]).
    Cancelled,
    /// No authenticator was found.
    NoAuthenticator,
    /// The authenticator has no credential of this application, or not
    /// the one that was asked for.
    NoCredential,
    /// The authenticator holds a credential of the exclusion list.
    Exists,
    /// The authenticator has no room for another credential.
    Full,
    /// The system gave up waiting for the user.
    Timeout,
    /// The security key refused the PIN.
    PinInvalid,
    /// The security key takes no more PINs.
    PinBlocked,
    /// Anything else, with the code the system reported.
    Failed { code: u32 },
}

impl AuthenticatorError {
    /// What the window says about it; `None` when the user cancelled, which
    /// is no fault.
    #[must_use]
    pub const fn fault(self) -> Option<KeyFault> {
        Some(match self {
            Self::Cancelled => return None,
            Self::Unavailable => KeyFault::Unavailable,
            Self::TooOld { version } => KeyFault::TooOld { version },
            Self::NoPrf => KeyFault::NoPrf,
            Self::Unsupported => KeyFault::Unsupported,
            Self::NoAuthenticator => KeyFault::NoAuthenticator,
            Self::NoCredential => KeyFault::NoCredential,
            Self::Exists => KeyFault::AlreadyAdded,
            Self::Full => KeyFault::Full,
            Self::Timeout => KeyFault::Timeout,
            Self::PinInvalid => KeyFault::PinInvalid,
            Self::PinBlocked => KeyFault::PinBlocked,
            Self::Failed { code } => KeyFault::Failed { code },
        })
    }
}

impl core::fmt::Display for AuthenticatorError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::Unavailable => f.write_str("the system has no interface for passkeys"),
            Self::TooOld { version } => {
                write!(
                    f,
                    "the passkey interface of the system is too old (version {version})"
                )
            }
            Self::NoPrf => f.write_str("the credential cannot give a secret"),
            Self::Unsupported => f.write_str("the authenticator does not support the request"),
            Self::Cancelled => f.write_str("the request was cancelled"),
            Self::NoAuthenticator => f.write_str("no authenticator was found"),
            Self::NoCredential => f.write_str("the authenticator has no such credential"),
            Self::Exists => f.write_str("the authenticator already holds a credential"),
            Self::Full => f.write_str("the authenticator is full"),
            Self::Timeout => f.write_str("the request timed out"),
            Self::PinInvalid => f.write_str("the PIN was refused"),
            Self::PinBlocked => f.write_str("the PIN is blocked"),
            Self::Failed { code } => write!(f, "the system reported 0x{code:08X}"),
        }
    }
}

impl std::error::Error for AuthenticatorError {}

/// The passkeys and the security keys of the system.
///
/// [`Authenticator::make`] and [`Authenticator::ask`] block for as long as
/// the user is asked. [`Authenticator::cancel`] is called from another
/// thread meanwhile.
///
/// An implementation over dialogs of the system leaves the methods that
/// have a default alone and has no use for the [`KeyTalk`].
pub trait Authenticator: Send + Sync {
    /// Makes a discoverable credential for
    /// [`RELYING_PARTY_ID`](parties_identity::passkey::RELYING_PARTY_ID)
    /// that verifies the user and can give a secret.
    ///
    /// # Errors
    ///
    /// An [`AuthenticatorError`]; [`AuthenticatorError::NoPrf`] when the
    /// credential was made and its authenticator said that it cannot give
    /// a secret.
    fn make(&self, request: &NewCredential, talk: &KeyTalk) -> Result<Made, AuthenticatorError>;

    /// Asks a credential for the secret of
    /// [`PRF_INPUT`](parties_identity::passkey::PRF_INPUT), with the user
    /// verified.
    ///
    /// # Errors
    ///
    /// An [`AuthenticatorError`]; [`AuthenticatorError::NoPrf`] when the
    /// credential answered without a secret.
    fn ask(&self, request: &AskCredential, talk: &KeyTalk) -> Result<Answer, AuthenticatorError>;

    /// Ends the request that is under way, if one is: it returns
    /// [`AuthenticatorError::Cancelled`]. The [`KeyTalk`] of the request
    /// was ended before; this is for what the implementation waits for
    /// besides.
    ///
    /// Called again now and then until the request has returned, since the
    /// first call may come before there is anything to end. It does not
    /// wait for that itself.
    fn cancel(&self);

    /// Whether keys of `kind` can be asked for at all. One that cannot is
    /// not offered.
    fn has(&self, _kind: KeyKind) -> bool {
        true
    }

    /// Whether the window says the steps and asks for the PIN, and no
    /// dialog of the system does.
    fn asks_in_window(&self) -> bool {
        false
    }
}

/// Why a passkey or a hardware key was of no use.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum KeyFailure {
    /// The system or the authenticator said no, or the user did.
    Asked(AuthenticatorError),
    /// The key it gave is not the key of the identity on record.
    WrongKey,
    /// It gave a key and the client could not keep it, as a sentence.
    NotKept(String),
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_cancel_is_no_fault() {
        assert_eq!(AuthenticatorError::Cancelled.fault(), None);
        assert_eq!(
            AuthenticatorError::Exists.fault(),
            Some(KeyFault::AlreadyAdded)
        );
        assert_eq!(
            AuthenticatorError::Failed { code: 7 }.fault(),
            Some(KeyFault::Failed { code: 7 })
        );
        assert_eq!(
            AuthenticatorError::TooOld { version: 2 }.fault(),
            Some(KeyFault::TooOld { version: 2 })
        );
    }
}
