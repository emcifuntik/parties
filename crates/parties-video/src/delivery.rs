//! The rhythm of a source: how the frames it delivers are spread in time.
//!
//! A count of frames per second does not say why a share of 60 sends 43.
//! A window that moves at 138 pictures a second for seven tenths of every
//! second and a window whose pictures come in pairs with a hole behind
//! each both "deliver 96", and only the first is as fast as it can be.
//! [`DeliveryMeter`] keeps what tells them apart, and the statistics of a
//! share carry it ([`DeliveryStats`]):
//!
//! | Reading | What it answers |
//! |---|---|
//! | The median and the 95th percentile of the time between two deliveries | Whether the source is regular: both near one tick of the display, or a long tail |
//! | Deliveries within [`CLOSE_DELIVERY_US`] of the one before | Whether pictures come in clusters |
//! | The time in gaps longer than [`STILL_GAP_US`] | How long the source stood still: a share cannot send what does not change |
//! | The time from the system's composition of a picture to its pick-up, and deliveries replaced before they were picked up | Whether the capture thread comes late |
//! | Deliveries of which less than [`SMALL_CHANGE`] of the picture changed, or nothing | Whether the system delivers for a pointer or a caret |
//!
//! The last two rows need a source that tells ([`FrameDetail`]): Windows
//! Graphics Capture does. Pure: time is an argument, nothing allocates
//! after the meter is made.

use crate::source::FrameDetail;

/// How many of the last deliveries the percentiles are taken over: about
/// seven seconds of a 144 Hz display.
pub const DELIVERY_WINDOW: usize = 1024;

/// Two deliveries this close, in microseconds, are a cluster: closer than
/// a tick of a 240 Hz display.
pub const CLOSE_DELIVERY_US: i64 = 4_000;

/// A source that gave nothing for longer than this, in microseconds,
/// stood still: fewer than ten pictures a second
/// ([`MAX_SOURCE_WAIT`](crate::limits::MAX_SOURCE_WAIT)).
pub const STILL_GAP_US: i64 = 100_000;

/// A delivery of which less than this share of the picture changed is a
/// small change: a pointer, a caret, a clock.
pub const SMALL_CHANGE: f32 = 0.01;

/// A rate over the time a source moved is counted when it moved for at
/// least this part of the window: a shorter time holds too few frames for
/// a rate.
pub const MIN_MOVING_SHARE: f64 = 0.1;

/// The part of a window of `window_us` in which a source moved, from 0 to
/// 1, when it stood still for `still_us` of it, and the rate of `frames`
/// over that part alone, per second: what a share makes of its source
/// while the source gives pictures. The rate is 0 when the source moved
/// for less than [`MIN_MOVING_SHARE`] of the window.
#[must_use]
pub fn moving_rate(window_us: i64, still_us: i64, frames: u64) -> (f64, f64) {
    if window_us <= 0 {
        return (0.0, 0.0);
    }
    let moving_us = window_us.saturating_sub(still_us.clamp(0, window_us));
    let share = moving_us as f64 / window_us as f64;
    let rate = if share >= MIN_MOVING_SHARE {
        frames as f64 * 1e6 / moving_us as f64
    } else {
        0.0
    };
    (share, rate)
}

/// The rhythm of a source, as plain data. Times are in microseconds.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct DeliveryStats {
    /// The median time between two deliveries, over the last
    /// [`DELIVERY_WINDOW`] of them, the gaps in which the source stood
    /// still left out. 0 before the second delivery.
    pub interval_p50_us: i64,
    /// The 95th percentile of the same.
    pub interval_p95_us: i64,
    /// The longest of the same.
    pub interval_max_us: i64,
    /// Whether those times are of the system's clock (when it composed
    /// the pictures) and not of the pick-up by the capture thread.
    pub composed_clock: bool,
    /// Deliveries within [`CLOSE_DELIVERY_US`] of the one before, since
    /// the start.
    pub close: u64,
    /// Gaps longer than [`STILL_GAP_US`] that ended, since the start.
    pub stills: u64,
    /// The time in such gaps since the start, the one that runs included.
    pub still_us: i64,
    /// The median time from the composition of a picture to its pick-up
    /// by the capture thread, over the same window. `None`: the source
    /// does not tell when its pictures were composed.
    pub lag_p50_us: Option<i64>,
    /// The 95th percentile of the same.
    pub lag_p95_us: Option<i64>,
    /// Deliveries the source replaced by a newer one before the capture
    /// thread took them, since the start.
    pub merged: u64,
    /// Deliveries of which less than [`SMALL_CHANGE`] of the picture
    /// changed, since the start. `None`: the source does not tell what
    /// changed.
    pub small: Option<u64>,
    /// Of those, deliveries of which nothing changed.
    pub unchanged: Option<u64>,
}

/// A ring of the last [`DELIVERY_WINDOW`] values.
#[derive(Clone, Debug)]
struct Ring {
    values: Box<[i32]>,
    len: usize,
    next: usize,
}

impl Ring {
    fn new() -> Self {
        Self {
            values: vec![0; DELIVERY_WINDOW].into_boxed_slice(),
            len: 0,
            next: 0,
        }
    }

    fn push(&mut self, value_us: i64) {
        // A time that does not fit is as long as one can be.
        self.values[self.next] = i32::try_from(value_us.max(0)).unwrap_or(i32::MAX);
        self.next = (self.next + 1) % self.values.len();
        self.len = (self.len + 1).min(self.values.len());
    }

    /// The median, the 95th percentile and the largest value.
    fn percentiles(&self, scratch: &mut [i32]) -> Option<(i64, i64, i64)> {
        if self.len == 0 {
            return None;
        }
        let sorted = &mut scratch[..self.len];
        sorted.copy_from_slice(&self.values[..self.len]);
        sorted.sort_unstable();
        let at = |per_cent: usize| i64::from(sorted[(self.len - 1) * per_cent / 100]);
        Some((at(50), at(95), at(100)))
    }
}

/// Measures the rhythm of one source. See the [module documentation](self).
#[derive(Clone, Debug)]
pub struct DeliveryMeter {
    intervals: Ring,
    lags: Ring,
    scratch: Box<[i32]>,
    /// When the system composed the delivery before, if it told.
    last_composed_us: Option<i64>,
    /// The pick-up of the delivery before.
    last_capture_us: Option<i64>,
    composed_clock: bool,
    close: u64,
    stills: u64,
    still_us: i64,
    merged: u64,
    small: Option<u64>,
    unchanged: Option<u64>,
}

impl Default for DeliveryMeter {
    fn default() -> Self {
        Self::new()
    }
}

impl DeliveryMeter {
    /// A meter that has seen nothing.
    #[must_use]
    pub fn new() -> Self {
        Self {
            intervals: Ring::new(),
            lags: Ring::new(),
            scratch: vec![0; DELIVERY_WINDOW].into_boxed_slice(),
            last_composed_us: None,
            last_capture_us: None,
            composed_clock: false,
            close: 0,
            stills: 0,
            still_us: 0,
            merged: 0,
            small: None,
            unchanged: None,
        }
    }

    /// One delivery, picked up at `capture_us`, with what its source
    /// knows of it.
    pub fn on_delivery(&mut self, capture_us: i64, detail: &FrameDetail) {
        self.merged = self.merged.saturating_add(u64::from(detail.merged));
        if let Some(changed) = detail.changed {
            let small = self.small.get_or_insert(0);
            let unchanged = self.unchanged.get_or_insert(0);
            if changed < SMALL_CHANGE {
                *small = small.saturating_add(1);
            }
            if changed <= 0.0 {
                *unchanged = unchanged.saturating_add(1);
            }
        }
        if let Some(composed_us) = detail.composed_us {
            self.lags.push(capture_us.saturating_sub(composed_us));
        }
        // The time between two deliveries is taken on one clock: the
        // system's when it stamped both, the pick-up otherwise.
        let interval = match (detail.composed_us, self.last_composed_us) {
            (Some(composed_us), Some(before)) => Some((composed_us.saturating_sub(before), true)),
            _ => self
                .last_capture_us
                .map(|before| (capture_us.saturating_sub(before), false)),
        };
        if let Some((interval, composed)) = interval {
            let interval = interval.max(0);
            if interval > STILL_GAP_US {
                self.stills = self.stills.saturating_add(1);
                self.still_us = self.still_us.saturating_add(interval);
            } else {
                self.intervals.push(interval);
                self.composed_clock = composed;
                if interval <= CLOSE_DELIVERY_US {
                    self.close = self.close.saturating_add(1);
                }
            }
        }
        self.last_composed_us = detail.composed_us;
        self.last_capture_us = Some(capture_us);
    }

    /// The time the source stood still since the start, at `now_us`: the
    /// gaps that ended, and the one that runs when it is longer than
    /// [`STILL_GAP_US`] already.
    #[must_use]
    pub fn still_us(&self, now_us: i64) -> i64 {
        let open = self
            .last_capture_us
            .map_or(0, |last| now_us.saturating_sub(last));
        if open > STILL_GAP_US {
            self.still_us.saturating_add(open)
        } else {
            self.still_us
        }
    }

    /// The readings at `now_us`.
    #[must_use]
    pub fn stats(&mut self, now_us: i64) -> DeliveryStats {
        let (interval_p50_us, interval_p95_us, interval_max_us) = self
            .intervals
            .percentiles(&mut self.scratch)
            .unwrap_or((0, 0, 0));
        let lags = self.lags.percentiles(&mut self.scratch);
        DeliveryStats {
            interval_p50_us,
            interval_p95_us,
            interval_max_us,
            composed_clock: self.composed_clock,
            close: self.close,
            stills: self.stills,
            still_us: self.still_us(now_us),
            lag_p50_us: lags.map(|(p50, _, _)| p50),
            lag_p95_us: lags.map(|(_, p95, _)| p95),
            merged: self.merged,
            small: self.small,
            unchanged: self.unchanged,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plain() -> FrameDetail {
        FrameDetail::default()
    }

    #[test]
    fn a_regular_source_has_one_interval() {
        let mut meter = DeliveryMeter::new();
        for tick in 0..500_i64 {
            meter.on_delivery(tick * 6_944, &plain());
        }
        let stats = meter.stats(500 * 6_944);
        assert_eq!(stats.interval_p50_us, 6_944);
        assert_eq!(stats.interval_p95_us, 6_944);
        assert_eq!(stats.interval_max_us, 6_944);
        assert_eq!((stats.close, stats.stills, stats.still_us), (0, 0, 0));
        assert!(!stats.composed_clock);
        assert_eq!((stats.lag_p50_us, stats.small), (None, None));
    }

    #[test]
    fn pairs_show_as_close_deliveries_and_a_long_tail() {
        // Two pictures 2 ms apart every 23 ms: 87 deliveries a second.
        let mut meter = DeliveryMeter::new();
        for pair in 0..200_i64 {
            meter.on_delivery(pair * 23_000, &plain());
            meter.on_delivery(pair * 23_000 + 2_000, &plain());
        }
        let stats = meter.stats(200 * 23_000);
        assert_eq!(stats.interval_p50_us, 2_000);
        assert_eq!(stats.interval_p95_us, 21_000);
        assert_eq!(stats.close, 200);
        assert_eq!(stats.stills, 0);
    }

    #[test]
    fn a_source_that_stands_still_part_of_the_time_says_for_how_long() {
        // 0.7 s of a 138 Hz picture, 0.3 s of nothing, ten times: 97
        // deliveries a second that are regular while they come.
        let mut meter = DeliveryMeter::new();
        let tick = 1_000_000 / 138;
        let mut deliveries = 0_u64;
        for second in 0..10_i64 {
            let mut at = second * 1_000_000;
            while at < second * 1_000_000 + 700_000 {
                meter.on_delivery(at, &plain());
                deliveries += 1;
                at += tick;
            }
        }
        let stats = meter.stats(10_000_000);
        assert!((960..=980).contains(&deliveries), "{deliveries}");
        assert_eq!(stats.interval_p50_us, tick);
        assert_eq!(stats.interval_p95_us, tick);
        // Nine gaps ended; the tenth runs and is counted in the time.
        assert_eq!(stats.stills, 9);
        assert!(
            (2_950_000..=3_100_000).contains(&stats.still_us),
            "{}",
            stats.still_us
        );
        // A gap that runs is not still before it is long enough.
        let mut meter = DeliveryMeter::new();
        meter.on_delivery(0, &plain());
        assert_eq!(meter.still_us(100_000), 0);
        assert_eq!(meter.still_us(250_000), 250_000);
    }

    #[test]
    fn the_systems_clock_is_used_when_the_source_tells_it() {
        // Composed every 7 ms; picked up 1 ms later, and every tenth one
        // 20 ms later (a capture thread that was held up).
        let mut meter = DeliveryMeter::new();
        for tick in 0..300_i64 {
            let composed = tick * 7_000;
            let lag = if tick % 10 == 9 { 20_000 } else { 1_000 };
            meter.on_delivery(
                composed + lag,
                &FrameDetail {
                    composed_us: Some(composed),
                    changed: Some(if tick % 3 == 0 { 0.5 } else { 0.001 }),
                    merged: u32::from(tick % 10 == 9),
                },
            );
        }
        let stats = meter.stats(300 * 7_000);
        assert!(stats.composed_clock);
        // The late pick-ups do not show in the intervals, only in the lag.
        assert_eq!(stats.interval_p50_us, 7_000);
        assert_eq!(stats.interval_p95_us, 7_000);
        assert_eq!(stats.lag_p50_us, Some(1_000));
        assert_eq!(stats.lag_p95_us, Some(20_000));
        assert_eq!(stats.merged, 30);
        assert_eq!(stats.small, Some(200));
        assert_eq!(stats.unchanged, Some(0));
    }

    #[test]
    fn the_rate_while_moving_leaves_the_still_time_out() {
        // 430 frames in ten seconds of which the source stood still for
        // three: 43 a second, and 61 while it moved.
        let (share, rate) = moving_rate(10_000_000, 3_000_000, 430);
        assert!((share - 0.7).abs() < 1e-9);
        assert!((rate - 61.43).abs() < 0.01, "{rate}");
        // A source that never stood still: the plain rate.
        assert_eq!(moving_rate(1_000_000, 0, 60), (1.0, 60.0));
        // Too little movement for a rate, and nonsense in.
        assert_eq!(moving_rate(1_000_000, 950_000, 3).1, 0.0);
        assert_eq!(moving_rate(1_000_000, 2_000_000, 3), (0.0, 0.0));
        assert_eq!(moving_rate(0, 0, 3), (0.0, 0.0));
        assert_eq!(moving_rate(1_000_000, -5, 60), (1.0, 60.0));
    }

    #[test]
    fn nothing_changed_is_counted_apart() {
        let mut meter = DeliveryMeter::new();
        for tick in 0..10_i64 {
            meter.on_delivery(
                tick * 7_000,
                &FrameDetail {
                    composed_us: None,
                    changed: Some(if tick < 4 { 0.0 } else { 1.0 }),
                    merged: 0,
                },
            );
        }
        let stats = meter.stats(70_000);
        assert_eq!(stats.small, Some(4));
        assert_eq!(stats.unchanged, Some(4));
    }

    #[test]
    fn the_window_forgets_the_oldest() {
        let mut meter = DeliveryMeter::new();
        let mut at = 0;
        for _ in 0..DELIVERY_WINDOW {
            at += 30_000;
            meter.on_delivery(at, &plain());
        }
        for _ in 0..=DELIVERY_WINDOW {
            at += 5_000;
            meter.on_delivery(at, &plain());
        }
        let stats = meter.stats(at);
        assert_eq!(stats.interval_p50_us, 5_000);
        assert_eq!(stats.interval_max_us, 5_000);
    }
}
