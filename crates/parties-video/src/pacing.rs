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

/// How many frames per frame interval a source that can be told a
/// shortest time between two frames is asked to allow: four. See
/// [`source_min_interval_us`].
pub const SOURCE_FRAMES_PER_INTERVAL: i64 = 4;

/// The shortest time between two frames to ask a source for, for a share
/// of `fps` frames per second, in microseconds: a quarter of the frame
/// interval (Windows Graphics Capture's `MinUpdateInterval`).
///
/// It is **not** the frame interval, which is what the C++ asked for and
/// what cost the frames of the owner's report (46 to 48 frames per second
/// of a share set to 60). A screen is composed on the ticks of its display,
/// and the system delivers a frame at the first tick that is at least this
/// long after the frame before. Asked for 16.666 ms on a 144 Hz display
/// (a tick every 6.944 ms), two ticks are 13.9 ms, too early, so every
/// third tick delivers: 20.8 ms, 48 frames per second, whatever the share
/// asks for. On a 60 Hz display the request equals the tick, and whether a
/// tick is "at least" that long after the one before is decided by the
/// jitter of the composition: some pass, some wait for the next.
///
/// A quarter of the interval is shorter than a tick of every display up to
/// four times the share's rate, where every tick delivers; on a faster
/// display the source delivers at most four times the share's rate. Either
/// way the source delivers at least the share's rate from any display that
/// refreshes at least that fast, and the [`FramePacer`] thins it. What the
/// source delivers and what the pacer takes are both counted
/// ([`SendStats`](crate::SendStats)).
#[must_use]
pub const fn source_min_interval_us(fps: u32) -> i64 {
    frame_interval_us(fps) / SOURCE_FRAMES_PER_INTERVAL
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

    /// The times a display composing every `tick_us` delivers a changed
    /// picture at, to a source that asked for at least `min_interval_us`
    /// between two frames: the first tick that long after the frame
    /// before, where `changed(tick)` says whether the picture changed.
    fn deliveries(
        tick_us: i64,
        min_interval_us: i64,
        duration_us: i64,
        changed: impl Fn(i64) -> bool,
    ) -> Vec<i64> {
        let mut delivered: Vec<i64> = Vec::new();
        let mut pending = false;
        for tick in 0..duration_us / tick_us {
            pending |= changed(tick);
            let now = tick * tick_us;
            let due = delivered
                .last()
                .is_none_or(|last| now - last >= min_interval_us);
            if pending && due {
                delivered.push(now);
                pending = false;
            }
        }
        delivered
    }

    /// Frames per second the pacer of `fps` lets through of `delivered`.
    fn paced(fps: u32, delivered: &[i64], duration_us: i64) -> f64 {
        let mut pacer = FramePacer::new(fps);
        let admitted = delivered.iter().filter(|&&at| pacer.admit(at)).count();
        admitted as f64 * 1e6 / duration_us as f64
    }

    /// The tick of a display, in microseconds.
    const fn tick_us(hertz: i64) -> i64 {
        1_000_000 / hertz
    }

    const TEN_SECONDS: i64 = 10_000_000;

    #[test]
    fn a_minimum_interval_of_a_whole_frame_costs_a_fifth_of_the_frames() {
        // What the capture asked for before: the frame interval itself. On
        // a 144 Hz display every third tick delivers, 48 frames a second,
        // which is what the owner's share of 60 showed.
        let delivered = deliveries(tick_us(144), frame_interval_us(60), TEN_SECONDS, |_| true);
        let rate = delivered.len() as f64 / 10.0;
        assert!((47.5..=48.5).contains(&rate), "{rate}");
        let rate = paced(60, &delivered, TEN_SECONDS);
        assert!((47.5..=48.5).contains(&rate), "{rate}");
        // And on 165 Hz, 55.
        let delivered = deliveries(tick_us(165), frame_interval_us(60), TEN_SECONDS, |_| true);
        let rate = delivered.len() as f64 / 10.0;
        assert!((54.5..=55.5).contains(&rate), "{rate}");
    }

    #[test]
    fn a_share_reaches_its_rate_on_every_display_at_least_as_fast() {
        for fps in [30_u32, 60, 120] {
            for hertz in [60_i64, 75, 120, 144, 165, 240, 360] {
                if hertz < i64::from(fps) {
                    continue;
                }
                let delivered = deliveries(
                    tick_us(hertz),
                    source_min_interval_us(fps),
                    TEN_SECONDS,
                    |_| true,
                );
                // The source delivers at least the share's rate, and at
                // most four times it.
                let from_source = delivered.len() as f64 / 10.0;
                assert!(
                    from_source >= f64::from(fps) - 0.5
                        && from_source <= f64::from(fps) * SOURCE_FRAMES_PER_INTERVAL as f64 + 0.5,
                    "{fps} fps on {hertz} Hz: the source delivers {from_source}"
                );
                let rate = paced(fps, &delivered, TEN_SECONDS);
                // A display at the share's own rate is a hair slower than
                // the pacer's interval (integer microseconds).
                assert!(
                    rate >= f64::from(fps) * 0.99 && rate <= f64::from(fps) + 0.2,
                    "{fps} fps on {hertz} Hz: {rate} frames a second go on"
                );
            }
        }
    }

    #[test]
    fn a_video_of_60_frames_on_a_144_hz_display_keeps_its_frames() {
        // The window changes 60 times a second, on the ticks of a 144 Hz
        // display: two, two and three ticks apart (12 ticks for 5 frames).
        let changed = |tick: i64| matches!(tick % 12, 0 | 2 | 5 | 7 | 10);
        let delivered = deliveries(
            tick_us(144),
            source_min_interval_us(60),
            TEN_SECONDS,
            changed,
        );
        let from_source = delivered.len() as f64 / 10.0;
        assert!((59.5..=60.5).contains(&from_source), "{from_source}");
        let rate = paced(60, &delivered, TEN_SECONDS);
        assert!((59.0..=60.2).contains(&rate), "{rate}");
        // With the frame interval asked for, a change two ticks after a
        // delivery waited for the next tick, and the one after it was
        // merged into it.
        let delivered = deliveries(tick_us(144), frame_interval_us(60), TEN_SECONDS, changed);
        let before = delivered.len() as f64 / 10.0;
        assert!(before <= 48.5, "{before}");
    }

    #[test]
    fn the_minimum_interval_is_a_quarter_of_the_frame() {
        assert_eq!(source_min_interval_us(60), 4_166);
        assert_eq!(source_min_interval_us(30), 8_333);
        assert_eq!(source_min_interval_us(120), 2_083);
        // Shorter than a tick of every display up to four times the rate.
        assert!(source_min_interval_us(60) < tick_us(144));
        assert!(source_min_interval_us(60) < tick_us(165));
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
