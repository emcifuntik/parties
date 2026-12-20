//! The numbers of the voice path and the volume curves, from
//! `common/include/parties/audio_common.h`.
//!
//! The constants keep their C++ names. The functions do the same
//! single-precision arithmetic as the C++ ones, so that a threshold or a
//! slider position means the same level in both clients.

use parties_proto::limits::AUDIO_CLOCK_RATE;

/// The sample rate of everything between the device edge and the codec:
/// 48 kHz (`SAMPLE_RATE`). It is the clock of the audio datagram too.
pub const SAMPLE_RATE: u32 = AUDIO_CLOCK_RATE;

/// One block of the capture chain: 10 ms at 48 kHz, the frame of the noise
/// suppressor (`FRAME_SIZE`).
pub const FRAME_SIZE: usize = 480;

/// One Opus frame: 20 ms at 48 kHz, two blocks (`OPUS_FRAME_SIZE`).
pub const OPUS_FRAME_SIZE: usize = 960;

/// The bitrate of the voice encoder in bits per second (`OPUS_BITRATE`):
/// 40 kbit/s, of which 8 pay for the in-band FEC copy.
pub const OPUS_BITRATE: i32 = 40_000;

/// The packet loss the voice encoder is told to expect, in percent
/// (`OPUS_EXPECTED_LOSS_PCT`). It sizes the in-band FEC.
pub const OPUS_EXPECTED_LOSS_PCT: i32 = 15;

/// The longest packet an encoder of this crate produces, in bytes
/// (`MAX_OPUS_PACKET`). A voice packet is about 100 bytes. The wire allows
/// more ([`parties_proto::limits::MAX_AUDIO_PAYLOAD_LEN`]), and the receive
/// path accepts that much.
pub const MAX_OPUS_PACKET: usize = 512;

/// The bitrate of the auxiliary (music) encoder in bits per second
/// (`SECONDARY_OPUS_BITRATE`).
pub const SECONDARY_OPUS_BITRATE: i32 = 64_000;

/// The bitrate of the encoder of a shared screen's sound in bits per
/// second: 96 kbit/s for two channels. The C++ sent it at 64 kbit/s
/// (`StreamAudioCapture::init`), which is where stereo music stops being
/// plainly coded; a film or a game is denser than a voice and nobody
/// talks over it, so it gets half as much again. A 20 ms packet is then
/// 240 bytes on average and stays under [`MAX_OPUS_PACKET`], and with
/// its header under the 1200 bytes a datagram may have.
pub const STREAM_OPUS_BITRATE: i32 = 96_000;

/// The level at which meters and the gate threshold bottom out, in dB
/// (`DB_FLOOR`).
pub const DB_FLOOR: f32 = -60.0;

/// The make-up gain of the voice mix in dB (`VOICE_OUTPUT_GAIN_DB`):
/// decoded voice sits well below full scale.
pub const VOICE_OUTPUT_GAIN_DB: f32 = 6.0;

/// What each halving of a volume slider below unity takes off, in dB
/// (`VOLUME_HALVING_DB`): 10 dB is what a listener hears as half as loud,
/// so half the slider is half the loudness. See
/// [`volume_position_to_gain`].
pub const VOLUME_HALVING_DB: f32 = -10.0;

/// The boost at the top of a volume slider in dB (`VOLUME_MAX_BOOST_DB`).
pub const VOLUME_MAX_BOOST_DB: f32 = 6.0;

/// The highest position of a volume slider; 1.0 is unity.
pub const VOLUME_MAX_POSITION: f32 = 2.0;

/// The root mean square below which a signal counts as silence for meters,
/// compression and activity (the literal `0.001f` of the C++: -60 dB).
pub const SILENCE_RMS: f32 = 0.001;

/// Maps a linear root mean square to a meter position between 0 and 1:
/// -60 dB and below is 0, 0 dB is 1 (`rms_to_perceptual`).
#[must_use]
pub fn rms_to_perceptual(rms: f32) -> f32 {
    // A value that is not a number reads as silence.
    if rms.is_nan() || rms < SILENCE_RMS {
        return 0.0;
    }
    let db = 20.0 * rms.log10();
    ((db - DB_FLOOR) / -DB_FLOOR).clamp(0.0, 1.0)
}

/// Maps a meter position between 0 and 1 to a linear root mean square: the
/// inverse of [`rms_to_perceptual`] (`perceptual_to_rms`). A position of 0
/// or less, or one that is not a number, is 0.
#[must_use]
pub fn perceptual_to_rms(position: f32) -> f32 {
    if position.is_nan() || position <= 0.0 {
        return 0.0;
    }
    let db = position * -DB_FLOOR + DB_FLOOR;
    10.0_f32.powf(db / 20.0)
}

/// Converts decibels to a linear amplitude gain (`db_to_gain`).
#[must_use]
pub fn db_to_gain(db: f32) -> f32 {
    10.0_f32.powf(db / 20.0)
}

/// Maps the position of a volume slider (0 to 2, 1 is unity) to a linear
/// gain (`volume_position_to_gain`). Every volume slider of the client
/// goes through it: of a member, of a stream, of the music that is sent,
/// of the output, of the microphone and of the sounds.
///
/// Below unity the slider follows loudness: each halving of the position
/// takes [`VOLUME_HALVING_DB`] off, which a listener hears as half as
/// loud, so the gain is `position` to the power of 1.66 and runs into
/// mute without a step. Above unity it is linear in decibels, up to
/// [`VOLUME_MAX_BOOST_DB`].
///
/// | Position | Slider | Level | Gain |
/// |---|---|---|---|
/// | 0 | 0 % | mute | 0 |
/// | 0.25 | 25 % | -20 dB | 0.100 |
/// | 0.5 | 50 % | -10 dB | 0.316 |
/// | 0.75 | 75 % | -4.2 dB | 0.620 |
/// | 1 | 100 % | 0 dB | 1 |
/// | 1.5 | 150 % | +3 dB | 1.413 |
/// | 2 | 200 % | +6 dB | 1.995 |
///
/// The curve before this one was linear in decibels over 40 dB, which
/// left a tenth of the amplitude at half the slider (-20 dB, a quarter of
/// the loudness) and jumped from -40 dB to mute at its end.
///
/// A position that is not a number is mute.
#[must_use]
pub fn volume_position_to_gain(position: f32) -> f32 {
    if position.is_nan() || position <= 0.0 {
        return 0.0;
    }
    let position = position.min(VOLUME_MAX_POSITION);
    let db = if position >= 1.0 {
        (position - 1.0) * VOLUME_MAX_BOOST_DB
    } else {
        -VOLUME_HALVING_DB * position.log2()
    };
    10.0_f32.powf(db / 20.0)
}

/// Clamps the position of a volume slider to its range. A position that is
/// not a number gives `None`: the caller keeps what it had.
#[must_use]
pub(crate) fn clamp_position(position: f32, max: f32) -> Option<f32> {
    if position.is_nan() {
        None
    } else {
        Some(position.clamp(0.0, max))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_meter_runs_from_minus_sixty_to_zero_decibels() {
        assert_eq!(rms_to_perceptual(0.0), 0.0);
        assert_eq!(rms_to_perceptual(0.000_9), 0.0);
        assert!((rms_to_perceptual(1.0) - 1.0).abs() < 1e-6);
        assert_eq!(rms_to_perceptual(4.0), 1.0);
        // -30 dB is the middle of the meter.
        assert!((rms_to_perceptual(db_to_gain(-30.0)) - 0.5).abs() < 1e-4);
        assert_eq!(rms_to_perceptual(f32::NAN), 0.0);
    }

    #[test]
    fn the_two_meter_maps_are_inverses() {
        for step in 1..=20 {
            let position = step as f32 / 20.0;
            let back = rms_to_perceptual(perceptual_to_rms(position));
            assert!(
                (back - position).abs() < 1e-4,
                "{position} came back as {back}"
            );
        }
        assert_eq!(perceptual_to_rms(0.0), 0.0);
        assert_eq!(perceptual_to_rms(-1.0), 0.0);
        assert_eq!(perceptual_to_rms(f32::NAN), 0.0);
    }

    #[test]
    fn the_volume_curve_has_its_fixed_points() {
        assert_eq!(volume_position_to_gain(0.0), 0.0);
        assert_eq!(volume_position_to_gain(-3.0), 0.0);
        assert_eq!(volume_position_to_gain(f32::NAN), 0.0);
        assert!((volume_position_to_gain(1.0) - 1.0).abs() < 1e-6);
        assert!((volume_position_to_gain(2.0) - db_to_gain(6.0)).abs() < 1e-6);
        assert!((volume_position_to_gain(9.0) - db_to_gain(6.0)).abs() < 1e-6);
    }

    #[test]
    fn half_the_slider_is_half_as_loud() {
        // 0, 25, 50, 75 and 100 % of a slider: the level in dB and the
        // amplitude that passes.
        let points = [
            (0.25, -20.0, 0.100),
            (0.5, -10.0, 0.316),
            (0.75, -4.150, 0.620),
            (1.0, 0.0, 1.0),
        ];
        assert_eq!(volume_position_to_gain(0.0), 0.0);
        for (position, db, gain) in points {
            let got = volume_position_to_gain(position);
            assert!(
                (got - db_to_gain(db)).abs() < 1e-3,
                "{position}: {got} is not {db} dB"
            );
            assert!((got - gain).abs() < 1e-3, "{position}: {got} is not {gain}");
        }
        // The music tile at 50 %: 0.250 of amplitude passes as 0.079, not
        // as the 0.025 of the curve before.
        assert!((0.25 * volume_position_to_gain(0.5) - 0.079).abs() < 1e-3);
        // It rises all the way, without a step at either end: the first
        // percent is next to nothing, and the last one ends at unity.
        let mut before = 0.0;
        for percent in 1_u8..=200 {
            let gain = volume_position_to_gain(f32::from(percent) / 100.0);
            assert!(gain > before, "{percent} %: {gain} after {before}");
            assert!(
                gain - before < 0.02,
                "{percent} %: a step of {}",
                gain - before
            );
            before = gain;
        }
        assert!(volume_position_to_gain(0.01) < 0.001);
        // Above unity the slider boosts, linear in decibels.
        assert!((volume_position_to_gain(1.5) - db_to_gain(3.0)).abs() < 1e-6);
    }

    #[test]
    fn a_position_is_clamped_and_not_a_number_is_refused() {
        assert_eq!(clamp_position(3.0, 2.0), Some(2.0));
        assert_eq!(clamp_position(-1.0, 2.0), Some(0.0));
        assert_eq!(clamp_position(f32::NAN, 2.0), None);
    }
}
