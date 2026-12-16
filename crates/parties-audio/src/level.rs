//! Levels: the root mean square of a block, the input meter of the
//! settings page, the level byte of the audio datagram, and the
//! "recently audible" indicator.
//!
//! The meter and the indicator are ports of
//! `common/include/parties/audio_common.h` and
//! `client/include/client/audio_activity.h`. The level byte is new in
//! protocol 2.0 (`docs/rust-rewrite/03-protocol-v2.md` section 6.1).

use parties_proto::media::datagram::LEVEL_SILENCE;

use crate::constants::{DB_FLOOR, SILENCE_RMS, rms_to_perceptual};

/// The root mean square of a block of samples, accumulated in single
/// precision like the C++ (`AudioEngine::process_capture`,
/// `VoiceMixer::mix_output`). An empty block is 0.
#[must_use]
pub fn rms(samples: &[f32]) -> f32 {
    if samples.is_empty() {
        return 0.0;
    }
    let mut sum = 0.0_f32;
    for &sample in samples {
        sum += sample * sample;
    }
    (sum / samples.len() as f32).sqrt()
}

/// The level byte of an audio datagram for a frame with this root mean
/// square: the level in -dBov, from 0 (a full-scale square wave) to 127
/// (silence), rounded to the nearest decibel. A full-scale sine is 3.
///
/// Silence, and a value that is not a number, is 127.
#[must_use]
pub fn level_dbov(rms: f32) -> u8 {
    if rms.is_nan() || rms <= 0.0 {
        return LEVEL_SILENCE;
    }
    let below_full_scale = -20.0 * rms.log10();
    if below_full_scale.is_nan() {
        return LEVEL_SILENCE;
    }
    // The cast saturates; the clamp keeps it within the byte's range.
    below_full_scale
        .round()
        .clamp(0.0, f32::from(LEVEL_SILENCE)) as u8
}

/// The level of the microphone after suppression, for the meter of the
/// settings page.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct InputLevel {
    /// The root mean square of the last 10 ms block, linear, 1.0 is full
    /// scale (`AudioEngine::voice_level`).
    pub rms: f32,
}

impl InputLevel {
    /// No signal.
    pub const SILENT: Self = Self { rms: 0.0 };

    /// The level in decibels relative to full scale, between -60 and 0:
    /// the scale of the meter.
    #[must_use]
    pub fn db(self) -> f32 {
        if self.rms.is_nan() || self.rms < SILENCE_RMS {
            return DB_FLOOR;
        }
        (20.0 * self.rms.log10()).clamp(DB_FLOOR, 0.0)
    }

    /// The position of the meter between 0 (-60 dB) and 1 (0 dB). The
    /// threshold of the gate is a position on the same scale.
    #[must_use]
    pub fn meter(self) -> f32 {
        rms_to_perceptual(self.rms)
    }
}

/// How long a source stays "recently audible" after its last audible block,
/// in microseconds (`AudioActivity::hold`, 500 ms).
pub const ACTIVITY_HOLD_US: i64 = 500_000;

/// "Recently audible": the indicator next to a member who is sending
/// sound. It follows the decoded signal before any receive volume, and it
/// expires by time, so a stalled device cannot leave it on
/// (`AudioActivity`).
///
/// Time is an argument: `now_us` is a reading of a monotonic clock in
/// microseconds, as in `parties-media`. Where the C++ kept "never" as a
/// deadline of 0, this keeps an `Option`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct AudioActivity {
    active_until_us: Option<i64>,
}

impl AudioActivity {
    /// A source that has not been heard.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            active_until_us: None,
        }
    }

    /// Takes the level of a block. A level above
    /// [`SILENCE_RMS`] keeps the source active for
    /// [`ACTIVITY_HOLD_US`] from `now_us`; silence renews nothing.
    pub fn observe_level(&mut self, rms: f32, now_us: i64) {
        if rms.is_finite() && rms > SILENCE_RMS {
            self.active_until_us = Some(now_us.saturating_add(ACTIVITY_HOLD_US));
        }
    }

    /// Takes a block of samples (`AudioActivity::observe_pcm`).
    #[cfg(test)]
    pub fn observe_pcm(&mut self, samples: &[f32], now_us: i64) {
        if !samples.is_empty() {
            self.observe_level(rms(samples), now_us);
        }
    }

    /// Whether the source was audible within the hold before `now_us`.
    #[must_use]
    pub fn active(&self, now_us: i64) -> bool {
        self.active_until_us.is_some_and(|until| now_us < until)
    }

    /// Forgets the source: it is inactive at once.
    pub fn reset(&mut self) {
        self.active_until_us = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rms_of_known_blocks() {
        assert_eq!(rms(&[]), 0.0);
        assert_eq!(rms(&[0.0; 16]), 0.0);
        assert!((rms(&[0.5, -0.5, 0.5, -0.5]) - 0.5).abs() < 1e-7);
    }

    #[test]
    fn the_level_byte_is_minus_dbov() {
        assert_eq!(level_dbov(0.0), 127);
        assert_eq!(level_dbov(-1.0), 127);
        assert_eq!(level_dbov(f32::NAN), 127);
        // A full-scale square wave is 0 dBov, a full-scale sine -3 dBov.
        assert_eq!(level_dbov(1.0), 0);
        assert_eq!(level_dbov(std::f32::consts::FRAC_1_SQRT_2), 3);
        // Louder than full scale cannot be said.
        assert_eq!(level_dbov(8.0), 0);
        assert_eq!(level_dbov(0.1), 20);
        assert_eq!(level_dbov(0.001), 60);
        // Quieter than -127 dBov is silence.
        assert_eq!(level_dbov(1e-9), 127);
        assert_eq!(level_dbov(f32::MIN_POSITIVE), 127);
        assert_eq!(level_dbov(f32::INFINITY), 0);
    }

    #[test]
    fn the_input_meter_is_bounded() {
        assert_eq!(InputLevel::SILENT.db(), -60.0);
        assert_eq!(InputLevel::SILENT.meter(), 0.0);
        let full = InputLevel { rms: 1.0 };
        assert_eq!(full.db(), 0.0);
        assert!((full.meter() - 1.0).abs() < 1e-6);
        let loud = InputLevel { rms: 3.0 };
        assert_eq!(loud.db(), 0.0);
        let half = InputLevel { rms: 0.031_622_78 };
        assert!((half.db() + 30.0).abs() < 1e-3);
        assert!((half.meter() - 0.5).abs() < 1e-4);
    }

    /// `aux_stream_test.cpp`, `main`, case 6: silence cannot renew
    /// activity, and the deadline needs no audio callback.
    #[test]
    fn main_case_6_activity_expires_by_time() {
        const MS: i64 = 1_000;
        let mut activity = AudioActivity::new();
        let start = 1_000 * MS;
        assert!(!activity.active(start), "a new source is inactive");
        activity.observe_level(0.1, start);
        activity.observe_level(0.0, start + 400 * MS);
        activity.observe_level(SILENCE_RMS, start + 450 * MS);
        assert!(
            activity.active(start + 499 * MS),
            "short pauses retain the music indicator"
        );
        assert!(
            !activity.active(start + 500 * MS),
            "stopped or silent sources expire after 500 ms"
        );
        activity.observe_level(0.1, start + 600 * MS);
        assert!(
            activity.active(start + 700 * MS),
            "music restarts the indicator"
        );
        activity.reset();
        assert!(
            !activity.active(start + 700 * MS),
            "reset immediately clears local activity"
        );
        let silence = [0.0_f32; 32];
        activity.observe_pcm(&silence, start + 700 * MS);
        assert!(
            !activity.active(start + 700 * MS),
            "silent local PCM does not indicate music"
        );
        let audible = [0.1_f32, -0.1];
        activity.observe_pcm(&audible, start + 700 * MS);
        assert!(
            activity.active(start + 700 * MS),
            "audible local PCM indicates music"
        );
    }

    #[test]
    fn activity_ignores_levels_that_are_not_numbers_and_survives_the_end_of_time() {
        let mut activity = AudioActivity::new();
        activity.observe_level(f32::NAN, 0);
        activity.observe_level(f32::INFINITY, 0);
        assert!(!activity.active(0));
        activity.observe_level(0.5, i64::MAX);
        assert!(activity.active(i64::MAX - 1));
    }
}
