//! Hotkeys: the shortcuts of the things the user does mid-conversation.

use crate::msg;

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
}

/// Keys captured for one action that another action already has.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HotkeyClash {
    /// The action the keys were captured for.
    pub action: HotkeyAction,
    /// The action that has them now.
    pub holder: HotkeyAction,
    /// The keys, ready to show.
    pub keys: String,
}

impl Hotkeys {
    pub fn shortcut(&self, action: HotkeyAction) -> Option<&Shortcut> {
        self.shortcuts.iter().find(|entry| entry.action == action)
    }

    /// Gives `action` the shortcut `keys`, or none. It ends a capture of
    /// that action; whether another application holds the keys is not known
    /// until the core reports it.
    pub fn set(&mut self, action: HotkeyAction, keys: Option<String>) {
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
    /// The keys, ready to show ("Ctrl + Shift + M"); `None` is not set.
    pub keys: Option<String>,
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
    ToggleCamera,
    DiagnosticsOverlay,
    PushToMute,
}

impl HotkeyAction {
    pub const ALL: [HotkeyAction; 7] = [
        Self::PushToTalk,
        Self::ToggleMute,
        Self::ToggleDeafen,
        Self::ToggleScreenShare,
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
            Self::ToggleCamera => "toggle-camera",
            Self::DiagnosticsOverlay => "diagnostics-overlay",
            Self::PushToMute => "push-to-mute",
        }
    }

    /// The shortcut a new installation starts with.
    pub fn default_keys(self) -> Option<String> {
        let key = match self {
            Self::PushToTalk => return Some(KeyName::Mouse(4).label()),
            Self::ToggleMute => KeyName::Printed('M'),
            Self::ToggleDeafen => KeyName::Printed('D'),
            Self::ToggleScreenShare => KeyName::Printed('S'),
            Self::DiagnosticsOverlay => KeyName::Function(3),
            Self::ToggleCamera | Self::PushToMute => return None,
        };
        Some(KeyName::chord(&[KeyName::Ctrl, KeyName::Shift, key]))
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
            Self::Alt => msg::key_alt(),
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

    /// Keys that are pressed together: "Ctrl + Shift + M".
    pub fn chord(keys: &[Self]) -> String {
        let names: Vec<String> = keys.iter().map(|key| key.label()).collect();
        names.join(" + ")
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
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_defaults_have_every_action_once() {
        let hotkeys = Hotkeys::defaults();
        assert_eq!(hotkeys.shortcuts.len(), HotkeyAction::ALL.len());
        for action in HotkeyAction::ALL {
            let shortcut = hotkeys.shortcut(action).expect("every action has an entry");
            assert_eq!(shortcut.keys, action.default_keys());
            assert!(!shortcut.conflict);
        }
        let keys = |action: HotkeyAction| action.default_keys();
        assert_eq!(keys(HotkeyAction::PushToTalk).as_deref(), Some("Mouse 4"));
        assert_eq!(
            keys(HotkeyAction::DiagnosticsOverlay).as_deref(),
            Some("Ctrl + Shift + F3")
        );
        assert_eq!(keys(HotkeyAction::PushToMute), None);
    }

    #[test]
    fn setting_a_shortcut_ends_its_capture_and_its_conflict() {
        let mut hotkeys = Hotkeys::defaults();
        hotkeys.shortcuts[1].conflict = true;
        hotkeys.capturing = Some(HotkeyAction::ToggleMute);

        hotkeys.set(HotkeyAction::ToggleMute, Some("F9".to_owned()));

        let shortcut = hotkeys.shortcut(HotkeyAction::ToggleMute).unwrap();
        assert_eq!(shortcut.keys.as_deref(), Some("F9"));
        assert!(!shortcut.conflict);
        assert_eq!(hotkeys.capturing, None);

        // Setting another action leaves a running capture alone.
        hotkeys.capturing = Some(HotkeyAction::ToggleCamera);
        hotkeys.set(HotkeyAction::PushToMute, None);
        assert_eq!(hotkeys.capturing, Some(HotkeyAction::ToggleCamera));
    }
}
