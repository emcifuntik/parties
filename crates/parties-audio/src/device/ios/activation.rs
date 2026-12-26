//! Who activates the session: the client itself, or the system for a call it
//! knows of.
//!
//! A program that tells iOS of its calls gets the sound from iOS, with the
//! rank of a telephone call, and is not to ask for it. Whether it is so, and
//! when the sound comes and goes, only the application hears. It says so here
//! ([`Activation`]), on whatever thread it hears it, and the backend reads it
//! ([`Follower`]).
//!
//! Until the system gives the sound nothing opens, and that is no failure
//! ([`DeviceError::Awaited`](crate::device::DeviceError::Awaited)). The word may
//! never come. The backend then activates the session by itself, [`MOST_WAIT`]
//! after it first asked: a room without the rank of a telephone call is better
//! than a silent one.
//!
//! An interruption takes what the system gave, and the system may give it
//! again: the backend waits as long after it.
//!
//! What the system gave may also be gone without a word, or be of no use to the
//! unit. The backend then activates the session at once. The system says once
//! for a call that it gave the sound, so no word is on its way, and to wait for
//! one would only be a silence.

use core::time::Duration;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Instant;

/// How long the backend waits for the system before it activates the session
/// by itself. Longer than a system that works takes to begin a call, and short
/// enough for a user who hears nothing not to leave. Chosen, not measured.
pub(super) const MOST_WAIT: Duration = Duration::from_secs(5);

/// Who activates the session.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Activator {
    /// The backend, when it needs the sound.
    #[default]
    Client,
    /// The system, which has not done it yet.
    System,
    /// The system, which has.
    SystemDid,
    /// Nobody: the system took the sound away, and says when it gives it
    /// again.
    Nobody,
    /// Nobody: the call of the system is over, and the user is about to be out
    /// of the room.
    Over,
}

/// What the application said until now.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Told {
    activator: Activator,
    /// How often the sound was taken away.
    losses: u64,
    /// How often the system activated the session or took it, so that nobody
    /// else has to give it back.
    moves: u64,
    /// How often anything was said.
    words: u64,
}

/// Where the application says that the system activates the session, and that
/// it did. It never waits for the backend. A backend that is told nothing
/// activates the session itself.
#[derive(Clone, Debug, Default)]
pub struct Activation(Arc<Mutex<Told>>);

impl Activation {
    fn told(&self) -> MutexGuard<'_, Told> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn say(&self, what: impl FnOnce(&mut Told)) {
        let mut told = self.told();
        what(&mut told);
        told.words += 1;
    }

    /// The system activates the session from now on: for a call that begins,
    /// or one that is taken back. What is active stays so.
    pub fn is_of_the_system(&self) {
        self.say(|told| {
            if told.activator != Activator::SystemDid {
                told.activator = Activator::System;
            }
        });
    }

    /// The system activated the session.
    pub fn is_active(&self) {
        self.say(|told| {
            told.moves += 1;
            told.activator = Activator::SystemDid;
        });
    }

    /// The session is not active any more. While it is the system's nobody
    /// activates it until something else is said.
    pub fn is_not_active(&self) {
        self.say(|told| match told.activator {
            Activator::Nobody | Activator::Over => {}
            Activator::Client => {
                told.losses += 1;
                told.moves += 1;
            }
            Activator::System | Activator::SystemDid => {
                told.losses += 1;
                told.moves += 1;
                told.activator = Activator::Nobody;
            }
        });
    }

    /// The user ended the call of the system. The sound stops until something
    /// else is said. That is what they asked for, so it is no interruption.
    pub fn is_over(&self) {
        self.say(|told| {
            if matches!(told.activator, Activator::System | Activator::SystemDid) {
                told.losses += 1;
            }
            told.activator = Activator::Over;
        });
    }

    /// The backend activates the session itself: there is no call the system
    /// knows of.
    pub fn is_of_the_client(&self) {
        self.say(|told| told.activator = Activator::Client);
    }
}

/// What a word of the application changed.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Heard {
    /// The sound was taken away this often.
    pub(super) losses: u64,
    /// Whether the session is active now, if that changed.
    pub(super) active: Option<bool>,
    /// Whether an interruption lasts, or did, makes no difference any more.
    pub(super) settles: bool,
}

/// What the backend may do for its sound.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Right {
    /// Activate the session.
    Activate,
    /// Use it: the system activated it.
    Use,
    /// Wait for the system.
    Wait,
    /// Nothing, until the system says something else.
    Rest,
}

/// What became of the sound the system gave.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Gift {
    #[default]
    Good,
    /// An interruption took it, and the system may give it again.
    Taken,
    /// The unit did not work with it, and the system said nothing.
    Useless,
}

/// The backend's side of an [`Activation`].
#[derive(Debug, Default)]
pub(super) struct Follower {
    activation: Activation,
    heard: Told,
    gift: Gift,
    /// Since when the backend waits for the system.
    waits_since: Option<Instant>,
    /// The session was activated by the backend, which gives it back.
    is_own: bool,
}

impl Follower {
    pub(super) fn of(activation: Activation) -> Self {
        Self {
            activation,
            ..Self::default()
        }
    }

    /// Takes in what was said since this was called last.
    pub(super) fn listen(&mut self) -> Option<Heard> {
        let now = *self.activation.told();
        if now == self.heard {
            return None;
        }
        let before = core::mem::replace(&mut self.heard, now);
        self.waits_since = None;
        let losses = now.losses - before.losses;
        // The end of a call stops the sound too, and takes nothing.
        if now.moves != before.moves {
            self.is_own = false;
        }
        let active = match now.activator {
            Activator::SystemDid => {
                self.gift = Gift::Good;
                Some(true)
            }
            // What the system activated ends with its call.
            Activator::Client if !self.is_own => Some(false),
            _ if losses > 0 => Some(false),
            _ => None,
        };
        Some(Heard {
            losses,
            active,
            settles: matches!(
                now.activator,
                Activator::System | Activator::SystemDid | Activator::Over
            ),
        })
    }

    /// How often anything was said, heard or not.
    pub(super) fn words(&self) -> u64 {
        self.activation.told().words
    }

    /// Whether the system took the sound and has not said that it gives it
    /// again.
    pub(super) const fn rests(&self) -> bool {
        matches!(self.heard.activator, Activator::Nobody)
    }

    /// Something else took the sound at `now`, whoever activated the session.
    pub(super) const fn interrupted(&mut self, now: Instant) {
        self.gift = Gift::Taken;
        self.waits_since = Some(now);
    }

    /// The unit did not work with the sound it has.
    pub(super) fn doubt(&mut self) {
        if self.heard.activator == Activator::SystemDid && self.gift == Gift::Good {
            self.gift = Gift::Useless;
        }
    }

    /// That is over, and the system may give the sound again from now on.
    pub(super) const fn interruption_ended(&mut self) {
        self.waits_since = None;
    }

    /// What the backend may do for its sound at `now`. The first time it is to
    /// wait, the wait begins.
    pub(super) fn right(&mut self, now: Instant) -> Right {
        match self.heard.activator {
            Activator::Client => Right::Activate,
            Activator::Nobody => Right::Rest,
            Activator::Over => Right::Wait,
            Activator::SystemDid if self.gift == Gift::Good => Right::Use,
            Activator::SystemDid if self.gift == Gift::Useless => Right::Activate,
            Activator::System | Activator::SystemDid => {
                let since = *self.waits_since.get_or_insert(now);
                if now.saturating_duration_since(since) >= MOST_WAIT {
                    Right::Activate
                } else {
                    Right::Wait
                }
            }
        }
    }

    /// The backend activated the session.
    pub(super) const fn activated(&mut self) {
        self.is_own = true;
    }

    /// The call is over: whether the backend has to give the session back. One
    /// the system activated, the system ends.
    pub(super) const fn end(&mut self) -> bool {
        core::mem::replace(&mut self.is_own, false)
    }

    /// Lets the wait be as long as it may be, for the tests.
    #[cfg(test)]
    pub(super) fn has_waited(&mut self) {
        let since = self.waits_since.as_mut().expect("it waits");
        *since = since
            .checked_sub(MOST_WAIT)
            .expect("the machine runs longer");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SECOND: Duration = Duration::from_secs(1);

    fn followed() -> (Activation, Follower) {
        let activation = Activation::default();
        (activation.clone(), Follower::of(activation))
    }

    #[test]
    fn a_backend_that_is_told_nothing_activates_the_session_itself() {
        let (_, mut follower) = followed();
        assert_eq!(follower.listen(), None);
        assert_eq!(follower.right(Instant::now()), Right::Activate);
        follower.activated();
        assert!(follower.end(), "and gives it back");
    }

    #[test]
    fn the_wait_for_the_system_has_an_end() {
        let (activation, mut follower) = followed();
        activation.is_of_the_system();
        assert!(follower.listen().is_some());
        // The room takes a while to enter: only the backend's wait counts.
        let asked = Instant::now() + SECOND * 60;
        assert_eq!(follower.right(asked), Right::Wait);
        assert_eq!(follower.right(asked + MOST_WAIT - SECOND), Right::Wait);
        assert_eq!(follower.right(asked + MOST_WAIT), Right::Activate);
        // It is not begun anew when that fails.
        assert_eq!(follower.right(asked + MOST_WAIT + SECOND), Right::Activate);
    }

    #[test]
    fn a_word_that_is_said_again_begins_the_wait_anew() {
        let (activation, mut follower) = followed();
        activation.is_of_the_system();
        follower.listen();
        let asked = Instant::now();
        follower.right(asked);
        activation.is_not_active();
        activation.is_of_the_system();
        // Both are heard at once, and the loss between them counts.
        let heard = follower.listen().expect("something was said");
        assert_eq!((heard.losses, heard.active), (1, Some(false)));
        assert_eq!(follower.right(asked + MOST_WAIT), Right::Wait);
    }

    #[test]
    fn what_the_system_activated_is_not_given_back_by_the_backend() {
        let (activation, mut follower) = followed();
        activation.is_of_the_system();
        activation.is_active();
        let heard = follower.listen().expect("something was said");
        assert_eq!((heard.losses, heard.active), (0, Some(true)));
        assert_eq!(follower.right(Instant::now()), Right::Use);
        assert!(!follower.end());
        // Nor when the call of the system is over before the backend's.
        activation.is_of_the_client();
        assert_eq!(follower.listen().and_then(|it| it.active), Some(false));
        assert!(!follower.end());
    }

    #[test]
    fn a_session_that_is_active_already_stays_so() {
        let (activation, mut follower) = followed();
        follower.activated();
        activation.is_of_the_system();
        assert_eq!(follower.listen().and_then(|it| it.active), None);
        activation.is_active();
        activation.is_of_the_system();
        follower.listen();
        assert_eq!(follower.right(Instant::now()), Right::Use);
    }

    #[test]
    fn a_sound_the_system_took_is_nobodys_until_it_says_so() {
        let (activation, mut follower) = followed();
        activation.is_active();
        activation.is_not_active();
        activation.is_not_active();
        let heard = follower.listen().expect("something was said");
        assert_eq!((heard.losses, heard.settles), (1, false), "taken once");
        assert!(follower.rests());
        let now = Instant::now();
        assert_eq!(follower.right(now + SECOND * 3_600), Right::Rest);
        activation.is_of_the_system();
        assert!(follower.listen().is_some_and(|it| it.settles));
        assert!(!follower.rests());
        assert_eq!(follower.right(now), Right::Wait);
        activation.is_active();
        follower.listen();
        assert_eq!(follower.right(now), Right::Use);
    }

    #[test]
    fn what_the_unit_cannot_use_is_activated_by_the_backend_at_once() {
        let (activation, mut follower) = followed();
        let now = Instant::now();
        // Only what the system gave can be of no use.
        activation.is_of_the_system();
        follower.listen();
        follower.doubt();
        assert_eq!(follower.right(now), Right::Wait);
        activation.is_active();
        follower.listen();
        assert_eq!(follower.right(now), Right::Use);
        follower.doubt();
        assert_eq!(follower.right(now), Right::Activate);
        follower.activated();
        // The system says it again, and it is the system's to end.
        activation.is_active();
        follower.listen();
        assert_eq!(follower.right(now), Right::Use);
        assert!(!follower.end());
        // An interruption is one like any other.
        follower.doubt();
        follower.interrupted(now);
        follower.interruption_ended();
        assert_eq!(follower.right(now), Right::Wait);
    }

    #[test]
    fn after_the_end_of_the_call_nobody_activates_the_session_and_nothing_is_taken() {
        let (activation, mut follower) = followed();
        activation.is_active();
        follower.listen();
        activation.is_over();
        let heard = follower.listen().expect("something was said");
        let told = (heard.losses, heard.active, heard.settles);
        assert_eq!(told, (1, Some(false), true));
        // The system takes the sound after that, and it stays an end.
        activation.is_not_active();
        assert_eq!(follower.listen().map(|it| it.losses), Some(0));
        assert!(!follower.rests());
        let later = Instant::now() + SECOND * 3_600;
        assert_eq!(follower.right(later), Right::Wait);
        assert_eq!(follower.right(later + MOST_WAIT), Right::Wait);
        activation.is_of_the_system();
        follower.listen();
        assert_eq!(follower.right(later), Right::Wait);
        assert_eq!(follower.right(later + MOST_WAIT), Right::Activate);
        // What the backend activated by then is still its own to give back.
        follower.activated();
        activation.is_over();
        assert_eq!(follower.listen().map(|it| it.losses), Some(1));
        assert!(follower.end());
    }

    #[test]
    fn who_gives_the_session_back_does_not_depend_on_when_the_backend_listens() {
        let (activation, mut follower) = followed();
        activation.is_of_the_system();
        follower.listen();
        follower.activated();
        // The end and the room that is left are heard at once.
        activation.is_over();
        activation.is_of_the_client();
        let heard = follower.listen().expect("something was said");
        assert_eq!((heard.losses, heard.active), (1, Some(false)));
        assert!(follower.end(), "nobody took it");
        // The system had it in between, and ends it.
        activation.is_of_the_system();
        follower.listen();
        follower.activated();
        activation.is_active();
        activation.is_over();
        activation.is_of_the_client();
        follower.listen();
        assert!(!follower.end());
    }

    #[test]
    fn a_client_that_activates_itself_is_not_left_without_its_sound() {
        // The end of a call the system knew comes late.
        let (activation, mut follower) = followed();
        activation.is_not_active();
        assert_eq!(follower.listen().map(|it| it.losses), Some(1));
        assert!(!follower.rests());
        assert_eq!(follower.right(Instant::now()), Right::Activate);
    }

    #[test]
    fn after_an_interruption_the_system_comes_first_and_the_backend_next() {
        let (activation, mut follower) = followed();
        activation.is_active();
        follower.listen();
        let began = Instant::now();
        follower.interrupted(began);
        // Nobody said that it ended, and the backend asks for its sound.
        assert_eq!(follower.right(began + SECOND * 10), Right::Activate);
        follower.interruption_ended();
        let ended = began + SECOND * 60;
        assert_eq!(follower.right(ended), Right::Wait);
        assert_eq!(follower.right(ended + MOST_WAIT), Right::Activate);
        activation.is_active();
        follower.listen();
        assert_eq!(follower.right(ended), Right::Use);
    }
}
