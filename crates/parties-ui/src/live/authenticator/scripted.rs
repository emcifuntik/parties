//! An authenticator for tests that asks in the window, as the one for a
//! security key on a Mac does: it tells the steps a test gives it, one by
//! one, and writes down what the user answered.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use super::{
    Answer, AskCredential, Authenticator, AuthenticatorError, FakeAuthenticator, KeyReply, KeyStep,
    KeyTalk, Made, NewCredential,
};
use crate::model::KeyKind;

/// How often a call looks for the next cue of its test.
const LOOK: Duration = Duration::from_millis(2);

/// What a key does next.
enum Cue {
    /// It waits for the user.
    Step(KeyStep),
    /// It did what the call asked.
    Done,
    /// It did not.
    Failed(AuthenticatorError),
}

struct Script {
    cues: VecDeque<Cue>,
    replies: Vec<KeyReply>,
    /// Calls that are under way: more than one would be a mistake of the
    /// core.
    under_way: usize,
    most_under_way: usize,
}

/// A key a test speaks for. What it makes and answers is what its
/// [`FakeAuthenticator`] makes and answers; what it asks on the way are the
/// cues of the test, which each call takes in order until one ends it.
///
/// A clone is the same key: the test keeps one.
#[derive(Clone)]
pub struct ScriptedAuthenticator {
    credentials: FakeAuthenticator,
    script: Arc<Mutex<Script>>,
}

impl ScriptedAuthenticator {
    /// A key with the credentials of `credentials`, on a system that has
    /// no passkeys: a Mac, so far.
    #[must_use]
    pub fn new(credentials: FakeAuthenticator) -> Self {
        Self {
            credentials,
            script: Arc::new(Mutex::new(Script {
                cues: VecDeque::new(),
                replies: Vec::new(),
                under_way: 0,
                most_under_way: 0,
            })),
        }
    }

    fn lock(&self) -> MutexGuard<'_, Script> {
        self.script.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The key waits for the user at `step`.
    pub fn step(&self, step: KeyStep) {
        self.lock().cues.push_back(Cue::Step(step));
    }

    /// The key does what the call under way asked, or the next one.
    pub fn done(&self) {
        self.lock().cues.push_back(Cue::Done);
    }

    /// The call under way ends with `error`, or the next one.
    pub fn fails(&self, error: AuthenticatorError) {
        self.lock().cues.push_back(Cue::Failed(error));
    }

    /// What the user answered so far, in order.
    #[must_use]
    pub fn replies(&self) -> Vec<KeyReply> {
        self.lock().replies.clone()
    }

    /// Whether a call is under way.
    #[must_use]
    pub fn is_asked(&self) -> bool {
        self.lock().under_way > 0
    }

    /// How many calls were ever under way at once.
    #[must_use]
    pub fn most_at_once(&self) -> usize {
        self.lock().most_under_way
    }

    /// Follows the script until the key did what was asked, or did not.
    fn play(&self, talk: &KeyTalk) -> Result<(), AuthenticatorError> {
        loop {
            let cue = self.lock().cues.pop_front();
            match cue {
                Some(Cue::Step(step)) => talk.tell(step)?,
                Some(Cue::Done) => return Ok(()),
                Some(Cue::Failed(error)) => return Err(error),
                None => {}
            }
            if let Some(reply) = talk.hear(LOOK)? {
                self.lock().replies.push(reply);
            }
        }
    }

    /// One call: the script, then `answer`.
    fn call<T>(
        &self,
        talk: &KeyTalk,
        answer: impl FnOnce() -> Result<T, AuthenticatorError>,
    ) -> Result<T, AuthenticatorError> {
        {
            let mut script = self.lock();
            script.under_way += 1;
            script.most_under_way = script.most_under_way.max(script.under_way);
        }
        let played = self.play(talk);
        self.lock().under_way -= 1;
        played?;
        answer()
    }
}

impl core::fmt::Debug for ScriptedAuthenticator {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("ScriptedAuthenticator")
            .finish_non_exhaustive()
    }
}

impl Authenticator for ScriptedAuthenticator {
    fn make(&self, request: &NewCredential, talk: &KeyTalk) -> Result<Made, AuthenticatorError> {
        self.call(talk, || self.credentials.make(request, talk))
    }

    fn ask(&self, request: &AskCredential, talk: &KeyTalk) -> Result<Answer, AuthenticatorError> {
        self.call(talk, || self.credentials.ask(request, talk))
    }

    /// The end of the talk is enough: nothing here waits for anything else.
    fn cancel(&self) {}

    fn has(&self, kind: KeyKind) -> bool {
        kind == KeyKind::HardwareKey
    }

    fn asks_in_window(&self) -> bool {
        true
    }
}
