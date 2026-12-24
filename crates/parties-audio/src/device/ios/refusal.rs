//! What the numbers mean with which the system refuses something: the codes
//! of `AVAudioSession` and of the unit, read as the errors the client knows.

use crate::device::DeviceError;

/// A code of four letters, as Apple's headers write them.
const fn letters(code: [u8; 4]) -> i64 {
    u32::from_be_bytes(code) as i64
}

/// The codes of `AVAudioSessionErrorCode` (`AudioSessionTypes.h`) for what
/// another try can find gone: something else has the sound, or the client is
/// in the background and comes back to the front. And one of the unit
/// (`AUComponent.h`).
const PASSING: [i64; 8] = [
    // MediaServicesFailed: "App should wait for a
    // AVAudioSessionMediaServicesWereResetNotification".
    letters(*b"msrv"),
    // CannotInterruptOthers: going active in the background, which is
    // "allowed only when the app is the NowPlaying app".
    letters(*b"!int"),
    // SiriIsRecording.
    letters(*b"siri"),
    // CannotStartPlaying: "usually because of a lack of audio key in its
    // Info.plist", which is what playing in the background needs.
    letters(*b"!pla"),
    // CannotStartRecording: "usually because it is starting a mixable
    // recording from the background".
    letters(*b"!rec"),
    // InsufficientPriority: "another app (Phone, etc.) is controlling it".
    letters(*b"!pri"),
    // SessionNotActive: the next try activates it.
    letters(*b"inac"),
    // kAudioUnitErr_CannotDoInCurrentContext: the unit "can't perform the
    // requested action now - but it could later".
    -10_863,
];

/// The error of `what`, which the system refused with `code`.
pub(super) fn refusal(what: &str, code: i64) -> DeviceError {
    if PASSING.contains(&code) {
        return DeviceError::Interrupted;
    }
    let text = u32::try_from(code)
        .ok()
        .map(u32::to_be_bytes)
        .filter(|bytes| bytes.iter().all(|byte| byte.is_ascii_graphic()));
    DeviceError::Backend(match text {
        Some(bytes) => format!("{what}: {}", bytes.escape_ascii()),
        None => format!("{what}: {code}"),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_can_pass_is_worth_another_try() {
        // As the header writes them beside the letters.
        for code in [
            1_836_282_486,
            560_557_684,
            1_936_290_409,
            561_015_905,
            561_145_187,
            561_017_449,
            1_768_841_571,
            -10_863,
        ] {
            assert_eq!(refusal("activating", code), DeviceError::Interrupted);
            assert!(refusal("activating", code).may_pass());
        }
    }

    #[test]
    fn any_other_refusal_says_what_and_why() {
        let said = |code| refusal("the unit", code);
        // MissingEntitlement, IsBusy: nothing that passes.
        assert_eq!(
            said(1_701_737_535),
            DeviceError::Backend("the unit: ent?".to_owned())
        );
        assert_eq!(
            said(560_030_580),
            DeviceError::Backend("the unit: !act".to_owned())
        );
        assert_eq!(
            said(-10_875),
            DeviceError::Backend("the unit: -10875".to_owned())
        );
        assert_eq!(
            said(i64::MAX),
            DeviceError::Backend(format!("the unit: {}", i64::MAX))
        );
        assert!(!said(-10_875).may_pass());
    }
}
