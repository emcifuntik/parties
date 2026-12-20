//! The defects that were known before this runner existed.
//!
//! The owner of the project found them by hand in an hour, on
//! 2026-12-20; the unit tests had seen none of them. A failure that is
//! one of them carries its label in the report, so that a run tells what
//! is still broken from what it found anew. A label says nothing about
//! whether the check passes: every check runs the same either way, and
//! once a defect is fixed its check simply passes.

/// A passkey cannot hold a new identity.
pub const PASSKEY: &str = "known 1: an identity cannot be created in a passkey";
/// A hardware key cannot hold a new identity.
pub const HARDWARE_KEY: &str = "known 2: an identity cannot be created on a hardware key";
/// Names in Cyrillic are drawn with wide gaps between the letters.
pub const CYRILLIC_GAPS: &str = "known 3: Cyrillic names have wide gaps between letters";
/// The list of input devices does not show the machine's devices.
pub const INPUT_DEVICES: &str = "known 4: the input device list does not show real devices";
/// "Test microphone" does nothing.
pub const TEST_MICROPHONE: &str = "known 5: Test microphone does nothing";
/// The output device list and "Test output" do nothing.
pub const OUTPUT: &str = "known 6: choosing an output does nothing";
/// The list of cameras does not open.
pub const CAMERA_LIST: &str = "known 7: the camera list does not open";
/// The encoder is not named.
pub const ENCODER: &str = "known 8: the encoder is not shown";
/// A second press on a list does not close it.
pub const LIST_SECOND_PRESS: &str = "known 9: a second press on a list does not close it";
/// The rows of the frame-rate list are cut.
pub const FPS_ROWS: &str = "known 10: text in the rows of the FPS list is cut";
/// Switches change without an animation.
pub const SWITCH_MOTION: &str = "known 11: switches are not animated";
/// The "+" of the title bar does nothing.
pub const TITLE_BAR_ADD: &str = "known 12: the + of the title bar does nothing";
/// The share picker shows no previews.
pub const SHARE_PREVIEWS: &str = "known 13: the share picker shows no previews";
/// A music share cannot be started.
pub const MUSIC_SHARE: &str = "known 14: music cannot be shared";
/// The members panel shows and hides without an animation.
pub const MEMBERS_PANEL_MOTION: &str = "known 15: the members panel is not animated";
/// The own preview of a screen share is choppy.
pub const OWN_PREVIEW: &str = "known 16: the own preview of a share is choppy";
/// The controls of a stream that fills the screen vanish without a fade.
pub const FULLSCREEN_FADE: &str = "known 17: the full-screen stream controls hide without a fade";
/// The wish that came with 17: a marked place on a stream that fills
/// the screen where the pointer hides at once, and the controls with it.
pub const PARKING_SLOT: &str = "known 17: a stream on the whole screen has no cursor parking slot";
/// Lists, dialogs, menus, notices and view changes come and go without
/// an animation: the same complaint as 11 and 15, for the rest of the
/// window ("the whole interface should be alive").
pub const OTHER_MOTION: &str = "known 11/15: the interface is not animated";

/// The known defect a control that does nothing is, by its id.
#[must_use]
pub fn dead_control(id: &str) -> Option<&'static str> {
    match id {
        "switch-add" => Some(TITLE_BAR_ADD),
        "voice-test-microphone" => Some(TEST_MICROPHONE),
        "voice-test-output" | "voice-output-device" => Some(OUTPUT),
        "voice-input-device" => Some(INPUT_DEVICES),
        _ if id.contains("music") => Some(MUSIC_SHARE),
        _ if id.contains("camera") => Some(CAMERA_LIST),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_dead_control_is_matched_to_what_was_reported() {
        assert_eq!(dead_control("switch-add"), Some(TITLE_BAR_ADD));
        assert_eq!(dead_control("voice-test-microphone"), Some(TEST_MICROPHONE));
        assert_eq!(dead_control("share-tab-music"), Some(MUSIC_SHARE));
        assert_eq!(dead_control("video-camera"), Some(CAMERA_LIST));
        assert_eq!(dead_control("composer-emoji"), None);
    }
}
