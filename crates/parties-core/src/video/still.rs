//! When a share sends a preview picture of itself, for the members of the
//! room who do not watch it (`docs/architecture/08-client-design.md`
//! section 5.5, `docs/architecture/03-protocol-v2.md` section 6.6).
//!
//! Pure: time is an argument. The session's task asks the schedule what is
//! due and tells it how each step ended; the steps themselves are made
//! elsewhere, none of them on the capture thread or in the encoder's way:
//!
//! ```text
//! due ─▶ the capture keeps its next picture (`PreviewSlot::want_still`)
//!     ─▶ scaled and made a PNG on the blocking pool (`parties_video::still`)
//!     ─▶ sent on a stream of its own, below the frames of the video
//!     ─▶ the next one is due an interval after this one was
//! ```
//!
//! - **The first** is due the moment the share is live: it is made of the
//!   first picture the source captures after that.
//! - **Then one an interval**
//!   ([`TRACK_PREVIEW_INTERVAL`](parties_proto::limits::TRACK_PREVIEW_INTERVAL),
//!   or what the host says: [`VideoHost::with_preview_interval`](super::VideoHost::with_preview_interval)),
//!   counted from when the one before was due, so that a slow step does
//!   not push the pictures apart. One is under way at a time: a step that
//!   takes longer than the interval delays the next.
//! - **A picture that was not made or not taken** (the PNG could not be
//!   made, the server refused it, the stream failed) is not tried again:
//!   the next one is due at its time. A server that says when it takes
//!   the next is not asked before then.
//! - **A share without pictures in memory** (a capture on the GPU that
//!   cannot be read back) has no previews: the schedule ends.

use core::time::Duration;

use tokio::time::Instant;

/// Where the preview picture that is under way stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Phase {
    /// The share sends none: it is not live, or it cannot.
    Off,
    /// The next one is due at this moment.
    Waiting { due: Instant },
    /// The capture was asked for a picture.
    Capturing { asked: Instant },
    /// The picture is being scaled and made a PNG.
    Encoding { asked: Instant },
    /// The PNG is on its way to the server.
    Sending { asked: Instant },
}

/// How the sending of a preview picture ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum StillSent {
    /// The server has it.
    Stored,
    /// The server said it takes the next one this long from now.
    TooSoon(Duration),
    /// It was refused otherwise, or its stream failed.
    Failed,
}

/// The schedule of the preview pictures of one share. See the
/// [module documentation](self).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct StillSchedule {
    interval: Duration,
    phase: Phase,
}

impl StillSchedule {
    /// The schedule of a share that is not live.
    pub(crate) const fn off() -> Self {
        Self {
            interval: Duration::ZERO,
            phase: Phase::Off,
        }
    }

    /// The share is live at `now`: its first picture is due, and one
    /// every `interval` after it.
    pub(crate) const fn start(&mut self, interval: Duration, now: Instant) {
        self.interval = interval;
        self.phase = Phase::Waiting { due: now };
    }

    /// The share ended, or it has no pictures to make previews of.
    pub(crate) const fn stop(&mut self) {
        self.phase = Phase::Off;
    }

    /// Whether a picture is due at `now` and none is under way: the
    /// capture is to be asked for one, and the schedule waits for it from
    /// now on.
    pub(crate) fn due(&mut self, now: Instant) -> bool {
        match self.phase {
            Phase::Waiting { due } if due <= now => {
                self.phase = Phase::Capturing { asked: due };
                true
            }
            _ => false,
        }
    }

    /// Whether the capture was asked for a picture that has not come.
    pub(crate) const fn capturing(&self) -> bool {
        matches!(self.phase, Phase::Capturing { .. })
    }

    /// Whether a picture is being made a PNG.
    pub(crate) const fn encoding(&self) -> bool {
        matches!(self.phase, Phase::Encoding { .. })
    }

    /// Whether a PNG is on its way to the server.
    pub(crate) const fn sending(&self) -> bool {
        matches!(self.phase, Phase::Sending { .. })
    }

    /// The capture handed its picture over: it is being made a PNG.
    pub(crate) const fn captured(&mut self) {
        if let Phase::Capturing { asked } = self.phase {
            self.phase = Phase::Encoding { asked };
        }
    }

    /// The PNG was made and is being sent (`true`), or could not be made:
    /// then the next picture is due at its time.
    pub(crate) fn encoded(&mut self, made: bool, now: Instant) {
        if let Phase::Encoding { asked } = self.phase {
            self.phase = if made {
                Phase::Sending { asked }
            } else {
                self.next(asked, now, Duration::ZERO)
            };
        }
    }

    /// The sending ended: the next picture is due an interval after this
    /// one was, and not before the server takes one.
    pub(crate) fn sent(&mut self, outcome: StillSent, now: Instant) {
        if let Phase::Sending { asked } = self.phase {
            let wait = match outcome {
                StillSent::TooSoon(wait) => wait,
                StillSent::Stored | StillSent::Failed => Duration::ZERO,
            };
            self.phase = self.next(asked, now, wait);
        }
    }

    /// The wait for the picture after the one that was due at `asked`: an
    /// interval after it, never in the past, and not before `wait` from
    /// now.
    fn next(&self, asked: Instant, now: Instant, wait: Duration) -> Phase {
        let regular = asked.checked_add(self.interval).unwrap_or(now);
        let earliest = now.checked_add(wait).unwrap_or(now);
        Phase::Waiting {
            due: regular.max(earliest),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MINUTE: Duration = Duration::from_secs(60);

    fn at(start: Instant, seconds: u64) -> Instant {
        start + Duration::from_secs(seconds)
    }

    /// Takes one picture through every step, each `step` seconds apart.
    fn round(schedule: &mut StillSchedule, start: Instant, from: u64, outcome: StillSent) {
        assert!(schedule.due(at(start, from)));
        assert!(schedule.capturing());
        schedule.captured();
        assert!(schedule.encoding());
        schedule.encoded(true, at(start, from));
        assert!(schedule.sending());
        schedule.sent(outcome, at(start, from + 1));
    }

    #[test]
    fn the_first_is_due_at_once_and_then_one_an_interval() {
        let start = Instant::now();
        let mut schedule = StillSchedule::off();
        assert!(!schedule.due(start), "a share that is not live sends none");
        schedule.start(MINUTE, start);
        round(&mut schedule, start, 0, StillSent::Stored);
        // Not before the interval is over, counted from when the first
        // was due and not from when it arrived.
        assert!(!schedule.due(at(start, 59)));
        round(&mut schedule, start, 60, StillSent::Stored);
        assert!(!schedule.due(at(start, 119)));
        assert!(schedule.due(at(start, 120)));
    }

    #[test]
    fn one_is_under_way_at_a_time() {
        let start = Instant::now();
        let mut schedule = StillSchedule::off();
        schedule.start(MINUTE, start);
        assert!(schedule.due(start));
        // The capture has not answered: nothing more is asked of it.
        assert!(!schedule.due(at(start, 300)));
        schedule.captured();
        assert!(!schedule.due(at(start, 300)));
        schedule.encoded(true, at(start, 300));
        assert!(!schedule.due(at(start, 300)));
        // It took five minutes: the next one is due now, not five times.
        schedule.sent(StillSent::Stored, at(start, 300));
        assert!(schedule.due(at(start, 300)));
        assert!(!schedule.due(at(start, 300)));
    }

    #[test]
    fn a_picture_that_was_not_made_or_not_taken_waits_for_the_next() {
        let start = Instant::now();
        let mut schedule = StillSchedule::off();
        schedule.start(MINUTE, start);
        assert!(schedule.due(start));
        schedule.captured();
        schedule.encoded(false, at(start, 1));
        assert!(!schedule.due(at(start, 59)));
        round(&mut schedule, start, 60, StillSent::Failed);
        assert!(!schedule.due(at(start, 119)));
        assert!(schedule.due(at(start, 120)));
    }

    #[test]
    fn a_server_that_says_when_is_not_asked_before() {
        let start = Instant::now();
        let mut schedule = StillSchedule::off();
        schedule.start(Duration::from_secs(5), start);
        // Sent at 0, answered at 1: "in twenty seconds".
        round(
            &mut schedule,
            start,
            0,
            StillSent::TooSoon(Duration::from_secs(20)),
        );
        assert!(!schedule.due(at(start, 5)));
        assert!(!schedule.due(at(start, 20)));
        assert!(schedule.due(at(start, 21)));
    }

    #[test]
    fn steps_out_of_turn_change_nothing() {
        let start = Instant::now();
        let mut schedule = StillSchedule::off();
        schedule.captured();
        schedule.encoded(true, start);
        schedule.sent(StillSent::Stored, start);
        assert_eq!(schedule, StillSchedule::off());

        schedule.start(MINUTE, start);
        let waiting = schedule;
        schedule.captured();
        schedule.sent(StillSent::Stored, start);
        assert_eq!(schedule, waiting);

        // A share that ended while its picture was under way.
        assert!(schedule.due(start));
        schedule.stop();
        schedule.captured();
        schedule.encoded(true, start);
        assert!(!schedule.capturing() && !schedule.encoding() && !schedule.sending());
        assert!(!schedule.due(at(start, 3600)));
    }
}
