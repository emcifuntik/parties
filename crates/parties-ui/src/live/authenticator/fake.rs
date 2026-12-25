//! An authenticator for tests that keeps its credentials in memory, and
//! answers as a dialog of the system does: without a word to the window.

use std::collections::VecDeque;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};

use parties_identity::passkey::{self, PrfOutput};

use super::super::limits::MAX_FAKE_CREDENTIALS;
use super::{
    Answer, AskCredential, Attachment, Authenticator, AuthenticatorError, KeyTalk, Made,
    NewCredential,
};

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
    fn make(&self, request: &NewCredential, _: &KeyTalk) -> Result<Made, AuthenticatorError> {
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

    fn ask(&self, request: &AskCredential, _: &KeyTalk) -> Result<Answer, AuthenticatorError> {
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
    use parties_identity::passkey::USER_HANDLE_LEN;

    use super::*;

    fn new(attachment: Attachment) -> NewCredential {
        NewCredential {
            attachment,
            user_name: "Mila".to_owned(),
            user_handle: [1; USER_HANDLE_LEN],
            exclude: Vec::new(),
        }
    }

    fn any_of(attachment: Attachment) -> AskCredential {
        AskCredential {
            attachment,
            credential: None,
        }
    }

    fn make(fake: &FakeAuthenticator, new: &NewCredential) -> Result<Made, AuthenticatorError> {
        fake.make(new, &KeyTalk::silent())
    }

    fn ask_of(
        fake: &FakeAuthenticator,
        request: &AskCredential,
    ) -> Result<Answer, AuthenticatorError> {
        fake.ask(request, &KeyTalk::silent())
    }

    #[test]
    fn a_credential_answers_the_same_every_time_and_another_one_differs() {
        let fake = FakeAuthenticator::new();
        let first = make(&fake, &new(Attachment::Any)).expect("made");
        let second = make(&fake, &new(Attachment::Any)).expect("made");
        assert_ne!(first, second);
        let ask = |id: &Made| {
            ask_of(
                &fake,
                &AskCredential {
                    attachment: Attachment::Any,
                    credential: Some(id.credential_id.clone()),
                },
            )
            .expect("answered")
        };
        assert_eq!(ask(&first).prf.expose(), ask(&first).prf.expose());
        assert_ne!(ask(&first).prf.expose(), ask(&second).prf.expose());
        assert_eq!(fake.calls().len(), 6);
    }

    #[test]
    fn a_security_key_is_not_offered_what_the_device_keeps() {
        let fake = FakeAuthenticator::new().with_credential(b"hello", 1, false);
        let asked = ask_of(&fake, &any_of(Attachment::CrossPlatform));
        assert_eq!(asked.err(), Some(AuthenticatorError::NoCredential));
        // A passkey request offers everything, a security key too.
        let fake = fake.with_credential(b"yubikey", 2, true);
        let any = ask_of(&fake, &any_of(Attachment::Any)).expect("answered");
        assert_eq!(any.credential_id, b"hello");
        let roaming = ask_of(&fake, &any_of(Attachment::CrossPlatform)).expect("answered");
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
            make(&fake, &new(Attachment::Any)).err(),
            Some(AuthenticatorError::Timeout)
        );
        assert_eq!(
            make(&fake, &new(Attachment::Any)).err(),
            Some(AuthenticatorError::PinBlocked)
        );
        assert!(fake.credential_ids().is_empty());
        assert!(make(&fake, &new(Attachment::Any)).is_ok());
    }

    #[test]
    fn an_excluded_credential_is_not_made_twice_on_its_authenticator() {
        let fake = FakeAuthenticator::new();
        let made = make(&fake, &new(Attachment::CrossPlatform)).expect("made");
        let again = NewCredential {
            exclude: vec![made.credential_id.clone()],
            ..new(Attachment::CrossPlatform)
        };
        assert_eq!(make(&fake, &again).err(), Some(AuthenticatorError::Exists));
        // Another kind of authenticator does not hold it.
        let other = NewCredential {
            exclude: vec![made.credential_id],
            ..new(Attachment::Any)
        };
        assert!(make(&fake, &other).is_ok());
    }

    #[test]
    fn a_waiting_call_ends_when_it_is_cancelled() {
        let fake = FakeAuthenticator::new();
        fake.set_waits(true);
        let asked = {
            let fake = fake.clone();
            std::thread::spawn(move || ask_of(&fake, &any_of(Attachment::Any)))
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
        assert!(make(&fake, &new(Attachment::Any)).is_ok());
    }
}
