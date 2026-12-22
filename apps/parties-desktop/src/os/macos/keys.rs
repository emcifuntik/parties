//! The keys of the machine on macOS: the state the system keeps of its
//! keyboard and mouse (`CGEventSource`), read as the Windows shell reads
//! its own.
//!
//! A [`Key::Code`] is the same number on both systems, a virtual-key code
//! of Windows: the names of the keys, the chords of a new installation and
//! the check whether a key of the window is a shortcut all go by it
//! ([`crate::hotkeys`]). [`KEYS`] says which key of a Mac has which. The
//! codes of a Mac are places on the keyboard and not letters, as those are;
//! for a keyboard that is laid out in another way than the American one
//! the names are of the American one.
//!
//! macOS lets a program read the keys of others only when the user allowed
//! it (System Settings, Privacy & Security, Input Monitoring). They are
//! asked when they choose push to talk or a shortcut of their own, not at
//! the start of a client whose shortcuts they may never use; until then the
//! shortcuts work while the client is in front, which their page says.

use objc2_core_graphics::{CGEventFlags, CGEventSource, CGEventSourceStateID, CGMouseButton};
use parties_store::settings::{Key, Modifiers};

use super::native::{KeyAccess, ask_for_keys, key_access};
use crate::hotkeys::KeySource;

/// Where the system keeps the answer of the user.
const SETTINGS: &str =
    "x-apple.systempreferences:com.apple.preference.security?Privacy_ListenEvent";

/// The state that is read: what the hardware says, not what programs send.
const HARDWARE: CGEventSourceStateID = CGEventSourceStateID::HIDSystemState;

/// The keys of a Mac, by the code of the system, and the virtual-key code
/// each has here. The modifiers are not among them, nor is Caps Lock, whose
/// state is whether it is on.
const KEYS: [(u16, u32); 101] = [
    (0x00, 0x41), // A
    (0x01, 0x53), // S
    (0x02, 0x44), // D
    (0x03, 0x46), // F
    (0x04, 0x48), // H
    (0x05, 0x47), // G
    (0x06, 0x5A), // Z
    (0x07, 0x58), // X
    (0x08, 0x43), // C
    (0x09, 0x56), // V
    (0x0A, 0xE2), // the key beside the left Shift of an ISO keyboard
    (0x0B, 0x42), // B
    (0x0C, 0x51), // Q
    (0x0D, 0x57), // W
    (0x0E, 0x45), // E
    (0x0F, 0x52), // R
    (0x10, 0x59), // Y
    (0x11, 0x54), // T
    (0x12, 0x31), // 1
    (0x13, 0x32), // 2
    (0x14, 0x33), // 3
    (0x15, 0x34), // 4
    (0x16, 0x36), // 6
    (0x17, 0x35), // 5
    (0x18, 0xBB), // =
    (0x19, 0x39), // 9
    (0x1A, 0x37), // 7
    (0x1B, 0xBD), // -
    (0x1C, 0x38), // 8
    (0x1D, 0x30), // 0
    (0x1E, 0xDD), // ]
    (0x1F, 0x4F), // O
    (0x20, 0x55), // U
    (0x21, 0xDB), // [
    (0x22, 0x49), // I
    (0x23, 0x50), // P
    (0x24, 0x0D), // Return
    (0x25, 0x4C), // L
    (0x26, 0x4A), // J
    (0x27, 0xDE), // '
    (0x28, 0x4B), // K
    (0x29, 0xBA), // ;
    (0x2A, 0xDC), // \
    (0x2B, 0xBC), // ,
    (0x2C, 0xBF), // /
    (0x2D, 0x4E), // N
    (0x2E, 0x4D), // M
    (0x2F, 0xBE), // .
    (0x30, 0x09), // Tab
    (0x31, 0x20), // Space
    (0x32, 0xC0), // `
    (0x33, 0x08), // Delete, which is Backspace
    (0x35, 0x1B), // Escape
    (0x40, 0x80), // F17
    (0x41, 0x6E), // . of the number pad
    (0x43, 0x6A), // * of the number pad
    (0x45, 0x6B), // + of the number pad
    (0x47, 0x90), // Clear, where Num Lock is
    (0x4B, 0x6F), // / of the number pad
    (0x4C, 0x0D), // Enter of the number pad
    (0x4E, 0x6D), // - of the number pad
    (0x4F, 0x81), // F18
    (0x50, 0x82), // F19
    (0x51, 0xBB), // = of the number pad
    (0x52, 0x60), // 0 of the number pad
    (0x53, 0x61), // 1 of the number pad
    (0x54, 0x62), // 2 of the number pad
    (0x55, 0x63), // 3 of the number pad
    (0x56, 0x64), // 4 of the number pad
    (0x57, 0x65), // 5 of the number pad
    (0x58, 0x66), // 6 of the number pad
    (0x59, 0x67), // 7 of the number pad
    (0x5A, 0x83), // F20
    (0x5B, 0x68), // 8 of the number pad
    (0x5C, 0x69), // 9 of the number pad
    (0x60, 0x74), // F5
    (0x61, 0x75), // F6
    (0x62, 0x76), // F7
    (0x63, 0x72), // F3
    (0x64, 0x77), // F8
    (0x65, 0x78), // F9
    (0x67, 0x7A), // F11
    (0x69, 0x7C), // F13
    (0x6A, 0x7F), // F16
    (0x6B, 0x7D), // F14
    (0x6D, 0x79), // F10
    (0x6F, 0x7B), // F12
    (0x71, 0x7E), // F15
    (0x72, 0x2D), // Help, where Insert is
    (0x73, 0x24), // Home
    (0x74, 0x21), // Page Up
    (0x75, 0x2E), // Forward Delete
    (0x76, 0x73), // F4
    (0x77, 0x23), // End
    (0x78, 0x71), // F2
    (0x79, 0x22), // Page Down
    (0x7A, 0x70), // F1
    (0x7B, 0x25), // Left
    (0x7C, 0x27), // Right
    (0x7D, 0x28), // Down
    (0x7E, 0x26), // Up
];

/// The number of the last mouse button that can be read (as
/// [`Key::Mouse`] counts them, from 1).
const LAST_BUTTON: u8 = 5;

/// The keyboard and the mouse of the machine.
#[derive(Clone, Copy, Debug)]
pub struct SystemKeys;

/// Whether the key with a code of the system is down.
fn key_down(code: u16) -> bool {
    CGEventSource::key_state(HARDWARE, code)
}

/// Whether a mouse button is down, by its number from 1.
fn button_down(button: u8) -> bool {
    // The system counts from 0 and in the same order: left, right, middle,
    // then the side buttons.
    (1..=LAST_BUTTON).contains(&button)
        && CGEventSource::button_state(HARDWARE, CGMouseButton(u32::from(button) - 1))
}

/// The modifiers among the flags of the system.
fn modifiers_of(flags: CGEventFlags) -> Modifiers {
    [
        (CGEventFlags::MaskControl, Modifiers::CTRL),
        (CGEventFlags::MaskShift, Modifiers::SHIFT),
        (CGEventFlags::MaskAlternate, Modifiers::ALT),
        (CGEventFlags::MaskCommand, Modifiers::META),
    ]
    .into_iter()
    .filter(|(flag, _)| flags.contains(*flag))
    .fold(Modifiers::NONE, |all, (_, modifier)| all.with(modifier))
}

impl KeySource for SystemKeys {
    fn modifiers(&mut self) -> Modifiers {
        modifiers_of(CGEventSource::flags_state(HARDWARE))
    }

    fn is_down(&mut self, key: Key) -> bool {
        match key {
            Key::Mouse(button) => button_down(button),
            Key::Code(wanted) => KEYS
                .iter()
                .any(|(code, key)| *key == wanted && key_down(*code)),
        }
    }

    fn all_down(&mut self, limit: usize) -> Vec<Key> {
        let buttons = (1..=LAST_BUTTON)
            .filter(|button| button_down(*button))
            .map(Key::Mouse);
        let keys = KEYS
            .iter()
            .filter(|(code, _)| key_down(*code))
            .map(|(_, key)| Key::Code(*key));
        let mut down = Vec::new();
        for key in buttons.chain(keys) {
            // Two keys of a Mac can be one here: Return and Enter.
            if down.len() < limit && !down.contains(&key) {
                down.push(key);
            }
        }
        down
    }

    fn read_everywhere(&mut self) -> bool {
        key_access() == KeyAccess::Given
    }

    fn ask_to_read_everywhere(&mut self, insist: bool) {
        match key_access() {
            KeyAccess::Given => {}
            KeyAccess::NotAsked => ask_for_keys(),
            // The system asks once; after that only its settings help.
            KeyAccess::Refused if insist => {
                let opened = std::process::Command::new("/usr/bin/open")
                    .arg(SETTINGS)
                    .spawn();
                if let Err(error) = opened {
                    tracing::warn!(%error, "the settings of the system did not open");
                }
            }
            KeyAccess::Refused => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use parties_ui::model::KeyName;

    use super::*;
    use crate::hotkeys::{default_chord, key_name};
    use parties_store::settings::HotkeyAction;

    #[test]
    fn every_key_is_listed_once_and_nearly_all_have_a_name() {
        for (index, (code, key)) in KEYS.iter().enumerate() {
            assert!(*code < 128, "{code:#x} is a code of the system");
            assert!(KEYS[..index].iter().all(|(other, _)| other != code));
            // Only the extra key of an ISO keyboard has no name of its own.
            let named = !matches!(key_name(Key::Code(*key)), KeyName::Code(_));
            assert!(named || *key == 0xE2, "{key:#x} has no name");
        }
    }

    #[test]
    fn the_shortcuts_of_a_new_installation_can_be_pressed() {
        for action in HotkeyAction::ALL {
            let Some(chord) = default_chord(*action) else {
                continue;
            };
            for key in chord.keys() {
                match key {
                    Key::Mouse(button) => assert!(*button <= LAST_BUTTON),
                    Key::Code(wanted) => assert!(
                        KEYS.iter().any(|(_, key)| key == wanted),
                        "{action:?}: {wanted:#x} is on no key"
                    ),
                }
            }
        }
    }

    #[test]
    fn the_flags_are_the_modifiers() {
        assert_eq!(modifiers_of(CGEventFlags::empty()), Modifiers::NONE);
        assert_eq!(
            modifiers_of(CGEventFlags::MaskControl | CGEventFlags::MaskShift),
            Modifiers::CTRL.with(Modifiers::SHIFT)
        );
        assert_eq!(
            modifiers_of(CGEventFlags::MaskAlternate | CGEventFlags::MaskCommand),
            Modifiers::ALT.with(Modifiers::META)
        );
        assert_eq!(modifiers_of(CGEventFlags::MaskAlphaShift), Modifiers::NONE);
    }

    #[test]
    fn a_button_the_system_does_not_have_is_up() {
        assert!(!button_down(0) && !button_down(LAST_BUTTON + 1));
    }
}
