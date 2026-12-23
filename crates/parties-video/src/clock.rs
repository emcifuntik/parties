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
//! days, and every comparison of it is wrap-safe. The sound of a share is
//! stamped on the same clock, in samples at 48 kHz ([`wire_samples`]), so
//! that a viewer can tell which picture was captured with which sound
//! ([`picture_after_sound_us`]).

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

/// The capture time of an audio datagram whose sender stamps it on this
/// clock (the sound of a share: `AudioFlags::CAPTURE_CLOCK`): a reading in
/// samples at 48 kHz, which is milliseconds times 48, truncated to 32
/// bits. It wraps after a day, and every comparison of it is wrap-safe.
#[must_use]
pub const fn wire_samples(us: i64) -> u32 {
    // Truncation is the wire format: the field wraps.
    (us.saturating_mul(48).div_euclid(1000)) as u32
}

/// How far the capture time `capture_ts_ms` of a picture lies after the
/// capture time `samples` of a sound, both as the wire carries them, in
/// microseconds; negative when the picture was captured first. Right
/// while the two are less than twelve hours apart.
#[must_use]
pub const fn picture_after_sound_us(capture_ts_ms: u32, samples: u32) -> i64 {
    // The millisecond clock times 48 wraps where the sample clock does.
    let ahead = capture_ts_ms
        .wrapping_mul(48)
        .wrapping_sub(samples)
        .cast_signed();
    ahead as i64 * 1000 / 48
}

/// Sleeps until [`now_us`] reads `deadline_us`, on the operating system's
/// high-resolution timer. Returns at once when that time has passed.
pub fn sleep_until_us(deadline_us: i64) {
    let ahead = deadline_us.saturating_sub(now_us());
    if ahead > 0 {
        std::thread::sleep(core::time::Duration::from_micros(ahead.unsigned_abs()));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_sample_clock_is_the_millisecond_clock_times_48() {
        assert_eq!(wire_samples(0), 0);
        assert_eq!(wire_samples(1_000), 48);
        assert_eq!(wire_samples(20_000), 960);
        // A reading between two milliseconds lies between their samples.
        assert_eq!(wire_samples(1_500), 72);
        // Both wrap, and where the sample clock wraps the millisecond
        // clock times 48 does too.
        let late = 100 * 3_600 * 1_000_000_i64;
        assert_eq!(wire_samples(late), wire_ms(late).wrapping_mul(48));
    }

    #[test]
    fn a_picture_and_a_sound_are_compared_across_the_wraps() {
        // The same moment.
        assert_eq!(picture_after_sound_us(1_000, 48_000), 0);
        // The picture 20 ms after the sound, and 20 ms before it.
        assert_eq!(picture_after_sound_us(1_020, 48_000), 20_000);
        assert_eq!(picture_after_sound_us(980, 48_000), -20_000);
        // Across the wrap of the sample clock (every 2^32 / 48 ms).
        let wrap_ms = (u64::from(u32::MAX) + 1).div_ceil(48).cast_signed();
        let before = (wrap_ms - 10) * 1_000;
        let after = (wrap_ms + 10) * 1_000;
        assert_eq!(
            picture_after_sound_us(wire_ms(after), wire_samples(before)),
            20_000
        );
        assert_eq!(
            picture_after_sound_us(wire_ms(before), wire_samples(after)),
            -20_000
        );
    }
}
