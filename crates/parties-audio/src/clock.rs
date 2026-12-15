//! The monotonic clock of the audio worker on its thread.
//!
//! [`WorkerCore::step`](crate::worker::WorkerCore::step) takes the time as
//! an argument; [`AudioWorker`](crate::worker::AudioWorker) gives it a
//! reading of [`now_us`]: microseconds since the first reading in this
//! process. The clock is the same for every worker a process starts, one
//! after the other, so that a time the worker publishes
//! ([`crate::stream_clock`]) can be compared with the clock of whoever
//! reads it: [`instant_us`] says what any [`Instant`] reads here.

use std::sync::OnceLock;
use std::time::Instant;

static EPOCH: OnceLock<Instant> = OnceLock::new();

/// The reading of the clock, in microseconds since the first reading in
/// this process.
#[must_use]
pub fn now_us() -> i64 {
    instant_us(Instant::now())
}

/// What the clock reads, or read, at `instant`; negative for an instant
/// before the first reading.
#[must_use]
pub fn instant_us(instant: Instant) -> i64 {
    let epoch = *EPOCH.get_or_init(Instant::now);
    match instant.checked_duration_since(epoch) {
        Some(since) => i64::try_from(since.as_micros()).unwrap_or(i64::MAX),
        None => i64::try_from(epoch.duration_since(instant).as_micros())
            .map_or(i64::MIN, |before| -before),
    }
}

#[cfg(test)]
mod tests {
    use core::time::Duration;

    use super::*;

    #[test]
    fn the_clock_runs_forward_and_reads_any_instant() {
        let first = now_us();
        let instant = Instant::now();
        let at = instant_us(instant);
        assert!(at >= first);
        assert!(now_us() >= at);
        // A later instant reads later by what lies between, to the
        // microsecond a reading is cut to.
        let later = instant + Duration::from_millis(5);
        assert!((instant_us(later) - at - 5_000).abs() <= 1);
        // An instant before the first reading reads below zero.
        if let Some(earlier) = instant.checked_sub(Duration::from_secs(3_600)) {
            assert!(instant_us(earlier) < 0);
            assert!((at - instant_us(earlier) - 3_600_000_000).abs() <= 1);
        }
    }
}
