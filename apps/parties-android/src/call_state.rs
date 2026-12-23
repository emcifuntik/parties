//! What `CallAudio.java` says of a call beside its devices: the numbers of
//! Android's `AudioManager` read as the states the rules know. Nothing here
//! calls the system, so it is tested without a phone.

use parties_audio::device::call::{CallState, SoundFocus};

/// The state of the constants `AUDIOFOCUS_*` and `MODE_*` of
/// `android.media.AudioManager`: the last change of the audio focus the call
/// was told, and the mode the phone is in.
#[must_use]
pub const fn read(focus: i32, mode: i32) -> CallState {
    CallState {
        focus: match focus {
            // LOSS
            -1 => SoundFocus::LostForGood,
            // LOSS_TRANSIENT
            -2 => SoundFocus::LostForATime,
            // LOSS_TRANSIENT_CAN_DUCK
            -3 => SoundFocus::Shared,
            // GAIN and its kinds, and what no Android says yet.
            _ => SoundFocus::Kept,
        },
        // MODE_IN_CALL. Not MODE_RINGTONE: a phone that rings takes the
        // focus, and one that is silent does not disturb the room.
        telephone_call: mode == 2,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_numbers_of_android_are_the_states_of_a_call() {
        let quiet = CallState::default();
        for (focus, state) in [
            (1, SoundFocus::Kept),
            (-1, SoundFocus::LostForGood),
            (-2, SoundFocus::LostForATime),
            (-3, SoundFocus::Shared),
            (99, SoundFocus::Kept),
        ] {
            // Our own mode, MODE_IN_COMMUNICATION, is no telephone call.
            assert_eq!(
                read(focus, 3),
                CallState {
                    focus: state,
                    ..quiet
                }
            );
        }
        // NORMAL, RINGTONE and CALL_SCREENING are none either.
        for mode in [0, 1, 4] {
            assert_eq!(read(1, mode), quiet, "mode {mode}");
        }
        assert!(read(1, 2).telephone_call);
    }
}
