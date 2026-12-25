//! One request to a key, as a talk between the authenticator that carries
//! it out and the user in front of the window.
//!
//! The authenticator is on a thread that may block, the user is behind the
//! turns of the core: this is what both hold. A talk is ended by the user
//! at any step, and by itself when a step is on show for too long, so that
//! nothing waits on it for ever.

use std::sync::{Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use tokio::sync::watch;

use super::super::limits::KEY_STEP_LIMIT;
use super::{AuthenticatorError, KeyReply, KeyStep};

/// What takes the steps an authenticator tells: the core of the window.
type Teller = Box<dyn Fn(KeyStep) + Send + Sync>;

/// The talk of one request, for both of its calls when a credential is
/// made and then read.
pub struct KeyTalk {
    state: Mutex<State>,
    /// The user answered, or ended the talk.
    heard: Condvar,
    /// Whether the user ended the talk, for who waits for it and has no
    /// thread to block ([`KeyTalk::until_ended`]).
    end: watch::Sender<bool>,
    teller: Teller,
    /// How long one step waits for the user.
    step_limit: Duration,
}

struct State {
    ended: bool,
    step: Option<KeyStep>,
    /// When the step was told, or the last answer to it was heard.
    since: Instant,
    /// The answer nobody heard yet: one at most.
    reply: Option<KeyReply>,
    /// The step was answered: the same one told again is another one.
    answered: bool,
    reads_new_credential: bool,
}

/// Whether `reply` answers `step`: what the user pressed as the step
/// changed under their hand is no answer to the next one.
const fn answers(reply: &KeyReply, step: KeyStep) -> bool {
    matches!(
        (reply, step),
        (KeyReply::Pin(_), KeyStep::Pin { .. })
            | (KeyReply::NewPin(_), KeyStep::NewPin { .. })
            | (KeyReply::UsePin, KeyStep::Finger { .. })
    )
}

impl KeyTalk {
    /// A talk whose steps go to `teller`. It is called one step at a time
    /// and in order. A step that is on its way while the user ends the talk
    /// may arrive after the end: who takes it knows whether the request is
    /// over.
    #[must_use]
    pub fn new(teller: impl Fn(KeyStep) + Send + Sync + 'static) -> Self {
        Self::with_limit(teller, KEY_STEP_LIMIT)
    }

    fn with_limit(teller: impl Fn(KeyStep) + Send + Sync + 'static, step_limit: Duration) -> Self {
        Self {
            state: Mutex::new(State {
                ended: false,
                step: None,
                since: Instant::now(),
                reply: None,
                answered: false,
                reads_new_credential: false,
            }),
            heard: Condvar::new(),
            end: watch::Sender::new(false),
            teller: Box::new(teller),
            step_limit,
        }
    }

    /// A talk nobody listens to: for an authenticator that is called
    /// without a window.
    #[must_use]
    pub fn silent() -> Self {
        Self::new(|_| {})
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    // --- The authenticator's side ---

    /// Tells the window what the key waits for. The step that is on show
    /// already may be told as often as the key says it: nothing changes
    /// until it was answered.
    ///
    /// # Errors
    ///
    /// [`AuthenticatorError::Cancelled`] when the user ended the request.
    pub fn tell(&self, step: KeyStep) -> Result<(), AuthenticatorError> {
        let mut state = self.lock();
        if state.ended {
            return Err(AuthenticatorError::Cancelled);
        }
        if state.step == Some(step) && !state.answered {
            return Ok(());
        }
        state.step = Some(step);
        state.since = Instant::now();
        state.reply = None;
        state.answered = false;
        // Not under the lock: the teller waits for the core of the window,
        // which may be ending this very talk.
        drop(state);
        (self.teller)(step);
        Ok(())
    }

    /// Waits up to `wait` for the user's answer to the step that was told.
    /// `None` when none came: the authenticator looks after its key and
    /// asks again.
    ///
    /// # Errors
    ///
    /// [`AuthenticatorError::Cancelled`] when the user ended the request,
    /// at once and whatever the step; [`AuthenticatorError::Timeout`] when
    /// the step waited for the user for longer than any step may.
    pub fn hear(&self, wait: Duration) -> Result<Option<KeyReply>, AuthenticatorError> {
        let began = Instant::now();
        let mut state = self.lock();
        loop {
            if state.ended {
                return Err(AuthenticatorError::Cancelled);
            }
            if let Some(reply) = state.reply.take() {
                state.answered = true;
                state.since = Instant::now();
                return Ok(Some(reply));
            }
            let step_left = self.step_limit.saturating_sub(state.since.elapsed());
            if step_left.is_zero() {
                return Err(AuthenticatorError::Timeout);
            }
            let left = wait.saturating_sub(began.elapsed());
            if left.is_zero() {
                return Ok(None);
            }
            state = self
                .heard
                .wait_timeout(state, left.min(step_left))
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
    }

    /// Whether the credential that is asked was made by this same request:
    /// its touch is the second one, and its key was given the PIN already.
    #[must_use]
    pub fn reads_new_credential(&self) -> bool {
        self.lock().reads_new_credential
    }

    // --- The core's side ---

    /// The user's answer. One that does not answer the step on show is
    /// dropped, and a PIN in it wiped.
    pub fn reply(&self, reply: KeyReply) {
        let mut state = self.lock();
        if !state.ended && state.step.is_some_and(|step| answers(&reply, step)) {
            state.reply = Some(reply);
            self.heard.notify_all();
        }
    }

    /// Ends the talk: every step of it, now and later, answers
    /// [`AuthenticatorError::Cancelled`].
    pub fn end(&self) {
        let mut state = self.lock();
        state.ended = true;
        state.reply = None;
        self.heard.notify_all();
        self.end.send_replace(true);
    }

    /// Waits until the user ends the request.
    pub async fn until_ended(&self) {
        // The sender is this talk: it is there for as long as this waits.
        let _ = self.end.subscribe().wait_for(|ended| *ended).await;
    }

    /// Whether the user ended the request.
    #[must_use]
    pub fn ended(&self) -> bool {
        self.lock().ended
    }

    /// The credential was made; what follows reads it.
    pub fn credential_made(&self) {
        self.lock().reads_new_credential = true;
    }
}

impl core::fmt::Debug for KeyTalk {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("KeyTalk").finish_non_exhaustive()
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use parties_identity::pin::Pin;

    use super::*;
    use crate::model::PinAsked;

    const LONG: Duration = Duration::from_secs(60);
    const SOON: Duration = Duration::from_millis(1);
    const STEPS: [KeyStep; 8] = [
        KeyStep::PlugIn { taken_out: false },
        KeyStep::PlugIn { taken_out: true },
        KeyStep::Choose { keys: 2 },
        FIRST_PIN,
        NEW_PIN,
        KeyStep::Replug { attempts_left: 5 },
        KeyStep::Finger { refused: None },
        KeyStep::Touch { second: false },
    ];
    const FIRST_PIN: KeyStep = KeyStep::Pin {
        why: PinAsked::First,
        attempts_left: 8,
    };
    const NEW_PIN: KeyStep = KeyStep::NewPin {
        least: 4,
        refused: true,
    };

    fn pin() -> KeyReply {
        KeyReply::Pin(Pin::new("482913".to_owned()))
    }

    /// A talk and the steps its window was told.
    fn heard_by_a_window() -> (KeyTalk, Arc<Mutex<Vec<KeyStep>>>) {
        let told = Arc::new(Mutex::new(Vec::new()));
        let log = Arc::clone(&told);
        let talk = KeyTalk::new(move |step| log.lock().expect("the log").push(step));
        (talk, told)
    }

    /// In every step the thread that waits for the user is let go at once.
    #[test]
    fn a_cancel_ends_every_step() {
        for step in STEPS {
            let talk = Arc::new(KeyTalk::silent());
            talk.tell(step).expect("nobody ended it");
            let waiting = {
                let talk = Arc::clone(&talk);
                std::thread::spawn(move || talk.hear(LONG))
            };
            talk.end();
            let ended = waiting.join().expect("no panic");
            assert_eq!(ended, Err(AuthenticatorError::Cancelled), "{step:?}");
            // It stays ended, also for what is told and answered later.
            assert_eq!(talk.tell(step), Err(AuthenticatorError::Cancelled));
            talk.reply(pin());
            assert_eq!(talk.hear(SOON), Err(AuthenticatorError::Cancelled));
        }
    }

    #[test]
    fn nothing_is_told_after_the_end() {
        let (talk, told) = heard_by_a_window();
        talk.end();
        assert!(talk.ended());
        assert!(talk.tell(FIRST_PIN).is_err());
        assert!(told.lock().expect("the log").is_empty());
    }

    /// Nobody answers and nobody cancels: the step ends by itself.
    #[test]
    fn a_step_nobody_answers_runs_out_of_time() {
        for step in STEPS {
            let talk = KeyTalk::with_limit(|_| {}, Duration::from_millis(20));
            talk.tell(step).expect("nobody ended it");
            let ended = loop {
                match talk.hear(SOON) {
                    Ok(None) => {}
                    other => break other,
                }
            };
            assert_eq!(ended, Err(AuthenticatorError::Timeout), "{step:?}");
        }
        // Also before the first step was told.
        let talk = KeyTalk::with_limit(|_| {}, SOON);
        assert_eq!(talk.hear(LONG), Err(AuthenticatorError::Timeout));
    }

    #[test]
    fn an_answer_is_heard_once_and_only_by_its_step() {
        let talk = KeyTalk::silent();
        // Before any step there is nothing to answer.
        talk.reply(pin());
        assert_eq!(talk.hear(SOON), Ok(None));
        talk.tell(FIRST_PIN).expect("told");
        talk.reply(KeyReply::UsePin);
        assert_eq!(talk.hear(SOON), Ok(None));
        talk.reply(pin());
        assert_eq!(talk.hear(SOON), Ok(Some(pin())));
        assert_eq!(talk.hear(SOON), Ok(None));
        // An answer nobody heard goes with its step: the key was taken out.
        talk.tell(KeyStep::Touch { second: false }).expect("told");
        talk.tell(FIRST_PIN).expect("told");
        talk.reply(pin());
        talk.tell(KeyStep::PlugIn { taken_out: true })
            .expect("told");
        assert_eq!(talk.hear(SOON), Ok(None));
    }

    /// An authenticator that looks at its key ten times a second tells the
    /// same step as often; the window hears of it once. After an answer
    /// the same step is a new one: the key refused another new PIN.
    #[test]
    fn a_step_is_told_once_until_it_is_answered() {
        let (talk, told) = heard_by_a_window();
        for _ in 0..3 {
            talk.tell(NEW_PIN).expect("told");
        }
        assert_eq!(*told.lock().expect("the log"), [NEW_PIN]);
        let new = KeyReply::NewPin(Pin::new("482913".to_owned()));
        talk.reply(new.clone());
        assert_eq!(talk.hear(SOON), Ok(Some(new)));
        talk.tell(NEW_PIN).expect("told");
        assert_eq!(*told.lock().expect("the log"), [NEW_PIN, NEW_PIN]);
    }

    #[test]
    fn a_talk_says_nothing_of_the_pin_in_it() {
        let talk = KeyTalk::silent();
        talk.tell(FIRST_PIN).expect("told");
        talk.reply(pin());
        assert_eq!(format!("{talk:?}"), "KeyTalk { .. }");
        assert_eq!(format!("{:?}", pin()), "Pin(Pin(..))");
    }

    #[test]
    fn the_second_call_of_a_new_credential_knows_that_it_is_one() {
        let talk = KeyTalk::silent();
        assert!(!talk.reads_new_credential());
        talk.credential_made();
        assert!(talk.reads_new_credential());
    }
}
