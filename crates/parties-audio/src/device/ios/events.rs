//! What the system tells the session, and what follows from it.
//!
//! The notifications come on threads of the system, some on the main one and
//! some on others, at any moment. They only write here ([`SessionLog::note`]);
//! the thread that owns the devices reads it when it polls. The lock around
//! this is never held while the session is asked for anything, because the
//! session may tell something before it answers.
//!
//! # Interruptions
//!
//! An interruption takes the sound away from the running call. Its end only
//! says that the sound can be asked for again, and the session is activated
//! by the next stream that opens. Whether the system thinks the sound should
//! go on by itself makes no difference to a room the user is still in.
//!
//! The end may never be told: Apple's guide for interruptions says so of an
//! application that was suspended meanwhile. So an interrupted call asks for
//! its sound by itself, once in [`ASK_AGAIN`]. The session refuses as long as
//! something more important has it (`refusal`); when it agrees, the
//! interruption is over.
//!
//! One may also be over before anybody looked. The system stopped the unit
//! all the same, so each unit from before is one too old
//! ([`SessionLog::losses`]).
//!
//! # Media services
//!
//! When the process that does the sound of the phone dies, everything made
//! with it is dead, and the session has forgotten its category. That is an
//! interruption until the services are back.
//!
//! # The application
//!
//! That it came to the front is no notification of the session. The
//! application says it ([`Front`]), and it counts as a change around the
//! client: behind a locked screen the system refuses what it allows in front.
//!
//! It also says when the system activates the session in place of the client,
//! and that it took the sound away again ([`super::activation`]). That lasts
//! like an interruption, and nobody asks for the sound meanwhile. What was said
//! is taken in whenever somebody looks at the log.

use core::time::Duration;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Instant;

use super::activation::{Activation, Follower, Heard, Right};
use super::route::Route;
use crate::device::call::{CallState, SoundFocus};

/// How often an interrupted call asks for its sound by itself: soon enough
/// for a user who comes back to a silent room, and seldom enough not to be in
/// the way of what interrupts. Chosen, not measured.
pub(super) const ASK_AGAIN: Duration = Duration::from_secs(10);

/// What a notification says.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Event {
    InterruptionBegan,
    InterruptionEnded,
    /// The sound goes somewhere else, or may.
    RouteMoved,
    /// The same, because a device went away.
    DeviceGone,
    ServicesLost,
    ServicesReset,
}

impl Event {
    /// A notification of an interruption, by its
    /// `AVAudioSessionInterruptionType`.
    pub(super) const fn of_interruption(kind: usize) -> Option<Self> {
        match kind {
            0 => Some(Self::InterruptionEnded),
            1 => Some(Self::InterruptionBegan),
            _ => None,
        }
    }

    /// A notification of a changed route, by its
    /// `AVAudioSessionRouteChangeReason`. Nothing for what this client does
    /// itself: another category (3), the loudspeaker in place of what is
    /// connected (4), the same ports set up differently (8). An order must
    /// not look like the reason for the next one.
    pub(super) const fn of_route(reason: usize) -> Option<Self> {
        match reason {
            2 => Some(Self::DeviceGone),
            3 | 4 | 8 => None,
            _ => Some(Self::RouteMoved),
        }
    }
}

/// How much was known of the session when something was asked of it. What
/// the session answers counts only if nothing happened meanwhile.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Asked(u64);

/// Where the application says that it came to the front. What was refused
/// before is tried again then and not when its wait is over.
#[derive(Clone, Debug, Default)]
pub struct Front(Arc<AtomicU64>);

impl Front {
    /// The application is in front from now on. Never waits.
    pub fn came(&self) {
        self.0.fetch_add(1, Ordering::Relaxed);
    }

    fn times(&self) -> u64 {
        self.0.load(Ordering::Relaxed)
    }
}

/// What is known of the session.
#[derive(Debug, Default)]
pub(super) struct SessionLog {
    /// Between the begin and the end of a call.
    runs: bool,
    active: bool,
    /// The category that is set, by its one variable part: whether the
    /// loudspeaker is the default.
    category: Option<bool>,
    /// While the call is interrupted: when it asks for its sound next.
    asks_at: Option<Instant>,
    /// See [`SessionLog::losses`].
    losses: u64,
    /// How often an interruption ended.
    ends: u64,
    /// See [`SessionLog::resets`].
    resets: u64,
    /// See [`SessionLog::changes`].
    front: Front,
    /// Who activates the session.
    follower: Follower,
    /// Where the sound goes.
    pub(super) route: Route,
}

/// The log as the notifications and the session share it.
#[derive(Clone, Debug, Default)]
pub(super) struct SharedLog(Arc<Mutex<SessionLog>>);

impl SharedLog {
    /// The log of a program that says at `front` when it comes there.
    pub(super) fn new(front: Front) -> Self {
        Self(Arc::new(Mutex::new(SessionLog {
            front,
            ..SessionLog::default()
        })))
    }

    /// The same log, for a program that says at `activation` when the system
    /// activates the session.
    #[must_use]
    pub(super) fn following(self, activation: Activation) -> Self {
        self.lock().follower = Follower::of(activation);
        self
    }

    /// The log, for a moment. Nothing is asked of the system meanwhile.
    pub(super) fn lock(&self) -> MutexGuard<'_, SessionLog> {
        let mut log = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        log.listen();
        log
    }
}

impl SessionLog {
    /// Takes in what the application said of the activation.
    fn listen(&mut self) {
        let Some(Heard {
            losses,
            active,
            settles,
        }) = self.follower.listen()
        else {
            return;
        };
        self.losses += losses;
        self.active = active.unwrap_or(self.active);
        if settles {
            self.asks_at = None;
        }
    }

    /// Writes down what a notification says.
    pub(super) fn note(&mut self, event: Event, now: Instant) {
        match event {
            Event::InterruptionBegan => {
                self.losses += 1;
                self.active = false;
                self.interrupt(now);
            }
            Event::InterruptionEnded => {
                self.ends += 1;
                self.follower.interruption_ended();
                self.asks_at = None;
            }
            Event::RouteMoved => self.route.moved(),
            Event::DeviceGone => self.route.device_gone(),
            Event::ServicesLost => {
                self.forget_the_services();
                self.interrupt(now);
            }
            Event::ServicesReset => {
                self.resets += 1;
                self.forget_the_services();
                self.follower.interrupted(now);
                self.follower.interruption_ended();
                self.asks_at = None;
            }
        }
    }

    /// Without a call there is nothing to interrupt: the sound is asked for
    /// when one begins.
    fn interrupt(&mut self, now: Instant) {
        self.follower.interrupted(now);
        if self.runs {
            self.asks_at = Some(now + ASK_AGAIN);
        }
    }

    const fn forget_the_services(&mut self) {
        self.losses += 1;
        self.active = false;
        self.category = None;
    }

    /// How often the sound was taken away: by an interruption, or because
    /// the media services were lost or came back. A unit that was made
    /// before, and an answer of the session from before, are old ones.
    pub(super) const fn losses(&self) -> u64 {
        self.losses
    }

    /// How often the media services started anew.
    pub(super) const fn resets(&self) -> u64 {
        self.resets
    }

    /// How often an interruption or the media services began or ended, the
    /// application came to the front, or it said something of the activation.
    pub(super) fn changes(&self) -> u64 {
        self.losses + self.ends + self.front.times() + self.words()
    }

    /// How often the application said something of the activation.
    pub(super) fn words(&self) -> u64 {
        self.follower.words()
    }

    /// What the call is told. The system does not say here whether the
    /// interruption is a telephone call, and it makes no difference.
    pub(super) const fn state(&self) -> CallState {
        CallState {
            focus: if self.asks_at.is_some() || self.follower.rests() {
                SoundFocus::LostForATime
            } else {
                SoundFocus::Kept
            },
            telephone_call: false,
        }
    }

    pub(super) const fn runs(&self) -> bool {
        self.runs
    }

    pub(super) const fn is_active(&self) -> bool {
        self.active
    }

    pub(super) const fn category(&self) -> Option<bool> {
        self.category
    }

    /// What the call may do for its sound at `now`.
    pub(super) fn right(&mut self, now: Instant) -> Right {
        self.follower.right(now)
    }

    /// The call activated the session, and gives it back.
    pub(super) const fn is_own(&mut self) {
        self.follower.activated();
    }

    /// Something is asked of the session now.
    pub(super) const fn ask(&self) -> Asked {
        Asked(self.losses)
    }

    /// The session took a category.
    pub(super) const fn category_set(&mut self, asked: Asked, default_to_speaker: bool) {
        if asked.0 == self.losses {
            self.category = Some(default_to_speaker);
        }
    }

    /// The session was activated: whether the call has its sound now. An
    /// interruption that waited for an end nobody told is over.
    pub(super) const fn activated(&mut self, asked: Asked) -> bool {
        if asked.0 == self.losses {
            self.active = true;
            self.asks_at = None;
        }
        self.active
    }

    /// Whether an interrupted call asks for its sound now. It does so once,
    /// and again after [`ASK_AGAIN`].
    pub(super) fn asks_now(&mut self, now: Instant) -> bool {
        let due = self.asks_at.is_some_and(|at| at <= now);
        if due {
            self.asks_at = Some(now + ASK_AGAIN);
        }
        due
    }

    /// The unit did not work, so the session may have lost the sound without
    /// a word: it is activated again before the next try, by the call itself
    /// if the system had done it.
    pub(super) fn doubt(&mut self) {
        self.active = false;
        self.follower.doubt();
    }

    /// A call begins.
    pub(super) const fn begin(&mut self) {
        self.runs = true;
    }

    /// The call is over, or did not begin. Whether the session is to be given
    /// back: not when the system activated it.
    pub(super) fn end(&mut self) -> bool {
        self.runs = false;
        self.active = false;
        self.asks_at = None;
        self.route.end();
        self.follower.end()
    }

    /// See [`Follower::has_waited`].
    #[cfg(test)]
    pub(super) fn has_waited(&mut self) {
        self.follower.has_waited();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SECOND: Duration = Duration::from_secs(1);

    /// A call that runs and has its sound.
    fn in_a_call() -> SessionLog {
        let mut log = SessionLog::default();
        log.begin();
        let asked = log.ask();
        log.category_set(asked, true);
        assert!(log.activated(asked));
        log
    }

    #[test]
    fn the_numbers_are_those_of_the_header() {
        assert_eq!(Event::of_interruption(1), Some(Event::InterruptionBegan));
        assert_eq!(Event::of_interruption(0), Some(Event::InterruptionEnded));
        assert_eq!(Event::of_interruption(2), None);
        assert_eq!(Event::of_route(2), Some(Event::DeviceGone));
        // Unknown, a new device, the end of a sleep, no route at all, and
        // what a later system may say.
        for reason in [0, 1, 6, 7, 99] {
            assert_eq!(Event::of_route(reason), Some(Event::RouteMoved));
        }
        for ours in [3, 4, 8] {
            assert_eq!(Event::of_route(ours), None);
        }
    }

    #[test]
    fn an_interruption_lasts_until_its_end_is_told() {
        let mut log = in_a_call();
        let now = Instant::now();
        assert!(!log.state().interrupts());
        log.note(Event::InterruptionBegan, now);
        assert!(log.state().interrupts());
        assert!(!log.is_active());
        log.note(Event::InterruptionEnded, now + SECOND);
        assert!(!log.state().interrupts());
        assert!(!log.is_active(), "the next stream asks for the sound");
        assert_eq!(log.category(), Some(true), "that is not forgotten");
    }

    #[test]
    fn an_interruption_without_an_end_is_asked_about_now_and_then() {
        let mut log = in_a_call();
        let began = Instant::now();
        log.note(Event::InterruptionBegan, began);
        let asks: Vec<u64> = (0..30)
            .filter(|&second| log.asks_now(began + SECOND * second as u32))
            .collect();
        assert_eq!(asks, [10, 20]);
        assert!(log.state().interrupts(), "asking alone ends nothing");
        let asked = log.ask();
        assert!(log.activated(asked));
        assert!(!log.state().interrupts());
        assert!(!log.asks_now(began + SECOND * 60));
    }

    #[test]
    fn an_interruption_that_comes_while_the_session_answers_counts() {
        let mut log = in_a_call();
        log.note(Event::InterruptionEnded, Instant::now());
        log.doubt();
        let asked = log.ask();
        log.note(Event::InterruptionBegan, Instant::now());
        assert!(!log.activated(asked));
        assert!(log.state().interrupts());
        // One that also ended meanwhile leaves a session to activate again.
        let asked = log.ask();
        log.note(Event::InterruptionBegan, Instant::now());
        log.note(Event::InterruptionEnded, Instant::now());
        assert!(!log.activated(asked));
        assert!(!log.state().interrupts());
    }

    #[test]
    fn lost_media_services_take_the_category_with_them() {
        let mut log = in_a_call();
        let asked = log.ask();
        log.note(Event::ServicesLost, Instant::now());
        assert!(log.state().interrupts());
        assert_eq!((log.category(), log.losses()), (None, 1));
        log.category_set(asked, true);
        assert_eq!(log.category(), None, "an answer from before");
        log.note(Event::ServicesReset, Instant::now());
        assert!(!log.state().interrupts());
        assert!(!log.is_active());
        assert_eq!((log.category(), log.losses()), (None, 2));
    }

    #[test]
    fn media_services_that_come_back_without_having_been_lost_count_too() {
        let mut log = in_a_call();
        log.note(Event::ServicesReset, Instant::now());
        assert!(!log.is_active());
        assert_eq!((log.category(), log.losses()), (None, 1));
    }

    #[test]
    fn nothing_interrupts_a_call_that_does_not_run() {
        let mut log = SessionLog::default();
        log.note(Event::InterruptionBegan, Instant::now());
        log.note(Event::ServicesLost, Instant::now());
        assert!(!log.state().interrupts());
        assert_eq!(log.losses(), 2);
        // An interruption the call did not outlive is not the next one's.
        let mut log = in_a_call();
        log.note(Event::InterruptionBegan, Instant::now());
        log.end();
        assert!(!log.state().interrupts());
        // Neither is an end that comes late.
        log.begin();
        log.note(Event::InterruptionEnded, Instant::now());
        assert!(!log.state().interrupts());
    }
}
