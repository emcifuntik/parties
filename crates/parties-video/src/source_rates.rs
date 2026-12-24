//! The rates of a share's source over the last window: what it delivered,
//! what the pacer let through, and for how much of the time it moved.
//! Pure: time and the counts are arguments.

use crate::delivery::moving_rate;
use crate::limits::RATE_WINDOW_US;

/// The capture thread's counts since the start of a share.
#[derive(Clone, Copy, Debug)]
pub(crate) struct SourceCounts {
    /// Frames the pacer let through.
    pub paced: u64,
    /// Frames the source delivered.
    pub delivered: u64,
    /// How long the source stood still, in microseconds.
    pub still_us: i64,
}

/// The rates, and the counts at the start of the window that runs.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct SourceRates {
    since: Option<(i64, SourceCounts)>,
    /// Frames per second the pacer let through.
    pub fps_captured: f64,
    /// Frames per second the source delivered.
    pub fps_delivered: f64,
    /// Frames per second the pacer let through while the source moved.
    pub fps_moving: f64,
    /// The part of the window in which the source moved, from 0 to 1.
    pub moving_share: f64,
}

impl SourceRates {
    /// Closes the window when it is complete. `counts` are those of
    /// `now_us`.
    pub(crate) fn roll(&mut self, now_us: i64, counts: SourceCounts) {
        let (start_us, start) = *self.since.get_or_insert((now_us, counts));
        let window = now_us.saturating_sub(start_us);
        if window < RATE_WINDOW_US {
            return;
        }
        let paced = counts.paced.saturating_sub(start.paced);
        let delivered = counts.delivered.saturating_sub(start.delivered);
        self.fps_captured = paced as f64 * 1e6 / window as f64;
        self.fps_delivered = delivered as f64 * 1e6 / window as f64;
        // The part of the window in which the source moved, and the rate
        // over that part alone.
        (self.moving_share, self.fps_moving) = moving_rate(
            window,
            counts.still_us.saturating_sub(start.still_us),
            paced,
        );
        self.since = Some((now_us, counts));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_rates_are_those_of_the_last_whole_window() {
        let mut rates = SourceRates::default();
        let counts = |paced, delivered, still_us| SourceCounts {
            paced,
            delivered,
            still_us,
        };
        rates.roll(5_000_000, counts(100, 200, 0));
        rates.roll(5_900_000, counts(154, 290, 0));
        assert_eq!(rates.fps_captured, 0.0, "the window is not whole");
        rates.roll(7_000_000, counts(160, 320, 1_000_000));
        assert_eq!((rates.fps_captured, rates.fps_delivered), (30.0, 60.0));
        assert_eq!((rates.moving_share, rates.fps_moving), (0.5, 60.0));
    }
}
