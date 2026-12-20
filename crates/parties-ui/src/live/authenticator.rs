//! The seam to the passkeys and the security keys of the system.
//!
//! An identity key can be kept in a passkey or on a hardware key
//! (`docs/rust-rewrite/13-profiles-access-and-hardware-keys.md` sections
//! 6.7 and 7). Either way the key is derived from 32 secret bytes a FIDO2
//! credential gives for a fixed input: the PRF extension of WebAuthn, CTAP
//! `hmac-secret`. What must be the same on every system (the relying-party
//! id, the input, the derivation) is in [`parties_identity::passkey`]. What
//! differs is how the system is asked, and that is this trait: the shell
//! gives the core an implementation over the interface of its system
//! ([`LiveOptions::authenticator`](super::LiveOptions::authenticator)), and
//! the tests give it [`FakeAuthenticator`].
//!
//! Both calls open a dialog of the system and block until the user has
//! answered it. The core calls them on a thread that may block, one at a
//! time, and only after the user asked for it with a click: never on its
//! own at start.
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

use std::collections::VecDeque;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};

use parties_identity::passkey::{self, PrfOutput, USER_HANDLE_LEN};

use super::limits::MAX_FAKE_CREDENTIALS;
use crate::model::{KeyFault, KeyKind};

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
/// the dialog of the system is open. [`Authenticator::cancel`] is called
/// from another thread meanwhile.
pub trait Authenticator: Send + Sync {
    /// Makes a discoverable credential for
    /// [`RELYING_PARTY_ID`](passkey::RELYING_PARTY_ID) that verifies the
    /// user and can give a secret.
    ///
    /// # Errors
    ///
    /// An [`AuthenticatorError`]; [`AuthenticatorError::NoPrf`] when the
    /// credential was made and its authenticator said that it cannot give
    /// a secret.
    fn make(&self, request: &NewCredential) -> Result<Made, AuthenticatorError>;

    /// Asks a credential for the secret of
    /// [`PRF_INPUT`](passkey::PRF_INPUT), with the user verified.
    ///
    /// # Errors
    ///
    /// An [`AuthenticatorError`]; [`AuthenticatorError::NoPrf`] when the
    /// credential answered without a secret.
    fn ask(&self, request: &AskCredential) -> Result<Answer, AuthenticatorError>;

    /// Ends the request that is under way, if one is: it returns
    /// [`AuthenticatorError::Cancelled`].
    fn cancel(&self);
}

/// One call a [`FakeAuthenticator`] took.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FakeCall {
    Make(NewCredential),
    Ask(AskCredential),
    Cancel,
}

/// A credential of a [`FakeAuthenticator`].
#[derive(Clone)]
struct FakeCredential {
    id: Vec<u8>,
    /// What a real authenticator keeps inside itself: the key of the PRF.
    secret: [u8; 32],
    /// Apart from the device, as a security key is.
    roaming: bool,
}

#[derive(Default)]
struct FakeState {
    credentials: Vec<FakeCredential>,
    /// The failures the next calls end with, in order.
    failures: VecDeque<AuthenticatorError>,
    /// The failures the next requests for a secret end with, in order.
    ask_failures: VecDeque<AuthenticatorError>,
    calls: Vec<FakeCall>,
    made: u8,
    /// Credentials are made without the PRF: asking one fails.
    no_prf: bool,
    /// The credential the user chooses when none is asked by its id.
    chosen: Option<Vec<u8>>,
    /// Calls wait for [`Authenticator::cancel`], as a dialog nobody
    /// answers does.
    waits: bool,
    cancelled: bool,
    waiting: bool,
}

/// An authenticator for tests: it keeps credentials in memory and answers
/// as a real one does, with the PRF of
/// [`parties_identity::passkey::prf_output`]. It opens nothing and asks
/// nobody.
///
/// A clone is the same authenticator: a test keeps one to script it and to
/// read what it was asked.
#[derive(Clone, Default)]
pub struct FakeAuthenticator {
    state: Arc<(Mutex<FakeState>, Condvar)>,
}

impl FakeAuthenticator {
    /// An authenticator with no credential.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    fn lock(&self) -> MutexGuard<'_, FakeState> {
        self.state.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Puts a credential on the authenticator, as one made earlier or on
    /// another device: `seed` is all its secret depends on. `roaming` says
    /// that it is on a security key.
    #[must_use]
    pub fn with_credential(self, id: &[u8], seed: u8, roaming: bool) -> Self {
        self.lock().credentials.push(FakeCredential {
            id: id.to_vec(),
            secret: [seed; 32],
            roaming,
        });
        self
    }

    /// The secret a credential of `seed` answers with: what a test derives
    /// the expected identity from.
    #[must_use]
    pub fn output_of(seed: u8) -> PrfOutput {
        passkey::prf_output(&[seed; 32])
    }

    /// The next call ends with `error`, the one after it with the next
    /// error given, and so on. Nothing is made or answered by such a call.
    pub fn fail_next(&self, error: AuthenticatorError) {
        self.lock().failures.push_back(error);
    }

    /// The next request for a secret ends with `error`, whatever was made
    /// before it: the second dialog of a new credential that the user
    /// closes, or that runs out of time.
    pub fn fail_next_ask(&self, error: AuthenticatorError) {
        self.lock().ask_failures.push_back(error);
    }

    /// Credentials are made without the PRF from now on (`true`), as by a
    /// provider that has none: making one succeeds and asking it fails.
    pub fn set_no_prf(&self, no_prf: bool) {
        self.lock().no_prf = no_prf;
    }

    /// The credential the user picks in the dialog when the request names
    /// none. Without it the first one that fits is picked.
    pub fn choose(&self, id: &[u8]) {
        self.lock().chosen = Some(id.to_vec());
    }

    /// Calls wait until [`Authenticator::cancel`] from now on (`true`), as
    /// a dialog that nobody answers.
    pub fn set_waits(&self, waits: bool) {
        self.lock().waits = waits;
    }

    /// Whether a call is waiting for [`Authenticator::cancel`].
    #[must_use]
    pub fn is_waiting(&self) -> bool {
        self.lock().waiting
    }

    /// Every call so far, in order.
    #[must_use]
    pub fn calls(&self) -> Vec<FakeCall> {
        self.lock().calls.clone()
    }

    /// The ids of the credentials on the authenticator.
    #[must_use]
    pub fn credential_ids(&self) -> Vec<Vec<u8>> {
        self.lock()
            .credentials
            .iter()
            .map(|credential| credential.id.clone())
            .collect()
    }

    /// Takes a credential off the authenticator, as deleting a passkey in
    /// its provider does.
    pub fn delete(&self, id: &[u8]) {
        self.lock()
            .credentials
            .retain(|credential| credential.id != id);
    }

    /// What every call begins with: the scripted failure, or the wait for
    /// a cancel.
    fn begin<'a>(
        &'a self,
        call: FakeCall,
    ) -> Result<MutexGuard<'a, FakeState>, AuthenticatorError> {
        let mut state = self.lock();
        state.calls.push(call);
        if let Some(error) = state.failures.pop_front() {
            return Err(error);
        }
        if state.waits {
            state.waiting = true;
            while !state.cancelled {
                state = self
                    .state
                    .1
                    .wait(state)
                    .unwrap_or_else(PoisonError::into_inner);
            }
            state.cancelled = false;
            state.waiting = false;
            return Err(AuthenticatorError::Cancelled);
        }
        Ok(state)
    }
}

impl core::fmt::Debug for FakeAuthenticator {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        let state = self.lock();
        f.debug_struct("FakeAuthenticator")
            .field("credentials", &state.credentials.len())
            .field("calls", &state.calls.len())
            .finish_non_exhaustive()
    }
}

impl Authenticator for FakeAuthenticator {
    fn make(&self, request: &NewCredential) -> Result<Made, AuthenticatorError> {
        let mut state = self.begin(FakeCall::Make(request.clone()))?;
        let roaming = request.attachment == Attachment::CrossPlatform;
        // One authenticator holds one credential of an identity.
        if state.credentials.iter().any(|credential| {
            credential.roaming == roaming && request.exclude.contains(&credential.id)
        }) {
            return Err(AuthenticatorError::Exists);
        }
        if state.credentials.len() >= MAX_FAKE_CREDENTIALS {
            return Err(AuthenticatorError::Full);
        }
        state.made = state.made.wrapping_add(1);
        let number = state.made;
        let id = vec![0xC0, number, number, number];
        state.credentials.push(FakeCredential {
            id: id.clone(),
            // Nothing of a test depends on which secret a new credential
            // has, only that two of them differ.
            secret: [number.wrapping_add(0x80); 32],
            roaming,
        });
        Ok(Made { credential_id: id })
    }

    fn ask(&self, request: &AskCredential) -> Result<Answer, AuthenticatorError> {
        let mut state = self.begin(FakeCall::Ask(request.clone()))?;
        if let Some(error) = state.ask_failures.pop_front() {
            return Err(error);
        }
        let fits = |credential: &&FakeCredential| {
            request.attachment == Attachment::Any || credential.roaming
        };
        let wanted = request.credential.as_ref().or(state.chosen.as_ref());
        let credential = match wanted {
            Some(id) => state
                .credentials
                .iter()
                .filter(fits)
                .find(|credential| &credential.id == id),
            None => state.credentials.iter().find(fits),
        }
        .ok_or(AuthenticatorError::NoCredential)?;
        if state.no_prf {
            return Err(AuthenticatorError::NoPrf);
        }
        Ok(Answer {
            credential_id: credential.id.clone(),
            prf: passkey::prf_output(&credential.secret),
        })
    }

    fn cancel(&self) {
        let mut state = self.lock();
        state.calls.push(FakeCall::Cancel);
        if state.waiting {
            state.cancelled = true;
            self.state.1.notify_all();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn new(attachment: Attachment) -> NewCredential {
        NewCredential {
            attachment,
            user_name: "Mila".to_owned(),
            user_handle: [1; USER_HANDLE_LEN],
            exclude: Vec::new(),
        }
    }

    #[test]
    fn a_credential_answers_the_same_every_time_and_another_one_differs() {
        let fake = FakeAuthenticator::new();
        let first = fake.make(&new(Attachment::Any)).expect("made");
        let second = fake.make(&new(Attachment::Any)).expect("made");
        assert_ne!(first, second);
        let ask = |id: &Made| {
            fake.ask(&AskCredential {
                attachment: Attachment::Any,
                credential: Some(id.credential_id.clone()),
            })
            .expect("answered")
        };
        assert_eq!(ask(&first).prf.expose(), ask(&first).prf.expose());
        assert_ne!(ask(&first).prf.expose(), ask(&second).prf.expose());
        assert_eq!(fake.calls().len(), 6);
    }

    #[test]
    fn a_security_key_is_not_offered_what_the_device_keeps() {
        let fake = FakeAuthenticator::new().with_credential(b"hello", 1, false);
        let asked = fake.ask(&AskCredential {
            attachment: Attachment::CrossPlatform,
            credential: None,
        });
        assert_eq!(asked.err(), Some(AuthenticatorError::NoCredential));
        // A passkey request offers everything, a security key too.
        let fake = fake.with_credential(b"yubikey", 2, true);
        let any = fake
            .ask(&AskCredential {
                attachment: Attachment::Any,
                credential: None,
            })
            .expect("answered");
        assert_eq!(any.credential_id, b"hello");
        let roaming = fake
            .ask(&AskCredential {
                attachment: Attachment::CrossPlatform,
                credential: None,
            })
            .expect("answered");
        assert_eq!(roaming.credential_id, b"yubikey");
        assert_eq!(
            roaming.prf.expose(),
            FakeAuthenticator::output_of(2).expose()
        );
    }

    #[test]
    fn scripted_failures_come_first_and_in_order() {
        let fake = FakeAuthenticator::new();
        fake.fail_next(AuthenticatorError::Timeout);
        fake.fail_next(AuthenticatorError::PinBlocked);
        assert_eq!(
            fake.make(&new(Attachment::Any)).err(),
            Some(AuthenticatorError::Timeout)
        );
        assert_eq!(
            fake.make(&new(Attachment::Any)).err(),
            Some(AuthenticatorError::PinBlocked)
        );
        assert!(fake.credential_ids().is_empty());
        assert!(fake.make(&new(Attachment::Any)).is_ok());
    }

    #[test]
    fn an_excluded_credential_is_not_made_twice_on_its_authenticator() {
        let fake = FakeAuthenticator::new();
        let made = fake.make(&new(Attachment::CrossPlatform)).expect("made");
        let again = NewCredential {
            exclude: vec![made.credential_id.clone()],
            ..new(Attachment::CrossPlatform)
        };
        assert_eq!(fake.make(&again).err(), Some(AuthenticatorError::Exists));
        // Another kind of authenticator does not hold it.
        let other = NewCredential {
            exclude: vec![made.credential_id],
            ..new(Attachment::Any)
        };
        assert!(fake.make(&other).is_ok());
    }

    #[test]
    fn a_waiting_call_ends_when_it_is_cancelled() {
        let fake = FakeAuthenticator::new();
        fake.set_waits(true);
        let asked = {
            let fake = fake.clone();
            std::thread::spawn(move || {
                fake.ask(&AskCredential {
                    attachment: Attachment::Any,
                    credential: None,
                })
            })
        };
        while !fake.is_waiting() {
            std::thread::yield_now();
        }
        fake.cancel();
        assert_eq!(
            asked.join().expect("no panic").err(),
            Some(AuthenticatorError::Cancelled)
        );
        // A cancel with nothing under way does nothing.
        fake.set_waits(false);
        fake.cancel();
        assert!(fake.make(&new(Attachment::Any)).is_ok());
    }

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
