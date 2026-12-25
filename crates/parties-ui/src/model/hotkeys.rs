//! Hotkeys: the shortcuts of the things the user does mid-conversation.

use lurq::app::events::KeyboardEvent;

use super::InputMode;
use crate::{ON_A_MAC, msg};

/// What the Hotkeys page shows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Hotkeys {
    /// One entry per action, in the order of the page.
    pub shortcuts: Vec<Shortcut>,
    /// The action whose shortcut is being captured: the next keys the user
    /// presses become it. A capture ends when the page or the view changes,
    /// when the window loses the focus, and after ten seconds.
    pub capturing: Option<HotkeyAction>,
    /// Keys were captured that another action has: the page asks which of
    /// the two keeps them.
    pub clash: Option<HotkeyClash>,
    /// The system lets the shortcuts work only while the window is in
    /// front, until its user allows more: a Mac.
    pub held_back: bool,
}

/// Keys captured for one action that another action already has.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HotkeyClash {
    /// The action the keys were captured for.
    pub action: HotkeyAction,
    /// The action that has them now.
    pub holder: HotkeyAction,
    pub keys: KeyChord,
}

impl Hotkeys {
    pub fn shortcut(&self, action: HotkeyAction) -> Option<&Shortcut> {
        self.shortcuts.iter().find(|entry| entry.action == action)
    }

    /// Whether the key of `event` belongs to a shortcut that is in force,
    /// and to nothing in the window that has the keyboard: a button does not
    /// react to the key that holds the microphone open.
    ///
    /// `talking` is the way the microphone is opened while the user is in a
    /// room, and `None` outside of one: push to talk and push to mute are in
    /// force only there, each in its own mode. A chord that is held counts
    /// whatever modifiers are down with it, as games press them; any other
    /// is itself only with its own.
    pub fn claim(&self, event: &KeyboardEvent, talking: Option<InputMode>) -> bool {
        KeyName::of(event)
            .is_some_and(|key| self.in_force(key, &KeyName::modifiers(event), talking))
    }

    /// Whether the button `number` of the mouse, pressed while the
    /// `modifiers` (Ctrl, Shift, Alt, Meta) are down, is that of a shortcut
    /// that is in force, by the rule of [`Self::claim`]: it is then no way
    /// back or forward as well. Push to talk has its button for as long as
    /// `mode` is its mode, in a room or not: a button that goes back in one
    /// place and speaks in another would take the window away under
    /// whoever means to speak.
    pub fn claims_button(&self, number: u8, modifiers: [bool; 4], mode: InputMode) -> bool {
        let with = KeyName::down(modifiers);
        self.in_force(KeyName::Mouse(number), &with, Some(mode))
    }

    /// Whether `key` belongs to a shortcut that is in force while the
    /// modifiers `with` are down.
    fn in_force(&self, key: KeyName, with: &[KeyName], talking: Option<InputMode>) -> bool {
        self.shortcuts.iter().any(|shortcut| {
            let held = match shortcut.action {
                HotkeyAction::PushToTalk => Some(InputMode::PushToTalk),
                HotkeyAction::PushToMute => Some(InputMode::VoiceActivity),
                _ => None,
            };
            let in_force = held.is_none() || held == talking;
            in_force
                && shortcut.keys.as_ref().is_some_and(|chord| {
                    let (modifiers, keys) = chord.parts();
                    let fits = if held.is_some() {
                        modifiers.iter().all(|modifier| with.contains(modifier))
                    } else {
                        modifiers == with
                    };
                    fits && keys.contains(&key)
                })
        })
    }

    /// Gives `action` the shortcut `keys`, or none. It ends a capture of
    /// that action; whether another application holds the keys is not known
    /// until the core reports it.
    pub fn set(&mut self, action: HotkeyAction, keys: Option<KeyChord>) {
        if let Some(entry) = self
            .shortcuts
            .iter_mut()
            .find(|entry| entry.action == action)
        {
            entry.keys = keys;
            entry.conflict = false;
        }
        if self.capturing == Some(action) {
            self.capturing = None;
        }
        if self
            .clash
            .as_ref()
            .is_some_and(|clash| clash.action == action || clash.holder == action)
        {
            self.clash = None;
        }
    }
}

/// The shortcut of one action.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Shortcut {
    pub action: HotkeyAction,
    /// The keys; `None` is not set.
    pub keys: Option<KeyChord>,
    /// Another application has registered the same keys, so the shortcut may
    /// not reach the client while its window is in the background.
    pub conflict: bool,
}

/// What a shortcut does.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum HotkeyAction {
    PushToTalk,
    ToggleMute,
    ToggleDeafen,
    ToggleScreenShare,
    ShareActiveWindow,
    ToggleCamera,
    DiagnosticsOverlay,
    PushToMute,
}

impl HotkeyAction {
    pub const ALL: [HotkeyAction; 8] = [
        Self::PushToTalk,
        Self::ToggleMute,
        Self::ToggleDeafen,
        Self::ToggleScreenShare,
        Self::ShareActiveWindow,
        Self::ToggleCamera,
        Self::DiagnosticsOverlay,
        Self::PushToMute,
    ];

    pub fn title(self) -> &'static str {
        match self {
            Self::PushToTalk => msg::hotkey_push_to_talk(),
            Self::ToggleMute => msg::hotkey_toggle_mute(),
            Self::ToggleDeafen => msg::hotkey_toggle_deafen(),
            Self::ToggleScreenShare => msg::hotkey_toggle_share(),
            Self::ShareActiveWindow => msg::hotkey_share_window(),
            Self::ToggleCamera => msg::hotkey_toggle_camera(),
            Self::DiagnosticsOverlay => msg::hotkey_diagnostics(),
            Self::PushToMute => msg::hotkey_push_to_mute(),
        }
    }

    /// The line under the name.
    pub fn hint(self) -> &'static str {
        match self {
            Self::PushToTalk => msg::hotkey_push_to_talk_hint(),
            Self::ToggleMute => msg::hotkey_toggle_mute_hint(),
            Self::ToggleDeafen => msg::hotkey_toggle_deafen_hint(),
            Self::ToggleScreenShare => msg::hotkey_toggle_share_hint(),
            Self::ShareActiveWindow => msg::hotkey_share_window_hint(),
            Self::ToggleCamera => msg::hotkey_toggle_camera_hint(),
            Self::DiagnosticsOverlay => msg::hotkey_diagnostics_hint(),
            Self::PushToMute => msg::hotkey_push_to_mute_hint(),
        }
    }

    /// A short name for element ids: "toggle-mute".
    pub const fn slug(self) -> &'static str {
        match self {
            Self::PushToTalk => "push-to-talk",
            Self::ToggleMute => "toggle-mute",
            Self::ToggleDeafen => "toggle-deafen",
            Self::ToggleScreenShare => "toggle-screen-share",
            Self::ShareActiveWindow => "share-active-window",
            Self::ToggleCamera => "toggle-camera",
            Self::DiagnosticsOverlay => "diagnostics-overlay",
            Self::PushToMute => "push-to-mute",
        }
    }

    /// The shortcut a new installation starts with.
    pub fn default_keys(self) -> Option<KeyChord> {
        let key = match self {
            Self::PushToTalk => return Some(KeyChord::new([KeyName::Mouse(4)])),
            Self::ToggleMute => KeyName::Printed('M'),
            Self::ToggleDeafen => KeyName::Printed('D'),
            Self::ToggleScreenShare => KeyName::Printed('S'),
            Self::ShareActiveWindow => KeyName::Printed('E'),
            Self::DiagnosticsOverlay => KeyName::Function(3),
            Self::ToggleCamera | Self::PushToMute => return None,
        };
        Some(KeyChord::new([KeyName::Ctrl, KeyName::Shift, key]))
    }
}

/// A key or a button of the mouse, by the name the Hotkeys page shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeyName {
    // The modifiers.
    Ctrl,
    Shift,
    Alt,
    Meta,
    /// A button of the mouse by its number: "Mouse 4".
    Mouse(u8),
    LeftClick,
    RightClick,
    MiddleClick,
    /// A key that is called by what is printed on it: "M", ";".
    Printed(char),
    /// A key of the function row by its number: "F3".
    Function(u32),
    /// A key of the number pad by what is printed on it: "Num 5".
    Pad(char),
    /// A key without a name, by the code of the system.
    Code(u32),
    Backspace,
    Tab,
    Enter,
    Pause,
    CapsLock,
    Escape,
    Space,
    PageUp,
    PageDown,
    End,
    Home,
    Left,
    Up,
    Right,
    Down,
    PrintScreen,
    Insert,
    Delete,
    NumLock,
    ScrollLock,
}

impl KeyName {
    pub fn label(self) -> String {
        let named = match self {
            Self::Mouse(button) => return msg::key_mouse(button),
            // What is printed on a key is the same in every language.
            Self::Printed(sign) => return sign.to_string(),
            Self::Function(number) => return format!("F{number}"),
            Self::Pad(sign) => return msg::key_pad(&sign.to_string()),
            Self::Code(code) => return msg::key_code(code),
            Self::Ctrl => msg::key_ctrl(),
            Self::Shift => msg::key_shift(),
            Self::Alt if ON_A_MAC => msg::key_alt_mac(),
            Self::Alt => msg::key_alt(),
            Self::Meta if ON_A_MAC => msg::key_meta_mac(),
            Self::Meta => msg::key_meta(),
            Self::LeftClick => msg::key_left_click(),
            Self::RightClick => msg::key_right_click(),
            Self::MiddleClick => msg::key_middle_click(),
            Self::Backspace => msg::key_backspace(),
            Self::Tab => msg::key_tab(),
            Self::Enter => msg::key_enter(),
            Self::Pause => msg::key_pause(),
            Self::CapsLock => msg::key_caps_lock(),
            Self::Escape => msg::key_escape(),
            Self::Space => msg::key_space(),
            Self::PageUp => msg::key_page_up(),
            Self::PageDown => msg::key_page_down(),
            Self::End => msg::key_end(),
            Self::Home => msg::key_home(),
            Self::Left => msg::key_left(),
            Self::Up => msg::key_up(),
            Self::Right => msg::key_right(),
            Self::Down => msg::key_down(),
            Self::PrintScreen => msg::key_print_screen(),
            Self::Insert => msg::key_insert(),
            Self::Delete => msg::key_delete(),
            Self::NumLock => msg::key_num_lock(),
            Self::ScrollLock => msg::key_scroll_lock(),
        };
        named.to_owned()
    }

    const fn is_modifier(self) -> bool {
        matches!(self, Self::Ctrl | Self::Shift | Self::Alt | Self::Meta)
    }

    /// The modifiers that are down with `event`, in the order of a chord.
    fn modifiers(event: &KeyboardEvent) -> Vec<Self> {
        Self::down([event.ctrl, event.shift, event.alt, event.meta])
    }

    /// The modifiers that are down, in the order of a chord, which is the
    /// order they are told in.
    fn down(modifiers: [bool; 4]) -> Vec<Self> {
        [Self::Ctrl, Self::Shift, Self::Alt, Self::Meta]
            .into_iter()
            .zip(modifiers)
            .filter(|(_, down)| *down)
            .map(|(name, _)| name)
            .collect()
    }

    /// Whether `event` is a letter pressed with Ctrl, or with Command on a
    /// Mac, and with nothing else.
    pub(crate) fn is_command(event: &KeyboardEvent, letter: char) -> bool {
        let with = if ON_A_MAC { Self::Meta } else { Self::Ctrl };
        Self::of(event) == Some(Self::Printed(letter)) && Self::modifiers(event) == [with]
    }

    /// The key of `event`, where it is one a control of the window reacts
    /// to: the ones that press, that move, and that type. A letter goes by
    /// what it types in a Latin layout and by its place in another, as the
    /// system numbers it.
    fn of(event: &KeyboardEvent) -> Option<Self> {
        Some(match event.key.as_str() {
            "Enter" => Self::Enter,
            " " => Self::Space,
            "Tab" => Self::Tab,
            "Escape" => Self::Escape,
            "Backspace" => Self::Backspace,
            "Delete" => Self::Delete,
            "Home" => Self::Home,
            "End" => Self::End,
            "PageUp" => Self::PageUp,
            "PageDown" => Self::PageDown,
            "ArrowLeft" => Self::Left,
            "ArrowRight" => Self::Right,
            "ArrowUp" => Self::Up,
            "ArrowDown" => Self::Down,
            typed => {
                if let Some(number) = typed.strip_prefix('F').and_then(|n| n.parse().ok()) {
                    return Some(Self::Function(number));
                }
                let code = event.code.as_str();
                let place = code
                    .strip_prefix("Key")
                    .or_else(|| code.strip_prefix("Digit"));
                let mut signs = typed.chars();
                match (signs.next(), signs.next()) {
                    (Some(sign), None) if sign.is_ascii_alphabetic() => {
                        Self::Printed(sign.to_ascii_uppercase())
                    }
                    (Some(sign), None) => {
                        Self::Printed(place.and_then(|at| at.chars().next()).unwrap_or(sign))
                    }
                    _ => return None,
                }
            }
        })
    }
}

/// Keys that are pressed together, the modifiers first.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KeyChord(Vec<KeyName>);

impl KeyChord {
    pub fn new(keys: impl IntoIterator<Item = KeyName>) -> Self {
        Self(keys.into_iter().collect())
    }

    /// "Ctrl + Shift + M".
    pub fn label(&self) -> String {
        let names: Vec<String> = self.0.iter().map(|key| key.label()).collect();
        names.join(" + ")
    }

    /// The modifiers, and the other keys.
    fn parts(&self) -> (Vec<KeyName>, Vec<KeyName>) {
        self.0.iter().partition(|key| key.is_modifier())
    }
}

impl Hotkeys {
    /// The shortcuts of a new installation.
    pub fn defaults() -> Self {
        Self {
            shortcuts: HotkeyAction::ALL
                .into_iter()
                .map(|action| Shortcut {
                    action,
                    keys: action.default_keys(),
                    conflict: false,
                })
                .collect(),
            capturing: None,
            clash: None,
            held_back: false,
        }
    }

    /// Puts every shortcut back to what a new installation has.
    pub fn reset(&mut self) {
        *self = Self {
            held_back: self.held_back,
            ..Self::defaults()
        };
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lurq::core::NodeId;

    #[test]
    fn the_defaults_have_every_action_once() {
        let hotkeys = Hotkeys::defaults();
        assert_eq!(hotkeys.shortcuts.len(), HotkeyAction::ALL.len());
        for action in HotkeyAction::ALL {
            let shortcut = hotkeys.shortcut(action).expect("every action has an entry");
            assert_eq!(shortcut.keys, action.default_keys());
            assert!(!shortcut.conflict);
        }
        let keys = |action: HotkeyAction| action.default_keys().map(|keys| keys.label());
        assert_eq!(keys(HotkeyAction::PushToTalk).as_deref(), Some("Mouse 4"));
        assert_eq!(
            keys(HotkeyAction::DiagnosticsOverlay).as_deref(),
            Some("Ctrl + Shift + F3")
        );
        assert_eq!(keys(HotkeyAction::PushToMute), None);
    }

    #[test]
    fn a_side_button_is_a_shortcut_only_while_the_shortcut_is_in_force() {
        const NONE: [bool; 4] = [false; 4];
        const CTRL: [bool; 4] = [true, false, false, false];
        let (talk, activity) = (InputMode::PushToTalk, InputMode::VoiceActivity);
        let mut hotkeys = Hotkeys::defaults();
        // Push to talk, on the button that goes back: whatever else is down.
        assert!(hotkeys.claims_button(4, NONE, talk));
        assert!(hotkeys.claims_button(4, CTRL, talk));
        assert!(!hotkeys.claims_button(4, NONE, activity));
        assert!(!hotkeys.claims_button(5, NONE, talk));

        // Any other shortcut only with its own modifiers, in both modes.
        let chord = KeyChord::new([KeyName::Ctrl, KeyName::Mouse(5)]);
        hotkeys.set(HotkeyAction::ToggleMute, Some(chord));
        for mode in [talk, activity] {
            assert!(hotkeys.claims_button(5, CTRL, mode));
            assert!(!hotkeys.claims_button(5, NONE, mode));
        }

        // Push to mute is the one of the other mode.
        let button = KeyChord::new([KeyName::Mouse(5)]);
        hotkeys.set(HotkeyAction::PushToMute, Some(button));
        assert!(hotkeys.claims_button(5, NONE, activity));
        assert!(!hotkeys.claims_button(5, NONE, talk));
    }

    #[test]
    fn setting_a_shortcut_ends_its_capture_and_its_conflict() {
        let mut hotkeys = Hotkeys::defaults();
        hotkeys.shortcuts[1].conflict = true;
        hotkeys.capturing = Some(HotkeyAction::ToggleMute);

        hotkeys.set(
            HotkeyAction::ToggleMute,
            Some(KeyChord::new([KeyName::Function(9)])),
        );

        let shortcut = hotkeys.shortcut(HotkeyAction::ToggleMute).unwrap();
        let keys = shortcut.keys.as_ref().map(KeyChord::label);
        assert_eq!(keys.as_deref(), Some("F9"));
        assert!(!shortcut.conflict);
        assert_eq!(hotkeys.capturing, None);

        // Setting another action leaves a running capture alone.
        hotkeys.capturing = Some(HotkeyAction::ToggleCamera);
        hotkeys.set(HotkeyAction::PushToMute, None);
        assert_eq!(hotkeys.capturing, Some(HotkeyAction::ToggleCamera));
    }

    #[test]
    fn a_key_in_force_as_a_shortcut_is_claimed_and_no_other() {
        let press = |key: &str, code: &str, ctrl: bool, shift: bool| {
            KeyboardEvent::new(key, code, shift, ctrl, false, false, NodeId::UNASSIGNED)
        };
        let (space, m) = (
            press(" ", "Space", false, false),
            press("m", "KeyM", false, false),
        );
        let mut hotkeys = Hotkeys::defaults();
        for talking in [None, Some(InputMode::PushToTalk)] {
            assert!(
                !hotkeys.claim(&space, talking),
                "push to talk is a mouse button"
            );
        }
        hotkeys.set(
            HotkeyAction::PushToTalk,
            Some(KeyChord::new([KeyName::Space])),
        );
        assert!(hotkeys.claim(&space, Some(InputMode::PushToTalk)));
        let with_shift = press(" ", "Space", false, true);
        assert!(hotkeys.claim(&with_shift, Some(InputMode::PushToTalk)));
        assert!(!hotkeys.claim(&space, Some(InputMode::VoiceActivity)));
        assert!(
            !hotkeys.claim(&space, None),
            "nobody listens outside a room"
        );

        // A toggle is its exact chord, in a room or not, and by its place
        // in a layout that is not Latin.
        assert!(!hotkeys.claim(&m, None));
        assert!(hotkeys.claim(&press("M", "KeyM", true, true), None));
        assert!(hotkeys.claim(&press("\u{42c}", "KeyM", true, true), None));
        assert!(!hotkeys.claim(&press("Shift", "ShiftLeft", false, true), None));
    }
}
