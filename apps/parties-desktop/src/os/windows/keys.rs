//! The keys of the machine on Windows: `GetAsyncKeyState`, as the C++
//! client reads them (`App::poll_hotkeys`).
//!
//! A [`Key::Code`] is a virtual-key code. A [`Key::Mouse`] is a button by
//! its number (1 left, 2 right, 3 middle, 4 and 5 the side buttons), which
//! Windows also reads as virtual keys.

use parties_store::settings::{Key, Modifiers};

use super::win32;
use crate::hotkeys::KeySource;

/// The virtual keys of the modifiers, either side.
const VK_SHIFT: u16 = 0x10;
const VK_CONTROL: u16 = 0x11;
const VK_MENU: u16 = 0x12;
const VK_LWIN: u16 = 0x5B;
const VK_RWIN: u16 = 0x5C;
/// The left and right forms of Shift, Ctrl and Alt.
const VK_SIDED_MODIFIERS: core::ops::RangeInclusive<u16> = 0xA0..=0xA5;

/// The first and the last virtual-key code there is.
const VK_FIRST: u16 = 0x01;
const VK_LAST: u16 = 0xFE;

/// The virtual key of a mouse button; `None` for a button Windows does not
/// read as one.
#[must_use]
pub const fn mouse_virtual_key(button: u8) -> Option<u16> {
    match button {
        1 => Some(0x01),
        2 => Some(0x02),
        3 => Some(0x04),
        4 => Some(0x05),
        5 => Some(0x06),
        _ => None,
    }
}

/// The virtual key of a key of a chord.
#[must_use]
pub fn virtual_key(key: Key) -> Option<u16> {
    match key {
        Key::Code(code) => u16::try_from(code)
            .ok()
            .filter(|code| (VK_FIRST..=VK_LAST).contains(code)),
        Key::Mouse(button) => mouse_virtual_key(button),
    }
}

/// Whether a virtual key is a modifier: it is part of a chord's modifiers,
/// never one of its keys.
#[must_use]
pub fn is_modifier(virtual_key: u16) -> bool {
    matches!(
        virtual_key,
        VK_SHIFT | VK_CONTROL | VK_MENU | VK_LWIN | VK_RWIN
    ) || VK_SIDED_MODIFIERS.contains(&virtual_key)
}

/// The key of a chord a virtual key stands for; `None` for a modifier.
#[must_use]
pub fn key_of(virtual_key: u16) -> Option<Key> {
    if is_modifier(virtual_key) {
        return None;
    }
    Some(match virtual_key {
        0x01 => Key::Mouse(1),
        0x02 => Key::Mouse(2),
        0x04 => Key::Mouse(3),
        0x05 => Key::Mouse(4),
        0x06 => Key::Mouse(5),
        code => Key::Code(u32::from(code)),
    })
}

/// The keyboard and the mouse of the machine.
#[derive(Clone, Copy, Debug, Default)]
pub struct SystemKeys;

impl KeySource for SystemKeys {
    fn modifiers(&mut self) -> Modifiers {
        let mut modifiers = Modifiers::NONE;
        if win32::key_down(VK_CONTROL) {
            modifiers = modifiers.with(Modifiers::CTRL);
        }
        if win32::key_down(VK_SHIFT) {
            modifiers = modifiers.with(Modifiers::SHIFT);
        }
        if win32::key_down(VK_MENU) {
            modifiers = modifiers.with(Modifiers::ALT);
        }
        if win32::key_down(VK_LWIN) || win32::key_down(VK_RWIN) {
            modifiers = modifiers.with(Modifiers::META);
        }
        modifiers
    }

    fn is_down(&mut self, key: Key) -> bool {
        virtual_key(key).is_some_and(win32::key_down)
    }

    fn all_down(&mut self, limit: usize) -> Vec<Key> {
        (VK_FIRST..=VK_LAST)
            .filter_map(|code| key_of(code).filter(|_| win32::key_down(code)))
            .take(limit)
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mouse_buttons_are_virtual_keys_and_back() {
        for button in 1..=5 {
            let code = mouse_virtual_key(button).expect("a virtual key");
            assert_eq!(key_of(code), Some(Key::Mouse(button)));
            assert_eq!(virtual_key(Key::Mouse(button)), Some(code));
        }
        assert_eq!(mouse_virtual_key(0), None);
        assert_eq!(mouse_virtual_key(6), None);
        assert_eq!(virtual_key(Key::Mouse(16)), None);
    }

    #[test]
    fn keys_keep_their_code_and_what_is_no_key_is_none() {
        assert_eq!(virtual_key(Key::Code(0x4D)), Some(0x4D));
        assert_eq!(key_of(0x4D), Some(Key::Code(0x4D)));
        // 0x03 is a key of the keyboard (Cancel), not a mouse button.
        assert_eq!(key_of(0x03), Some(Key::Code(3)));
        assert_eq!(virtual_key(Key::Code(0)), None);
        assert_eq!(virtual_key(Key::Code(0xFF)), None);
        assert_eq!(virtual_key(Key::Code(70_000)), None);
    }

    #[test]
    fn modifiers_are_never_keys_of_a_chord() {
        for code in [
            0x10, 0x11, 0x12, 0x5B, 0x5C, 0xA0, 0xA1, 0xA2, 0xA3, 0xA4, 0xA5,
        ] {
            assert!(is_modifier(code), "{code:#x}");
            assert_eq!(key_of(code), None);
        }
        assert!(!is_modifier(0x4D));
        assert!(!is_modifier(0x9F));
        assert!(!is_modifier(0xA6));
    }
}
