//! Small measuring state machines behind the statistics: rates over a
//! window, durations, freezes. Pure: time is an argument, nothing
//! allocates.

use crate::limits::{FREEZE_US, RATE_WINDOW_US};

/// Counts events and bytes and reports them per second over windows of
/// [`RATE_WINDOW_US`].
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct RateMeter {
    window_start_us: Option<i64>,
    events: u64,
    bytes: u64,
    /// The rates of the last complete window.
    events_per_s: f64,
    bits_per_s: f64,
}

impl RateMeter {
    /// A meter with no window open.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            window_start_us: None,
            events: 0,
            bytes: 0,
            events_per_s: 0.0,
            bits_per_s: 0.0,
        }
    }

    /// One event of `bytes` bytes at `now_us`.
    pub fn add(&mut self, now_us: i64, bytes: usize) {
        self.roll(now_us);
        self.events = self.events.saturating_add(1);
        self.bytes = self
            .bytes
            .saturating_add(u64::try_from(bytes).unwrap_or(u64::MAX));
    }

    /// Closes the window when it is complete. Call it before reading.
    pub fn roll(&mut self, now_us: i64) {
        let start = *self.window_start_us.get_or_insert(now_us);
        let elapsed = now_us.saturating_sub(start);
        if elapsed >= RATE_WINDOW_US {
            // Exact up to 2^53 events and bytes.
            let seconds = elapsed as f64 / 1e6;
            self.events_per_s = self.events as f64 / seconds;
            self.bits_per_s = self.bytes as f64 * 8.0 / seconds;
            // A window with nothing in it that lasted several windows: the
            // stream was idle, and the next window starts now.
            self.window_start_us = Some(now_us);
            self.events = 0;
            self.bytes = 0;
        }
    }

    /// Events per second over the last complete window.
    #[must_use]
    pub const fn events_per_s(&self) -> f64 {
        self.events_per_s
    }

    /// Bits per second over the last complete window.
    #[must_use]
    pub const fn bits_per_s(&self) -> f64 {
        self.bits_per_s
    }
}

/// The mean and the maximum of durations over windows of
/// [`RATE_WINDOW_US`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DurationMeter {
    window_start_us: Option<i64>,
    count: u64,
    sum_us: i64,
    window_max_us: i64,
    /// The last complete window.
    mean_us: i64,
    max_us: i64,
}

impl DurationMeter {
    /// A meter with no window open.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            window_start_us: None,
            count: 0,
            sum_us: 0,
            window_max_us: 0,
            mean_us: 0,
            max_us: 0,
        }
    }

    /// One duration, measured at `now_us`.
    pub fn add(&mut self, now_us: i64, duration_us: i64) {
        self.roll(now_us);
        self.count = self.count.saturating_add(1);
        self.sum_us = self.sum_us.saturating_add(duration_us.max(0));
        self.window_max_us = self.window_max_us.max(duration_us);
    }

    /// Closes the window when it is complete.
    pub fn roll(&mut self, now_us: i64) {
        let start = *self.window_start_us.get_or_insert(now_us);
        if now_us.saturating_sub(start) >= RATE_WINDOW_US {
            self.mean_us = if self.count == 0 {
                0
            } else {
                self.sum_us / i64::try_from(self.count).unwrap_or(i64::MAX)
            };
            self.max_us = self.window_max_us;
            self.window_start_us = Some(now_us);
            self.count = 0;
            self.sum_us = 0;
            self.window_max_us = 0;
        }
    }

    /// The mean of the last complete window, in microseconds.
    #[must_use]
    pub const fn mean_us(&self) -> i64 {
        self.mean_us
    }

    /// The maximum of the last complete window, in microseconds.
    #[must_use]
    pub const fn max_us(&self) -> i64 {
        self.max_us
    }
}

/// Freezes of a stream: gaps of at least [`FREEZE_US`] between two
/// pictures handed to the display.
///
/// The cause of a freeze (the sender, the network, lost frames, the
/// decoder, the renderer) is classified by the diagnostics of the engine,
/// which sees all of them (`client/src/diagnostics.cpp`); the pipeline
/// reports the gaps it can see itself.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FreezeDetector {
    last_picture_us: Option<i64>,
    freezes: u64,
    longest_us: i64,
}

impl FreezeDetector {
    /// A detector that has seen no picture.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            last_picture_us: None,
            freezes: 0,
            longest_us: 0,
        }
    }

    /// A picture was handed to the display at `now_us`. Returns the length
    /// of the freeze it ends, if it ends one.
    pub fn on_picture(&mut self, now_us: i64) -> Option<i64> {
        let ended = self.last_picture_us.and_then(|last| {
            let gap = now_us.saturating_sub(last);
            (gap >= FREEZE_US).then_some(gap)
        });
        if let Some(gap) = ended {
            self.freezes = self.freezes.saturating_add(1);
            self.longest_us = self.longest_us.max(gap);
        }
        self.last_picture_us = Some(now_us);
        ended
    }

    /// Whether the stream is frozen now: a picture was shown and none for
    /// [`FREEZE_US`].
    #[must_use]
    pub fn frozen(&self, now_us: i64) -> bool {
        self.last_picture_us
            .is_some_and(|last| now_us.saturating_sub(last) >= FREEZE_US)
    }

    /// Freezes that ended.
    #[must_use]
    pub const fn freezes(&self) -> u64 {
        self.freezes
    }

    /// The longest freeze that ended, in microseconds.
    #[must_use]
    pub const fn longest_us(&self) -> i64 {
        self.longest_us
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rates_over_a_window() {
        let mut meter = RateMeter::new();
        for k in 0..=30_i64 {
            meter.add(k * 33_333, 1_000);
        }
        meter.roll(1_000_000);
        assert!(
            (meter.events_per_s() - 31.0).abs() < 0.1,
            "{}",
            meter.events_per_s()
        );
        assert!((meter.bits_per_s() - 248_000.0).abs() < 1_000.0);
        // An idle window reads zero.
        meter.roll(2_000_000);
        assert!(meter.events_per_s().abs() < f64::EPSILON);
    }

    #[test]
    fn durations_over_a_window() {
        let mut meter = DurationMeter::new();
        meter.add(0, 10);
        meter.add(10, 30);
        meter.add(20, 20);
        assert_eq!(
            (meter.mean_us(), meter.max_us()),
            (0, 0),
            "no window closed yet"
        );
        meter.roll(RATE_WINDOW_US);
        assert_eq!((meter.mean_us(), meter.max_us()), (20, 30));
        meter.roll(2 * RATE_WINDOW_US);
        assert_eq!((meter.mean_us(), meter.max_us()), (0, 0));
    }

    #[test]
    fn freezes_are_gaps_of_the_threshold() {
        let mut freezes = FreezeDetector::new();
        assert!(!freezes.frozen(1_000_000), "nothing shown yet");
        assert_eq!(freezes.on_picture(0), None);
        assert_eq!(freezes.on_picture(FREEZE_US - 1), None);
        assert!(!freezes.frozen(2 * FREEZE_US - 2));
        assert!(freezes.frozen(2 * FREEZE_US));
        assert_eq!(freezes.on_picture(FREEZE_US + 300_000), Some(300_001));
        assert_eq!(freezes.on_picture(FREEZE_US + 450_000), Some(150_000));
        assert_eq!(freezes.freezes(), 2);
        assert_eq!(freezes.longest_us(), 300_001);
    }
}
