//! Frame pacing: which captured frames go on toward the encoder.
//!
//! The pipeline owns the pacing, not the source: a screen is captured at
//! the display's refresh rate, a camera at the rate of its format, and the
//! pipeline thins that down to the frame rate of the share. This is the
//! phase accumulator of the C++ capture callback (`App::start_share`'s
//! frame-rate limiter, `client/src/windows/app.cpp`): the deadline advances
//! by one interval per admitted frame, so jitter in the delivery does not
//! bleed the rate below the target, and a stall longer than one interval
//! re-anchors the deadline instead of bursting to catch up.
//!
//! One difference, on purpose: a frame that arrives up to a quarter of an
//! interval before its deadline is admitted ([`FramePacer::tolerance_us`]).
//! The C++ compares to the deadline exactly, which drops every other frame
//! when the source runs at the target rate and its deliveries jitter by a
//! little (a 60 Hz display shared at 60 fps, a synthetic source woken by a
//! timer). The long-run rate is still bounded by the target, because the
//! deadline advances by a full interval per admitted frame.

use crate::limits::{MAX_FPS, MIN_FPS};

/// The interval of `fps` frames per second, in microseconds. The rate is
/// clamped to [`MIN_FPS`]..=[`MAX_FPS`].
#[must_use]
pub const fn frame_interval_us(fps: u32) -> i64 {
    let fps = if fps < MIN_FPS {
        MIN_FPS
    } else if fps > MAX_FPS {
        MAX_FPS
    } else {
        fps
    };
    1_000_000 / fps as i64
}

/// The pacing of one share. Pure: time is an argument.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FramePacer {
    interval_us: i64,
    /// The deadline of the next frame. `None`: the next frame is admitted.
    next_us: Option<i64>,
}

impl FramePacer {
    /// A pacer for `fps` frames per second (clamped to
    /// [`MIN_FPS`]..=[`MAX_FPS`]) that admits the first frame.
    #[must_use]
    pub const fn new(fps: u32) -> Self {
        Self {
            interval_us: frame_interval_us(fps),
            next_us: None,
        }
    }

    /// Changes the frame rate. The deadline already set stays; the next
    /// admitted frame sets the following one at the new interval.
    pub const fn set_fps(&mut self, fps: u32) {
        self.interval_us = frame_interval_us(fps);
    }

    /// The interval between two admitted frames, in microseconds.
    #[must_use]
    pub const fn interval_us(&self) -> i64 {
        self.interval_us
    }

    /// How early a frame may arrive and still be admitted, in microseconds:
    /// a quarter of the interval.
    #[must_use]
    pub const fn tolerance_us(&self) -> i64 {
        self.interval_us / 4
    }

    /// Whether the frame captured at `now_us` goes on. `false`: the frame
    /// is dropped and the deadline does not move.
    #[must_use = "a frame the pacer refuses must be dropped"]
    pub fn admit(&mut self, now_us: i64) -> bool {
        let Some(next_us) = self.next_us else {
            self.next_us = Some(now_us.saturating_add(self.interval_us));
            return true;
        };
        if now_us.saturating_add(self.tolerance_us()) < next_us {
            return false;
        }
        let mut next = next_us.saturating_add(self.interval_us);
        // A stall left the deadline more than one interval in the past:
        // re-anchor instead of admitting a burst.
        if next < now_us.saturating_sub(self.interval_us) {
            next = now_us.saturating_add(self.interval_us);
        }
        self.next_us = Some(next);
        true
    }

    /// Forgets the deadline: the next frame is admitted.
    pub const fn reset(&mut self) {
        self.next_us = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Admitted frames of a source delivering every `period_us` with a
    /// jitter pattern, over `duration_us`.
    fn run(fps: u32, period_us: i64, jitter: &[i64], duration_us: i64) -> u32 {
        let mut pacer = FramePacer::new(fps);
        let mut admitted = 0;
        let mut k = 0_usize;
        loop {
            let t = k as i64 * period_us + jitter[k % jitter.len()];
            if t >= duration_us {
                return admitted;
            }
            if pacer.admit(t) {
                admitted += 1;
            }
            k += 1;
        }
    }

    #[test]
    fn interval_is_clamped() {
        assert_eq!(frame_interval_us(0), 1_000_000);
        assert_eq!(frame_interval_us(30), 33_333);
        assert_eq!(frame_interval_us(60), 16_666);
        assert_eq!(frame_interval_us(10_000), 1_000_000 / i64::from(MAX_FPS));
    }

    #[test]
    fn a_faster_source_is_thinned_to_the_target() {
        // 144 Hz shared at 30 fps for ten seconds.
        let admitted = run(30, 6_944, &[0], 10_000_000);
        assert!((299..=301).contains(&admitted), "{admitted}");
        // 60 Hz shared at 30 fps: every other frame.
        let admitted = run(30, 16_667, &[0], 10_000_000);
        assert!((299..=301).contains(&admitted), "{admitted}");
    }

    #[test]
    fn a_jittery_source_at_the_target_rate_keeps_its_rate() {
        // 60 Hz shared at 60 fps, deliveries early or late by up to 3 ms:
        // an exact comparison would drop about half of them.
        let admitted = run(60, 16_667, &[0, -3_000, 2_500, -1_000, 3_000], 10_000_000);
        assert!(admitted >= 595, "{admitted}");
        assert!(admitted <= 601, "{admitted}");
    }

    #[test]
    fn the_long_run_rate_never_exceeds_the_target() {
        for fps in [5, 15, 24, 30, 60, 120] {
            let admitted = run(fps, 1_000, &[0, 400, -300], 5_000_000);
            assert!(admitted <= fps * 5 + 1, "{fps}: {admitted}");
            assert!(admitted >= fps * 5 - 1, "{fps}: {admitted}");
        }
    }

    #[test]
    fn a_stall_re_anchors_instead_of_bursting() {
        let mut pacer = FramePacer::new(30);
        assert!(pacer.admit(0));
        assert!(pacer.admit(33_333));
        // A second without frames, then frames every millisecond.
        assert!(pacer.admit(1_100_000));
        let burst = (1..40)
            .filter(|ms| pacer.admit(1_100_000 + ms * 1_000))
            .count();
        assert_eq!(burst, 1, "one frame per interval after the stall");
    }

    #[test]
    fn set_fps_and_reset() {
        let mut pacer = FramePacer::new(30);
        assert!(pacer.admit(0));
        pacer.set_fps(10);
        assert_eq!(pacer.interval_us(), 100_000);
        assert_eq!(pacer.tolerance_us(), 25_000);
        assert!(pacer.admit(33_333), "the deadline already set stays");
        assert!(!pacer.admit(100_000));
        assert!(pacer.admit(133_333));
        pacer.reset();
        assert!(pacer.admit(133_334));
    }
}
