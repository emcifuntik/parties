//! Windowed minimum and maximum of a stream of samples, in constant space.
//!
//! This is Kathleen Nichols' algorithm as BBR uses it (Linux
//! `lib/win_minmax.c`, also MsQuic's `QuicSlidingWindowExtremum` and quinn's
//! `MinMax`): the best, second best and third best sample of the window are
//! kept, each newer than the one before, so that the best sample of the last
//! `window` time units is known without keeping every sample. Three entries
//! are the whole state: the bound is the algorithm's.

/// One kept sample: when it was taken and its value.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Entry {
    time: u64,
    value: u64,
}

/// Whether the filter keeps the largest or the smallest sample.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Extremum {
    /// The largest sample of the window: the bottleneck bandwidth.
    Max,
    /// The smallest sample of the window: the round-trip time of the path.
    Min,
}

/// The best sample of the last `window` time units. Time is whatever the
/// caller counts in (round trips, microseconds), and must not go back.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct WindowedFilter {
    kind: Extremum,
    window: u64,
    /// `None` until the first sample.
    entries: Option<[Entry; 3]>,
}

impl WindowedFilter {
    /// An empty filter over `window` time units.
    pub(crate) const fn new(kind: Extremum, window: u64) -> Self {
        Self {
            kind,
            window,
            entries: None,
        }
    }

    /// The best sample of the window, or `None` before the first.
    pub(crate) fn get(&self) -> Option<u64> {
        self.entries.map(|entries| entries[0].value)
    }

    /// Forgets everything and starts over from one sample.
    pub(crate) fn reset(&mut self, time: u64, value: u64) {
        let entry = Entry { time, value };
        self.entries = Some([entry; 3]);
    }

    /// Whether `a` is at least as good as `b`.
    fn at_least_as_good(&self, a: u64, b: u64) -> bool {
        match self.kind {
            Extremum::Max => a >= b,
            Extremum::Min => a <= b,
        }
    }

    /// Takes a sample and returns the best of the window.
    pub(crate) fn update(&mut self, time: u64, value: u64) -> u64 {
        let sample = Entry { time, value };
        let Some(mut s) = self.entries else {
            self.reset(time, value);
            return value;
        };
        // A new best, or nothing of the window is left: start over.
        if self.at_least_as_good(value, s[0].value) || time.saturating_sub(s[2].time) > self.window
        {
            self.reset(time, value);
            return value;
        }
        if self.at_least_as_good(value, s[1].value) {
            s[1] = sample;
            s[2] = sample;
        } else if self.at_least_as_good(value, s[2].value) {
            s[2] = sample;
        }
        // Age the kept samples: the best moves out of the window, or the
        // second and third best are refreshed a quarter and a half of the
        // window in, so that they stay spread over it.
        let age = time.saturating_sub(s[0].time);
        if age > self.window {
            s = [s[1], s[2], sample];
            if time.saturating_sub(s[0].time) > self.window {
                s = [s[1], s[2], sample];
            }
        } else if s[1].time == s[0].time && age > self.window / 4 {
            s[1] = sample;
            s[2] = sample;
        } else if s[2].time == s[1].time && age > self.window / 2 {
            s[2] = sample;
        }
        self.entries = Some(s);
        s[0].value
    }
}

#[cfg(test)]
mod tests {
    use super::{Extremum, WindowedFilter};

    #[test]
    fn a_maximum_holds_for_its_window_and_then_gives_way() {
        let mut filter = WindowedFilter::new(Extremum::Max, 10);
        assert_eq!(filter.get(), None);
        assert_eq!(filter.update(0, 100), 100);
        for time in 1..=10 {
            assert_eq!(filter.update(time, 50), 100, "round {time}");
        }
        // Eleven rounds after the maximum, the best of the window is a
        // later sample.
        assert_eq!(filter.update(11, 50), 50);
    }

    #[test]
    fn a_minimum_holds_for_its_window_and_then_gives_way() {
        let mut filter = WindowedFilter::new(Extremum::Min, 10_000);
        filter.update(0, 20);
        for time in (1_000..=10_000).step_by(1_000) {
            assert_eq!(filter.update(time, 40), 20);
        }
        assert_eq!(filter.update(10_001, 40), 40);
    }

    #[test]
    fn a_second_best_takes_over_when_the_best_expires() {
        let mut filter = WindowedFilter::new(Extremum::Max, 10);
        filter.update(0, 100);
        filter.update(4, 80);
        filter.update(8, 60);
        // The 100 of round 0 leaves the window; the 80 of round 4 is the
        // best of what is left.
        assert_eq!(filter.update(11, 10), 80);
    }

    #[test]
    fn a_sample_after_a_long_silence_starts_over() {
        let mut filter = WindowedFilter::new(Extremum::Max, 10);
        filter.update(0, 100);
        assert_eq!(filter.update(1_000, 5), 5);
    }
}
