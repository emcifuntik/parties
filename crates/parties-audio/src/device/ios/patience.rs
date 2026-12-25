//! When something is tried again although it failed, so that the tries
//! neither harm what works nor go on for ever without a word.
//!
//! The owner of the devices opens a direction that waits once a second. That
//! costs nothing while nothing runs. Three things cost something:
//!
//! - **The microphone while the speakers run.** Turning the input on stops
//!   the unit, and so does turning it off again when it was refused: two gaps
//!   for each try. A refusal stands for [`TRY_AGAIN`], and is answered without
//!   touching the unit ([`Patience`]).
//! - **Units that stand still.** One that starts and then calls nobody opens
//!   without an error each time. After [`MOST_STILL_UNITS`] the next one waits
//!   too, and meanwhile the user is told that there is no sound
//!   ([`Stillness`]).
//! - **Units that hang.** Each is left behind with its memory. After
//!   [`MOST_LEFT_BEHIND`] no other is made until the media services started
//!   anew ([`LeftBehind`]).
//!
//! A wait ends early when something around the client changed
//! ([`Surroundings`]), because that may be what was in the way. A try may
//! change something by itself, so no more than [`MOST_EARLY_TRIES`] in a row
//! follow from that.

use core::time::Duration;
use std::time::Instant;

use crate::device::{DeviceError, DeviceId};

/// How long a refusal stands: seldom enough for the gap a try leaves in what
/// is heard, and soon enough for a user whose microphone is off. Chosen, not
/// measured.
pub(super) const TRY_AGAIN: Duration = Duration::from_secs(30);

/// How many tries in a row a change may bring forward.
pub(super) const MOST_EARLY_TRIES: u32 = 3;

/// How many units in a row may stand still before the next one waits.
pub(super) const MOST_STILL_UNITS: u32 = 3;

/// How many units that hang are left behind before no other is made.
pub(super) const MOST_LEFT_BEHIND: u32 = 3;

/// What a try depends on, as far as the client is told.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct Surroundings {
    /// How often an interruption or the media services began or ended, or the
    /// application came to the front.
    pub(super) changes: u64,
    /// The devices of a call, in the order of their identifiers.
    pub(super) devices: Vec<DeviceId>,
    /// The one in use.
    pub(super) used: Option<DeviceId>,
}

fn after(changes: u64) -> Surroundings {
    Surroundings {
        changes,
        ..Surroundings::default()
    }
}

/// A refusal that stands.
#[derive(Debug)]
struct Wait {
    error: DeviceError,
    /// What was around before the try that was refused.
    around: Surroundings,
    until: Instant,
    /// How many tries in a row did not wait.
    early: u32,
}

/// The patience with one thing that is refused.
#[derive(Debug, Default)]
pub(super) struct Patience(Option<Wait>);

impl Patience {
    /// The refusal that stands, when a try now is too soon.
    pub(super) fn answer(&self, now: Instant, around: &Surroundings) -> Option<DeviceError> {
        let wait = self.0.as_ref()?;
        let changed = wait.around != *around && wait.early < MOST_EARLY_TRIES;
        (now < wait.until && !changed).then(|| wait.error.clone())
    }

    /// A try was refused. `around` is from before it, so that what the try
    /// itself moves for a moment is no change.
    pub(super) fn refused(&mut self, error: DeviceError, now: Instant, around: Surroundings) {
        let early = match &self.0 {
            Some(wait) if now < wait.until => wait.early + 1,
            _ => 0,
        };
        self.0 = Some(Wait {
            error,
            around,
            until: now + TRY_AGAIN,
            early,
        });
    }

    /// It works, or what was in the way is known to be gone.
    pub(super) fn forget(&mut self) {
        self.0 = None;
    }
}

/// The units that started and then called nobody.
#[derive(Debug, Default)]
pub(super) struct Stillness {
    in_a_row: u32,
    patience: Patience,
}

impl Stillness {
    /// The answer to whoever wants another unit too soon. The route does not
    /// end this wait: without a call it is another one than in it.
    pub(super) fn answer(&self, now: Instant, changes: u64) -> Option<DeviceError> {
        self.patience.answer(now, &after(changes))
    }

    /// A unit stood still, and is gone.
    pub(super) fn stood_still(&mut self, now: Instant, changes: u64) {
        self.in_a_row += 1;
        if self.in_a_row >= MOST_STILL_UNITS {
            // It is worth another try, and the user is told meanwhile.
            self.patience
                .refused(DeviceError::Interrupted, now, after(changes));
        }
    }

    /// A unit has worked for `time`. One that only calls at first does not
    /// count as one that works.
    pub(super) fn worked(&mut self, time: Duration) {
        if time >= TRY_AGAIN {
            *self = Self::default();
        }
    }
}

/// The units that hang.
#[derive(Debug, Default)]
pub(super) struct LeftBehind {
    /// All of them, for the log.
    pub(super) all: u32,
    /// Those since the media services started anew. They ran the units from
    /// before, which so are dead.
    since_reset: u32,
    resets: u64,
}

impl LeftBehind {
    /// Another one hangs, after so many starts of the media services.
    /// Returns how many there are.
    pub(super) const fn add(&mut self, resets: u64) -> u32 {
        self.follow(resets);
        self.since_reset += 1;
        self.all += 1;
        self.all
    }

    /// Whether no other unit is made.
    pub(super) const fn are_too_many(&mut self, resets: u64) -> bool {
        self.follow(resets);
        self.since_reset >= MOST_LEFT_BEHIND
    }

    const fn follow(&mut self, resets: u64) {
        if self.resets != resets {
            self.resets = resets;
            self.since_reset = 0;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SECOND: Duration = Duration::from_secs(1);

    #[test]
    fn a_refusal_stands_for_its_time_or_until_something_changes() {
        let mut patience = Patience::default();
        let now = Instant::now();
        assert_eq!(patience.answer(now, &after(0)), None);
        patience.refused(DeviceError::Interrupted, now, after(0));
        let stands = Some(DeviceError::Interrupted);
        assert_eq!(patience.answer(now, &after(0)), stands);
        assert_eq!(patience.answer(now + TRY_AGAIN - SECOND, &after(0)), stands);
        assert_eq!(patience.answer(now + TRY_AGAIN, &after(0)), None);
        assert_eq!(patience.answer(now, &after(1)), None);
        patience.forget();
        assert_eq!(patience.answer(now, &after(0)), None);
    }

    #[test]
    fn changes_that_follow_from_the_tries_do_not_keep_them_going() {
        let mut patience = Patience::default();
        let now = Instant::now();
        // Each second something else is around.
        let tries = |patience: &mut Patience, seconds: core::ops::Range<u32>| {
            let mut tries = Vec::new();
            for second in seconds {
                let (now, around) = (now + SECOND * second, after(second.into()));
                if patience.answer(now, &around).is_none() {
                    tries.push(second);
                    patience.refused(DeviceError::Interrupted, now, around);
                }
            }
            tries
        };
        let wait = TRY_AGAIN.as_secs() as u32;
        let first: Vec<u32> = (0..=MOST_EARLY_TRIES).collect();
        assert_eq!(tries(&mut patience, 0..wait), first);
        // Then once, and as many early ones again.
        let next = MOST_EARLY_TRIES + wait;
        assert_eq!(tries(&mut patience, wait..next + 1), [next]);
    }

    #[test]
    fn units_that_stand_still_wait_from_the_third_in_a_row() {
        let mut stillness = Stillness::default();
        let now = Instant::now();
        for _ in 1..MOST_STILL_UNITS {
            stillness.stood_still(now, 0);
            // A few calls at first are no sound.
            stillness.worked(SECOND);
            assert_eq!(stillness.answer(now, 0), None);
        }
        stillness.stood_still(now, 0);
        assert!(stillness.answer(now, 0).is_some());
        // The one after the wait stands still too.
        let later = now + TRY_AGAIN;
        assert_eq!(stillness.answer(later, 0), None);
        stillness.stood_still(later, 0);
        assert!(stillness.answer(later, 0).is_some());
        // One that works ends the row.
        stillness.worked(TRY_AGAIN);
        stillness.stood_still(later, 0);
        assert_eq!(stillness.answer(later, 0), None);
    }

    #[test]
    fn units_are_left_behind_up_to_a_number_for_each_start_of_the_services() {
        let mut left = LeftBehind::default();
        for resets in 0..2 {
            for _ in 0..MOST_LEFT_BEHIND {
                assert!(!left.are_too_many(resets));
                left.add(resets);
            }
            assert!(left.are_too_many(resets));
        }
        assert_eq!(left.all, MOST_LEFT_BEHIND * 2);
    }
}
