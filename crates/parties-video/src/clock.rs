//! The monotonic clock of the pipelines.
//!
//! Every capture timestamp, every argument the flow control of
//! `parties-media` takes (`now_us`) and every time in the statistics is a
//! reading of [`now_us`]: microseconds since the first reading in this
//! process. A source whose operating system stamps frames on another clock
//! converts once, at the source (see [`crate::source`]).
//!
//! The capture time on the wire (`capture_ts_ms` of the frame header) is
//! this reading in milliseconds, truncated to 32 bits: it wraps after 49
//! days, and every comparison of it is wrap-safe.

use std::sync::OnceLock;
use std::time::Instant;

static EPOCH: OnceLock<Instant> = OnceLock::new();

/// The reading of the pipelines' monotonic clock, in microseconds since the
/// first reading in this process.
#[must_use]
pub fn now_us() -> i64 {
    let epoch = *EPOCH.get_or_init(Instant::now);
    i64::try_from(epoch.elapsed().as_micros()).unwrap_or(i64::MAX)
}

/// The instant of a reading of [`now_us`], for a source whose platform
/// stamps frames with an [`Instant`]. Instants before the epoch read 0.
#[must_use]
pub fn instant_us(instant: Instant) -> i64 {
    let epoch = *EPOCH.get_or_init(Instant::now);
    instant.checked_duration_since(epoch).map_or(0, |since| {
        i64::try_from(since.as_micros()).unwrap_or(i64::MAX)
    })
}

/// The capture time of the frame header: a reading in milliseconds,
/// truncated to 32 bits.
#[must_use]
pub const fn wire_ms(us: i64) -> u32 {
    // Truncation is the wire format: the field wraps.
    (us.div_euclid(1000)) as u32
}

/// Sleeps until [`now_us`] reads `deadline_us`, on the operating system's
/// high-resolution timer. Returns at once when that time has passed.
pub fn sleep_until_us(deadline_us: i64) {
    let ahead = deadline_us.saturating_sub(now_us());
    if ahead > 0 {
        std::thread::sleep(core::time::Duration::from_micros(ahead.unsigned_abs()));
    }
}
