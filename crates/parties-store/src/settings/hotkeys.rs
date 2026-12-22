//! Shortcuts: which keys do what while the user is in a conversation.
//!
//! A shortcut is a [`Chord`]: modifiers, and one or more keys or mouse
//! buttons held together. Key codes are those of the platform shell that
//! captured the chord (virtual-key codes on Windows), so a chord means
//! something only on the kind of system it was captured on; the database is
//! per device.
//!
//! Because the codes belong to the shell, so do the shortcuts of a new
//! installation: an action nobody has touched is [`HotkeyBinding::Default`],
//! and the shell supplies the keys. "Reset" puts every action back to that.

use core::fmt;

use super::access::{Access, Group};
use crate::limits::{MAX_CHORD_KEYS, MAX_MOUSE_BUTTON};

choice! {
    /// What a shortcut does. The list is the one of the Hotkeys page.
    HotkeyAction {
        /// Transmit while held, when the input mode is push to talk.
        PushToTalk => "push-to-talk",
        /// Mute or restore the microphone.
        ToggleMute => "toggle-mute",
        /// Silence everything heard, and the microphone.
        ToggleDeafen => "toggle-deafen",
        /// Open the share picker, or end the share.
        ToggleScreenShare => "toggle-screen-share",
        /// Share the window in front at once, or end the share.
        ShareActiveWindow => "share-active-window",
        /// Turn the camera on or off.
        ToggleCamera => "toggle-camera",
        /// Show or hide the diagnostics overlay.
        DiagnosticsOverlay => "diagnostics-overlay",
        /// Mute while held, when the input mode is voice activity.
        PushToMute => "push-to-mute",
    }
}

/// The modifier keys of a chord, as a set.
#[derive(Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct Modifiers(u8);

impl Modifiers {
    /// No modifier.
    pub const NONE: Self = Self(0);
    /// Control. The numbers of Control, Shift and Alt are those the 1.x
    /// client stored.
    pub const CTRL: Self = Self(1);
    /// Shift.
    pub const SHIFT: Self = Self(2);
    /// Alt (Option on a Mac).
    pub const ALT: Self = Self(4);
    /// The Windows key (Command on a Mac).
    pub const META: Self = Self(8);

    const ALL: u8 = 15;

    /// The set with these bits, or `None` if a bit is not a modifier.
    #[must_use]
    pub const fn from_bits(bits: u8) -> Option<Self> {
        if bits & !Self::ALL == 0 {
            Some(Self(bits))
        } else {
            None
        }
    }

    /// The set as bits.
    #[must_use]
    pub const fn bits(self) -> u8 {
        self.0
    }

    /// Both sets together.
    #[must_use]
    pub const fn with(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }

    /// Whether every modifier of `other` is in this set.
    #[must_use]
    pub const fn contains(self, other: Self) -> bool {
        self.0 & other.0 == other.0
    }
}

impl fmt::Debug for Modifiers {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let names = [
            (Self::CTRL, "Ctrl"),
            (Self::SHIFT, "Shift"),
            (Self::ALT, "Alt"),
            (Self::META, "Meta"),
        ];
        let mut list = f.debug_set();
        for (modifier, name) in names {
            if self.contains(modifier) {
                list.entry(&format_args!("{name}"));
            }
        }
        list.finish()
    }
}

/// One key or mouse button of a chord.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Key {
    /// A keyboard key, by the code the platform shell uses for it.
    Code(u32),
    /// A mouse button: 1 left, 2 right, 3 middle, 4 and 5 the side buttons.
    Mouse(u8),
}

/// A shortcut: modifiers, and one to [`MAX_CHORD_KEYS`] keys or mouse
/// buttons held together.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Chord {
    modifiers: Modifiers,
    keys: Vec<Key>,
}

impl Chord {
    /// A chord, or `None` when there is no key, more than
    /// [`MAX_CHORD_KEYS`], a key twice, or a mouse button outside 1 to
    /// [`MAX_MOUSE_BUTTON`].
    #[must_use]
    pub fn new(modifiers: Modifiers, keys: &[Key]) -> Option<Self> {
        let count_fits = (1..=MAX_CHORD_KEYS).contains(&keys.len());
        let buttons_fit = keys.iter().all(|key| match key {
            Key::Code(_) => true,
            Key::Mouse(button) => (1..=MAX_MOUSE_BUTTON).contains(button),
        });
        let distinct = keys
            .iter()
            .enumerate()
            .all(|(index, key)| !keys[..index].contains(key));
        (count_fits && buttons_fit && distinct).then(|| Self {
            modifiers,
            keys: keys.to_vec(),
        })
    }

    /// The modifiers.
    #[must_use]
    pub const fn modifiers(&self) -> Modifiers {
        self.modifiers
    }

    /// The keys and buttons, in the order they were captured.
    #[must_use]
    pub fn keys(&self) -> &[Key] {
        &self.keys
    }

    /// The form the database keeps: the modifier bits, a colon, and the
    /// keys joined by `+`, each `k<code>` or `m<button>`: `3:k77`, `0:m4`.
    fn to_text(&self) -> String {
        use fmt::Write as _;

        let mut text = format!("{}:", self.modifiers.bits());
        for (index, key) in self.keys.iter().enumerate() {
            if index > 0 {
                text.push('+');
            }
            // Writing to a `String` cannot fail.
            let _ = match key {
                Key::Code(code) => write!(text, "k{code}"),
                Key::Mouse(button) => write!(text, "m{button}"),
            };
        }
        text
    }

    fn from_text(text: &str) -> Option<Self> {
        let (modifiers, keys) = text.split_once(':')?;
        let modifiers = Modifiers::from_bits(modifiers.parse().ok()?)?;
        let keys = keys
            .split('+')
            // One more than fits, so that a chord with too many is refused
            // and not read in part.
            .take(MAX_CHORD_KEYS + 1)
            .map(|key| {
                // No sign, no space: only what `to_text` writes.
                if !key.bytes().skip(1).all(|byte| byte.is_ascii_digit()) {
                    return None;
                }
                match key.split_at_checked(1)? {
                    ("k", code) => code.parse().ok().map(Key::Code),
                    ("m", button) => button.parse().ok().map(Key::Mouse),
                    _ => None,
                }
            })
            .collect::<Option<Vec<Key>>>()?;
        Self::new(modifiers, &keys)
    }
}

/// What an action is bound to.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub enum HotkeyBinding {
    /// The user has not chosen: the shortcut of a new installation, which
    /// the platform shell supplies.
    #[default]
    Default,
    /// The user removed the shortcut.
    Unset,
    /// The user chose these keys.
    Chord(Chord),
}

impl HotkeyBinding {
    fn to_text(&self) -> Option<String> {
        match self {
            Self::Default => None,
            Self::Unset => Some("none".to_owned()),
            Self::Chord(chord) => Some(chord.to_text()),
        }
    }

    fn from_text(text: &str) -> Option<Self> {
        match text {
            "none" => Some(Self::Unset),
            chord => Chord::from_text(chord).map(Self::Chord),
        }
    }
}

/// The shortcut of every action: what the Hotkeys page edits.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct HotkeySettings {
    bindings: [HotkeyBinding; HotkeyAction::ALL.len()],
}

impl HotkeySettings {
    fn index(action: HotkeyAction) -> usize {
        HotkeyAction::ALL
            .iter()
            .position(|entry| *entry == action)
            .unwrap_or_default()
    }

    /// What an action is bound to.
    #[must_use]
    pub fn binding(&self, action: HotkeyAction) -> &HotkeyBinding {
        &self.bindings[Self::index(action)]
    }

    /// Binds an action.
    pub fn set(&mut self, action: HotkeyAction, binding: HotkeyBinding) {
        self.bindings[Self::index(action)] = binding;
    }

    /// Puts every action back to the shortcut of a new installation.
    pub fn reset(&mut self) {
        *self = Self::default();
    }
}

impl Group for HotkeySettings {
    const PREFIX: &'static str = "hotkeys";

    fn fields(&mut self, access: &mut Access<'_>) {
        for (action, binding) in HotkeyAction::ALL.iter().zip(&mut self.bindings) {
            access.parsed(
                action.name(),
                binding,
                HotkeyBinding::to_text,
                HotkeyBinding::from_text,
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_chord_has_one_to_four_distinct_keys() {
        let ctrl_shift = Modifiers::CTRL.with(Modifiers::SHIFT);
        assert!(Chord::new(ctrl_shift, &[Key::Code(77)]).is_some());
        assert!(Chord::new(Modifiers::NONE, &[Key::Mouse(4)]).is_some());
        assert!(Chord::new(Modifiers::NONE, &[Key::Code(1); 1]).is_some());
        let four = [Key::Code(1), Key::Code(2), Key::Code(3), Key::Mouse(1)];
        assert!(Chord::new(Modifiers::NONE, &four).is_some());

        assert!(Chord::new(ctrl_shift, &[]).is_none());
        let five = [
            Key::Code(1),
            Key::Code(2),
            Key::Code(3),
            Key::Code(4),
            Key::Code(5),
        ];
        assert!(Chord::new(Modifiers::NONE, &five).is_none());
        assert!(Chord::new(Modifiers::NONE, &[Key::Code(7), Key::Code(7)]).is_none());
        assert!(Chord::new(Modifiers::NONE, &[Key::Mouse(0)]).is_none());
        assert!(Chord::new(Modifiers::NONE, &[Key::Mouse(MAX_MOUSE_BUTTON + 1)]).is_none());
    }

    #[test]
    fn a_binding_reads_back_from_its_text() {
        let chords = [
            Chord::new(Modifiers::CTRL.with(Modifiers::SHIFT), &[Key::Code(77)]).unwrap(),
            Chord::new(Modifiers::NONE, &[Key::Mouse(4)]).unwrap(),
            Chord::new(Modifiers::META, &[Key::Code(u32::MAX), Key::Mouse(16)]).unwrap(),
        ];
        assert_eq!(chords[0].to_text(), "3:k77");
        assert_eq!(chords[1].to_text(), "0:m4");
        assert_eq!(chords[2].to_text(), "8:k4294967295+m16");
        for chord in chords {
            let binding = HotkeyBinding::Chord(chord);
            let text = binding.to_text().expect("a chord has a text");
            assert_eq!(HotkeyBinding::from_text(&text), Some(binding));
        }
        assert_eq!(HotkeyBinding::Unset.to_text().as_deref(), Some("none"));
        assert_eq!(HotkeyBinding::from_text("none"), Some(HotkeyBinding::Unset));
        assert_eq!(HotkeyBinding::Default.to_text(), None);
    }

    #[test]
    fn a_text_that_is_not_a_binding_is_refused() {
        for text in [
            "",
            ":",
            "3",
            "3:",
            "3:k",
            "3:x77",
            "3:k77+",
            "+",
            "16:k77",
            "-1:k77",
            "3:k-7",
            "3:k+7",
            "3:k 7",
            "3:k77+k77",
            "0:m0",
            "0:m17",
            "0:k4294967296",
            "0:k1+k2+k3+k4+k5",
            "3:k77:k78",
            "none ",
            "default",
            "3:\u{444}77",
        ] {
            assert_eq!(HotkeyBinding::from_text(text), None, "{text:?}");
        }
    }

    #[test]
    fn modifiers_are_a_set_of_four() {
        assert_eq!(Modifiers::from_bits(0), Some(Modifiers::NONE));
        assert_eq!(Modifiers::from_bits(15).map(Modifiers::bits), Some(15));
        assert_eq!(Modifiers::from_bits(16), None);
        let set = Modifiers::CTRL.with(Modifiers::ALT);
        assert!(set.contains(Modifiers::CTRL));
        assert!(!set.contains(Modifiers::SHIFT));
        assert_eq!(format!("{set:?}"), "{Ctrl, Alt}");
    }
}
