//! The small dialogs around keys: a passkey being made or asked for, a
//! hardware key being added, touched or unlocked, and what went wrong.

use super::KeyKind;

/// A dialog about a key. One is open at a time.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum KeyDialog {
    /// The system or the key is asking the user for something: there is
    /// nothing to type here.
    Waiting(KeyWait),
    /// "Keep your key in a passkey": what a passkey is, before one is made.
    PasskeyIntro,
    /// "Passkey added": the parties it is being linked to.
    PasskeyLinked(Vec<PartyLinkLine>),
    /// "Add a hardware key", at its last step: the name of the key.
    NameHardwareKey(HardwareKeyName),
    /// "Enter the PIN of your key".
    Pin(KeyPin),
    Problem(KeyProblem),
    /// "Your recovery phrase": the words, in order, for as long as the
    /// dialog is open and no longer.
    RecoveryPhrase(Vec<String>),
}

impl KeyDialog {
    /// The text of the field of the dialog, where it has one.
    pub fn text(&self) -> Option<&str> {
        match self {
            Self::NameHardwareKey(name) => Some(&name.name),
            Self::Pin(pin) => Some(&pin.pin),
            Self::Waiting(_)
            | Self::PasskeyIntro
            | Self::PasskeyLinked(_)
            | Self::Problem(_)
            | Self::RecoveryPhrase(_) => None,
        }
    }

    /// Puts `text` into the field of the dialog, where it has one.
    pub fn set_text(&mut self, text: String) {
        match self {
            Self::NameHardwareKey(name) => name.name = text,
            Self::Pin(pin) => pin.pin = text,
            Self::Waiting(_)
            | Self::PasskeyIntro
            | Self::PasskeyLinked(_)
            | Self::Problem(_)
            | Self::RecoveryPhrase(_) => {}
        }
    }
}

/// What the user is waited for, and by what.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KeyWait {
    pub kind: KeyKind,
    /// "Unlock with your passkey", "Touch your security key".
    pub title: String,
    /// "Windows Hello is asking for your face, fingerprint or PIN".
    pub line: String,
    /// "Needed once on this PC", "Signing in to Night Shift".
    pub note: String,
    /// Whether another key can be used instead.
    pub another_key: bool,
}

/// A party the new passkey is linked to, and how far that is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PartyLinkLine {
    pub party: String,
    pub state: KeyLinkState,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeyLinkState {
    Linked,
    Linking,
    /// The party is offline: it is linked the next time it connects.
    Later,
}

impl KeyLinkState {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Linked => "Linked",
            Self::Linking => "Linking",
            Self::Later => "Offline, links next time",
        }
    }
}

/// The last step of adding a hardware key.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HardwareKeyName {
    /// The text in the name field.
    pub name: String,
}

/// The PIN of a hardware key, which the key itself checks.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KeyPin {
    /// The party that asks for the PIN as well as a touch.
    pub party: String,
    /// What is typed. It never leaves the dialog but for the key.
    pub pin: String,
    /// The PIN is shown as typed.
    pub shown: bool,
    /// How many wrong tries the key still allows.
    pub attempts_left: u32,
}

/// What went wrong with a key.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeyProblem {
    /// The passkey provider of this device cannot unlock a key.
    PasskeyUnsupported,
    /// No hardware key answered.
    NoHardwareKey,
}

impl KeyProblem {
    pub const fn title(self) -> &'static str {
        match self {
            Self::PasskeyUnsupported => "This PC cannot keep a key in a passkey",
            Self::NoHardwareKey => "No security key found",
        }
    }

    pub const fn line(self) -> &'static str {
        match self {
            Self::PasskeyUnsupported => {
                "The passkey provider does not support unlocking a key yet."
            }
            Self::NoHardwareKey => "Plug it in or hold it to the reader, then try again.",
        }
    }

    /// What to try, one line each.
    pub const fn advice(self) -> [&'static str; 3] {
        match self {
            Self::PasskeyUnsupported => [
                "Windows Hello: update Windows 11 to the latest version.",
                "Password managers: support varies, try Windows Hello.",
                "You can keep the key on this device or on a hardware key.",
            ],
            Self::NoHardwareKey => [
                "USB: push the key in until its light comes on.",
                "NFC: hold the key flat against the reader.",
                "Close other apps that may be using the key.",
            ],
        }
    }

    /// The way around the problem, on the button next to "Try again".
    pub const fn way_around(self) -> &'static str {
        match self {
            Self::PasskeyUnsupported => "Keep it on this device",
            Self::NoHardwareKey => "Use recovery phrase instead",
        }
    }
}
