//! The small dialogs around keys: a passkey being made or asked for, a
//! hardware key being added, touched or unlocked, and what went wrong.
//!
//! Where the system has a dialog of its own for security keys, the dialog
//! here waits for that one ([`KeyWait::of`]). Where it has none, Parties
//! says each step itself: `key_steps` makes the dialog of a step, and
//! `key_pin` holds the two that ask for a PIN.

use super::{KeyKind, KeyPin, KeyProblem, KeyReplug, NewKeyPin, Secret};
use crate::msg;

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
    /// "Set a PIN for your key".
    SetPin(NewKeyPin),
    /// "Take the key out and put it back".
    Replug(KeyReplug),
    Problem(KeyProblem),
    /// "Your recovery phrase": the words, in order, for as long as the
    /// dialog is open and no longer.
    RecoveryPhrase(Secret<Vec<String>>),
}

impl KeyDialog {
    /// The name in the field of the dialog that asks for one. A PIN is no
    /// part of the state, and this never gives one.
    pub fn text(&self) -> Option<&str> {
        match self {
            Self::NameHardwareKey(name) => Some(&name.name),
            _ => None,
        }
    }

    /// Puts `text` into the name field of the dialog, where it has one.
    pub fn set_text(&mut self, text: String) {
        if let Self::NameHardwareKey(name) = self {
            name.name = text;
        }
    }
}

/// What the user is waited for, and by what.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KeyWait {
    pub kind: KeyKind,
    pub sign: WaitSign,
    /// "Unlock with your passkey", "Touch your security key".
    pub title: String,
    /// "Windows Hello is asking for your face, fingerprint or PIN".
    pub line: String,
    /// The line says that the key refused something: a finger it did not
    /// recognise.
    pub refused: bool,
    /// "Needed once on this computer", "Signing in to Night Shift".
    pub note: String,
    /// What can be done instead of what is waited for.
    pub instead: Option<WaitInstead>,
}

/// The glyph of a wait: what the user is to do, or what is asked for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WaitSign {
    /// A finger: a passkey, or a security key that reads one.
    Finger,
    /// A security key, to be touched.
    Key,
    /// A security key, to be plugged in.
    Plug,
}

/// The button of a wait next to "Cancel".
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WaitInstead {
    /// "Use another key".
    AnotherKey,
    /// "Use the PIN instead" of a finger.
    Pin,
}

impl WaitInstead {
    pub fn label(self) -> &'static str {
        match self {
            Self::AnotherKey => msg::key_use_another(),
            Self::Pin => msg::key_use_pin(),
        }
    }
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
    pub fn label(self) -> &'static str {
        match self {
            Self::Linked => msg::key_linked(),
            Self::Linking => msg::key_linking(),
            Self::Later => msg::key_link_later(),
        }
    }
}

/// The last step of adding a hardware key.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HardwareKeyName {
    /// The text in the name field.
    pub name: String,
}

/// What a key is asked for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum KeyTask {
    /// The first run: a new identity whose key the passkey or the hardware
    /// key gives.
    Create,
    /// "I already have a key": the identity comes to this device from the
    /// passkey or the hardware key that has it.
    Restore,
    /// The identity is on record here and its key is not at hand: the
    /// passkey gives it back to this device, the hardware key to this run.
    Unlock,
    /// "Add a passkey", "Add a hardware key": a second key of the identity.
    Add,
    /// "Show recovery phrase" of an identity in a passkey: the words are
    /// shown once the passkey verified its user and gave the key again.
    Reveal,
}

impl KeyWait {
    /// What the dialog says while the system asks the user for `kind`,
    /// for `task`.
    pub fn of(kind: KeyKind, task: KeyTask) -> Self {
        let (title, line, note) = match (kind, task) {
            (KeyKind::Passkey, KeyTask::Create) => (
                msg::key_wait_create_passkey(),
                msg::key_wait_passkey_twice(),
                msg::key_wait_choose_provider(),
            ),
            (KeyKind::Passkey, KeyTask::Add) => (
                msg::key_wait_add_passkey(),
                msg::key_wait_passkey_twice(),
                msg::key_wait_one_more_key(),
            ),
            (KeyKind::Passkey, KeyTask::Restore) => (
                msg::key_wait_restore_passkey(),
                msg::key_wait_passkey_asked(),
                msg::key_wait_where_kept(),
            ),
            (KeyKind::Passkey, KeyTask::Unlock) => (
                msg::key_wait_unlock_passkey(),
                msg::key_wait_passkey_asked(),
                msg::key_wait_once(),
            ),
            (KeyKind::HardwareKey, KeyTask::Create) => (
                msg::key_wait_touch(),
                msg::key_wait_hardware_twice(),
                msg::key_wait_plug_in(),
            ),
            (KeyKind::HardwareKey, KeyTask::Add) => (
                msg::key_wait_touch(),
                msg::key_wait_hardware_twice(),
                msg::key_wait_one_more_key(),
            ),
            (KeyKind::HardwareKey, KeyTask::Restore) => (
                msg::key_wait_touch(),
                msg::key_wait_identity_asked(),
                msg::key_wait_plug_in(),
            ),
            (KeyKind::HardwareKey, KeyTask::Unlock) => (
                msg::key_wait_touch(),
                msg::key_wait_hardware_asked(),
                msg::key_wait_each_start(),
            ),
            (KeyKind::Passkey, KeyTask::Reveal) => (
                msg::key_wait_show_phrase(),
                msg::key_wait_passkey_asked(),
                msg::key_wait_words_show(),
            ),
            (KeyKind::HardwareKey, KeyTask::Reveal) => (
                msg::key_wait_touch(),
                msg::key_wait_hardware_asked(),
                msg::key_wait_words_show(),
            ),
        };
        Self {
            kind,
            sign: match kind {
                KeyKind::Passkey => WaitSign::Finger,
                KeyKind::HardwareKey => WaitSign::Key,
            },
            title: title.to_owned(),
            line: line.to_owned(),
            refused: false,
            note: note.to_owned(),
            instead: None,
        }
    }
}
