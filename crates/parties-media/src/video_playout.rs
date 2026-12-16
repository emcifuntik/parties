//! The playout (jitter) clock of one received video track.
//!
//! Port of `common/include/parties/video_playout.h` and
//! `common/src/video_playout.cpp`.
//!
//! Frames of a reliable per-frame stream arrive complete but unevenly: one
//! that lost a packet waits for its retransmission, and the frames behind
//! it pile up and arrive together. Handed to the decoder as they arrive, a
//! clump shows as a stall followed by a jump (the renderer can only show
//! the newest frame). Presented at their capture spacing instead, behind a
//! small delay that covers the jitter, motion stays smooth.
//!
//! The sender stamps every frame with its capture time in milliseconds (any
//! monotonic clock, wrapping). For each frame, transit = arrival - capture;
//! the sender's and the receiver's clocks differ by an unknown constant,
//! which cancels out. Over a sliding window:
//!
//! - `base` is the smallest transit: the fastest a frame made it;
//! - `jitter` is the given percentile of `transit - base`.
//!
//! The playout delay follows the jitter: up at once, down slowly, at most
//! `max_delay_ms`. A frame plays at `capture + base + delay`, or on arrival
//! if that moment has already passed.
//!
//! # Allocation
//!
//! The C++ builds a vector of the window's samples for every frame. This
//! port keeps the samples and a scratch buffer of the same length in the
//! clock; both grow to the largest number of frames that ever arrived
//! within `window_ms` and keep that capacity, so a steady stream does not
//! allocate.
//!
//! # Who calls what
//!
//! Not thread-safe, in C++ as here: one clock per track, fed in decode
//! order by whoever owns the track.

use std::collections::VecDeque;

/// The longest a frame is ever delayed, in milliseconds: 300
/// (`VideoPlayoutConfig::max_delay_ms`, `video_playout.h`).
pub const PLAYOUT_MAX_DELAY_MS: u32 = 300;

/// The length of the transit history, in milliseconds: 3000
/// (`VideoPlayoutConfig::window_ms`, `video_playout.h`).
pub const PLAYOUT_WINDOW_MS: u32 = 3000;

/// The percentile of `transit - base` the delay follows: 0.95
/// (`VideoPlayoutConfig::percentile`, `video_playout.h`).
pub const PLAYOUT_PERCENTILE: f64 = 0.95;

/// How fast the delay comes back down, in milliseconds per second: 100
/// (`VideoPlayoutConfig::decay_ms_per_s`, `video_playout.h`).
pub const PLAYOUT_DECAY_MS_PER_S: u32 = 100;

/// The settings of a [`VideoPlayoutClock`] (`VideoPlayoutConfig`,
/// `video_playout.h`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct VideoPlayoutConfig {
    /// Never delay a frame more than this, in milliseconds.
    pub max_delay_ms: u32,
    /// The length of the transit history, in milliseconds.
    pub window_ms: u32,
    /// The percentile of `transit - base` the delay follows, 0 to 1. A
    /// value outside that range picks the nearest sample of the window (in
    /// C++ it indexes outside the window).
    pub percentile: f64,
    /// How fast the delay comes back down, in milliseconds per second.
    pub decay_ms_per_s: u32,
}

impl Default for VideoPlayoutConfig {
    fn default() -> Self {
        Self {
            max_delay_ms: PLAYOUT_MAX_DELAY_MS,
            window_ms: PLAYOUT_WINDOW_MS,
            percentile: PLAYOUT_PERCENTILE,
            decay_ms_per_s: PLAYOUT_DECAY_MS_PER_S,
        }
    }
}

/// One frame's transit, remembered for the window.
#[derive(Clone, Copy, Debug)]
struct Sample {
    at_us: i64,
    transit_us: i64,
}

/// The sender's 32-bit millisecond clock, unwrapped.
#[derive(Clone, Copy, Debug)]
struct CaptureClock {
    /// The capture time of the last frame as it was sent.
    last_ts: u32,
    /// The same instant on a clock that does not wrap.
    last_ext_ms: i64,
}

/// The playout clock of one video track (`VideoPlayoutClock`,
/// `video_playout.h`). See the [module documentation](self).
#[derive(Clone, Debug)]
pub struct VideoPlayoutClock {
    cfg: VideoPlayoutConfig,
    /// `None` until the first frame with a capture time.
    capture: Option<CaptureClock>,
    delay_us: i64,
    /// The jitter of the window as of the last frame: the percentile of
    /// `transit - base` the delay follows.
    jitter_us: i64,
    /// The arrival of the last frame with a capture time. `None`: none yet.
    last_update_us: Option<i64>,
    samples: VecDeque<Sample>,
    /// `transit - base` of every sample, rebuilt for each frame. Kept here
    /// so that a frame does not allocate.
    excess: Vec<i64>,
}

impl Default for VideoPlayoutClock {
    /// A clock with the default settings.
    fn default() -> Self {
        Self::new(VideoPlayoutConfig::default())
    }
}

impl VideoPlayoutClock {
    /// A clock that has seen no frame.
    #[must_use]
    pub const fn new(cfg: VideoPlayoutConfig) -> Self {
        Self {
            cfg,
            capture: None,
            delay_us: 0,
            jitter_us: 0,
            last_update_us: None,
            samples: VecDeque::new(),
            excess: Vec::new(),
        }
    }

    /// The local time, on the clock of `arrival_us`, at which to present a
    /// frame that arrived at `arrival_us`.
    ///
    /// `capture_ts_ms` is the capture time from the frame header
    /// (`capture_ts_ms` in 2.0). `None` is a frame without one, which plays
    /// on arrival and leaves the clock alone: in 1.4 that is a frame
    /// without `VIDEO_FLAG_CAPTURE_TIME`, from an older sender. Every 2.0
    /// frame has a capture time.
    pub fn playout_time(&mut self, capture_ts_ms: Option<u32>, arrival_us: i64) -> i64 {
        let Some(capture_ts_ms) = capture_ts_ms else {
            return arrival_us;
        };

        // Unwrap the 32-bit millisecond capture clock.
        let ext_ms = match self.capture {
            None => i64::from(capture_ts_ms),
            Some(clock) => {
                let step = capture_ts_ms.wrapping_sub(clock.last_ts).cast_signed();
                clock.last_ext_ms.saturating_add(i64::from(step))
            }
        };
        self.capture = Some(CaptureClock {
            last_ts: capture_ts_ms,
            last_ext_ms: ext_ms,
        });
        let capture_us = ext_ms.saturating_mul(1000);
        let transit = arrival_us.saturating_sub(capture_us);

        let window_us = i64::from(self.cfg.window_ms) * 1000;
        self.samples.push_back(Sample {
            at_us: arrival_us,
            transit_us: transit,
        });
        while self
            .samples
            .front()
            .is_some_and(|oldest| arrival_us.saturating_sub(oldest.at_us) > window_us)
        {
            self.samples.pop_front();
        }

        let base = self
            .samples
            .iter()
            .fold(transit, |base, sample| base.min(sample.transit_us));
        self.excess.clear();
        self.excess.extend(
            self.samples
                .iter()
                .map(|sample| sample.transit_us.saturating_sub(base)),
        );
        let max_delay = i64::from(self.cfg.max_delay_ms) * 1000;
        self.jitter_us = self.percentile_of_excess();
        let target = self.jitter_us.min(max_delay);

        // Up at once (a late frame now would stall), down slowly (a quiet
        // spell must not take the cushion away right before the next
        // burst).
        if target >= self.delay_us {
            self.delay_us = target;
        } else if let Some(last_update_us) = self.last_update_us {
            let step = arrival_us
                .saturating_sub(last_update_us)
                .saturating_mul(i64::from(self.cfg.decay_ms_per_s))
                / 1000;
            self.delay_us = target.max(self.delay_us.saturating_sub(step));
        }
        self.last_update_us = Some(arrival_us);

        let at = capture_us
            .saturating_add(base)
            .saturating_add(self.delay_us);
        // `arrival + max_delay` is never below `arrival`.
        at.max(arrival_us).min(arrival_us.saturating_add(max_delay))
    }

    /// The current playout delay in microseconds: the jitter cushion.
    #[must_use]
    pub const fn delay_us(&self) -> i64 {
        self.delay_us
    }

    /// The jitter of the last [`window_ms`](VideoPlayoutConfig::window_ms)
    /// in microseconds, as of the last frame: the percentile of how much
    /// longer than the fastest one a frame took. The delay goes up to it at
    /// once and comes down to it slowly, and never exceeds
    /// [`max_delay_ms`](VideoPlayoutConfig::max_delay_ms); this does.
    #[must_use]
    pub const fn jitter_us(&self) -> i64 {
        self.jitter_us
    }

    /// Forgets every frame: the track restarted. The settings stay.
    pub fn reset(&mut self) {
        self.capture = None;
        self.delay_us = 0;
        self.jitter_us = 0;
        self.last_update_us = None;
        self.samples.clear();
        self.excess.clear();
    }

    /// The configured percentile of `self.excess`, which this reorders. 0
    /// for an empty window, which does not occur: the frame being placed is
    /// always in it.
    fn percentile_of_excess(&mut self) -> i64 {
        let Some(last) = self.excess.len().checked_sub(1) else {
            return 0;
        };
        // The C++ index: the percentile of the last index, truncated. The
        // conversion saturates, so a percentile that is negative or not a
        // number picks the smallest sample, and one above 1 the largest.
        let k = ((self.cfg.percentile * last as f64) as usize).min(last);
        let (_, kth, _) = self.excess.select_nth_unstable(k);
        *kth
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_jitter_is_what_the_delay_follows_and_is_not_capped() {
        let mut clock = VideoPlayoutClock::default();
        assert_eq!(clock.jitter_us(), 0);
        // Sixty frames a second that all take the same time: no jitter.
        let mut now = 0_i64;
        for frame in 0..120_u32 {
            clock.playout_time(Some(frame * 16), now);
            now += 16_000;
        }
        assert_eq!(clock.jitter_us(), 0);
        assert_eq!(clock.delay_us(), 0);
        // One frame in ten arrives 40 ms late: the percentile sees it, and
        // the delay goes up to it at once.
        for frame in 120..240_u32 {
            let late = if frame % 10 == 0 { 40_000 } else { 0 };
            clock.playout_time(Some(frame * 16), now + late);
            now += 16_000;
        }
        assert_eq!(clock.jitter_us(), 40_000);
        assert_eq!(clock.delay_us(), 40_000);
        // A frame that takes longer than the delay may be: the jitter says
        // how long, the delay stays at its bound.
        let max = i64::from(PLAYOUT_MAX_DELAY_MS) * 1000;
        for frame in 240..360_u32 {
            let late = if frame % 4 == 0 { 2 * max } else { 0 };
            clock.playout_time(Some(frame * 16), now + late);
            now += 16_000;
        }
        assert_eq!(clock.jitter_us(), 2 * max);
        assert_eq!(clock.delay_us(), max);
        clock.reset();
        assert_eq!(clock.jitter_us(), 0);
    }
}
