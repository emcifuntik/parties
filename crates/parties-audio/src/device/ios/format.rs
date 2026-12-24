//! The formats of the unit: what is asked for, and what is made of the
//! answer.
//!
//! The rate is the one the unit has on the side of the hardware. It is asked
//! for on the side of the client too, so that nothing is converted twice, and
//! read back: whatever the unit answers is what the streams say.

use crate::device::DeviceError;
use crate::resample::RATE_RANGE;

/// How many bytes a sample has.
pub(super) const SAMPLE_BYTES: u32 = 4;

/// How many channels playback asks for, the best first.
const PLAYBACK_CHANNELS: [u32; 2] = [2, 1];

/// The format of one direction as the unit describes it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Described {
    /// Frames in a second.
    pub(super) rate: f64,
    /// Samples in a frame.
    pub(super) channels: u32,
    /// Whether the samples are 32-bit floats of this machine, without gaps.
    pub(super) floats: bool,
    /// Whether the samples of a frame follow each other in one buffer.
    pub(super) interleaved: bool,
}

/// The format of a stream.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct StreamFormat {
    pub(super) rate: u32,
    pub(super) channels: u32,
}

/// The unit as it is set up.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct UnitFormat {
    /// The rate of the hardware when it was set up.
    pub(super) hardware_rate: u32,
    /// The microphone, when the unit has its input on.
    pub(super) capture: Option<StreamFormat>,
    /// The speakers.
    pub(super) playback: StreamFormat,
    /// How many frames the system takes at a time, when it says so.
    pub(super) period_frames: Option<u32>,
}

/// A rate the client can work with, in whole hertz.
pub(super) fn whole_rate(rate: f64) -> Option<u32> {
    // Out of range, and a rate that is no number, becomes one that is none
    // of `RATE_RANGE`.
    let whole = rate.round() as u32;
    RATE_RANGE.contains(&whole).then_some(whole)
}

/// The frames of a period of `seconds`.
pub(super) fn period_frames(seconds: f64, rate: u32) -> Option<u32> {
    let frames = (seconds * f64::from(rate)).round() as u32;
    // Longer than a second is no period.
    (1..=rate).contains(&frames).then_some(frames)
}

impl Described {
    /// The format, when the callbacks can read it: they take the samples for
    /// interleaved 32-bit floats.
    pub(super) fn read(self) -> Result<StreamFormat, DeviceError> {
        let unusable = || DeviceError::UnsupportedFormat(format!("{self:?}"));
        if !self.floats || self.channels == 0 || (self.channels > 1 && !self.interleaved) {
            return Err(unusable());
        }
        Ok(StreamFormat {
            rate: whole_rate(self.rate).ok_or_else(unusable)?,
            channels: self.channels,
        })
    }
}

/// The rate of the hardware, when a unit is to be set up for it. There is
/// none for a moment while the route changes, or while something else has the
/// sound, so it is worth another try.
pub(super) fn needed(hardware_rate: Option<u32>) -> Result<u32, DeviceError> {
    hardware_rate.ok_or(DeviceError::Interrupted)
}

/// Sets the unit up with the channels of playback, and with fewer when it
/// refuses. A unit may take a format and find only as it is initialised that
/// it does not support it (`AudioUnitInitialize` in `AUComponent.h`), so both
/// belong to one try. The error is the one of the last.
pub(super) fn agree_on_channels(
    set: impl Fn(u32) -> Result<(), DeviceError>,
    initialize: impl Fn() -> Result<(), DeviceError>,
) -> Result<(), DeviceError> {
    let mut answer = Ok(());
    for channels in PLAYBACK_CHANNELS {
        answer = set(channels).and_then(|()| initialize());
        if answer.is_ok() {
            break;
        }
    }
    answer
}

/// How many samples of a buffer a callback may touch: those of `frames`
/// frames, or fewer when the buffer is shorter than that.
pub(super) fn samples_in(buffer_bytes: u32, frames: u32, channels: u32) -> usize {
    let there = buffer_bytes / SAMPLE_BYTES;
    there.min(frames.saturating_mul(channels)) as usize
}

/// The bytes of `frames` frames.
pub(super) fn bytes_of(frames: u32, channels: u32) -> u32 {
    frames.saturating_mul(channels).saturating_mul(SAMPLE_BYTES)
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    use super::*;

    const GOOD: Described = Described {
        rate: 48_000.0,
        channels: 2,
        floats: true,
        interleaved: true,
    };

    #[test]
    fn the_rate_is_the_one_the_unit_says() {
        // A headset over Bluetooth, the socket, the loudspeaker.
        for (said, rate) in [
            (16_000.0, 16_000),
            (24_000.0, 24_000),
            (44_099.999, 44_100),
            (48_000.0, 48_000),
        ] {
            let format = Described { rate: said, ..GOOD }.read().expect("usable");
            assert_eq!(format, StreamFormat { rate, channels: 2 });
        }
    }

    #[test]
    fn a_format_the_callbacks_cannot_read_is_none() {
        for odd in [
            Described {
                floats: false,
                ..GOOD
            },
            Described {
                interleaved: false,
                ..GOOD
            },
            Described {
                channels: 0,
                ..GOOD
            },
            Described { rate: 0.0, ..GOOD },
            Described {
                rate: f64::NAN,
                ..GOOD
            },
            Described {
                rate: 1.0e12,
                ..GOOD
            },
            Described {
                rate: -48_000.0,
                ..GOOD
            },
        ] {
            assert!(
                matches!(odd.read(), Err(DeviceError::UnsupportedFormat(_))),
                "{odd:?}"
            );
        }
        // One channel has nothing to interleave.
        let mono = Described {
            channels: 1,
            interleaved: false,
            ..GOOD
        };
        assert_eq!(mono.read().map(|format| format.channels), Ok(1));
    }

    /// What a unit was asked that takes a format of these channels, and can
    /// be initialised with those; and its answer.
    fn asked(takes: &[u32], supports: &[u32]) -> (Vec<u32>, Result<(), DeviceError>) {
        let tries = RefCell::new(Vec::new());
        let refuse_unless = |fine| {
            if fine {
                Ok(())
            } else {
                Err(DeviceError::Backend("no".to_owned()))
            }
        };
        let answer = agree_on_channels(
            |channels| {
                tries.borrow_mut().push(channels);
                refuse_unless(takes.contains(&channels))
            },
            || refuse_unless(tries.borrow().last().is_some_and(|c| supports.contains(c))),
        );
        (tries.into_inner(), answer)
    }

    #[test]
    fn stereo_is_asked_for_first_and_one_channel_is_taken() {
        assert_eq!(asked(&[1, 2], &[1, 2]), (vec![2], Ok(())));
        assert_eq!(asked(&[1], &[1]), (vec![2, 1], Ok(())));
        let (tries, answer) = asked(&[], &[]);
        assert_eq!(tries, [2, 1]);
        assert!(answer.is_err());
    }

    #[test]
    fn stereo_that_is_only_refused_when_the_unit_is_initialised_is_refused_too() {
        assert_eq!(asked(&[1, 2], &[1]), (vec![2, 1], Ok(())));
        assert!(asked(&[1, 2], &[]).1.is_err());
    }

    #[test]
    fn hardware_without_a_rate_is_worth_another_try() {
        assert_eq!(needed(Some(48_000)), Ok(48_000));
        assert!(needed(None).is_err_and(|error| error.may_pass()));
    }

    #[test]
    fn a_callback_never_leaves_its_buffer() {
        // As promised.
        assert_eq!(samples_in(bytes_of(512, 2), 512, 2), 1_024);
        // A buffer shorter than the frames that are named, and a longer one.
        assert_eq!(samples_in(100, 512, 2), 25);
        assert_eq!(samples_in(bytes_of(4_096, 1), 512, 1), 512);
        // Half a sample is none, and nothing overflows.
        assert_eq!(samples_in(7, 512, 1), 1);
        assert_eq!(samples_in(u32::MAX, u32::MAX, u32::MAX), 1_073_741_823);
        assert_eq!(samples_in(0, 512, 2), 0);
        assert_eq!(samples_in(4_096, 512, 0), 0);
    }

    #[test]
    fn a_period_that_is_none_is_not_told() {
        assert_eq!(period_frames(0.01, 48_000), Some(480));
        assert_eq!(period_frames(0.021_333, 48_000), Some(1_024));
        for odd in [0.0, -1.0, 2.0, f64::NAN, f64::INFINITY] {
            assert_eq!(period_frames(odd, 48_000), None, "{odd}");
        }
    }
}
