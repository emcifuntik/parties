//! The first run: making an identity, bringing one back, and writing down
//! the recovery phrase of a key that lives on this device.

use super::Picture;

/// How many words a recovery phrase has.
pub const PHRASE_WORDS: usize = 12;

/// What the window shows before the user has an identity. One step at a
/// time; the window has no switcher while one is open.
#[derive(Clone, Debug, PartialEq)]
pub enum Onboarding {
    Create(CreateIdentity),
    Restore(RestoreIdentity),
    Backup(BackupPhrase),
}

/// "Create your identity".
#[derive(Clone, Debug, PartialEq)]
pub struct CreateIdentity {
    /// The text in the display name field.
    pub name: String,
    pub picture: Option<Picture>,
    /// Where the new key will live.
    pub home: KeyHome,
}

/// Where a new key lives.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum KeyHome {
    /// In a passkey: the system or a password manager keeps it.
    Passkey,
    /// On this device, backed up with a recovery phrase.
    Device,
    /// On a hardware key.
    HardwareKey,
}

impl KeyHome {
    pub const ALL: [KeyHome; 3] = [Self::Passkey, Self::Device, Self::HardwareKey];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Passkey => "In a passkey",
            Self::Device => "On this device",
            Self::HardwareKey => "On a hardware key",
        }
    }

    /// The line under the label. A passkey is a copy that cannot be lost,
    /// not a stronger lock, and the words say so.
    pub const fn hint(self) -> &'static str {
        match self {
            Self::Passkey => {
                "Windows Hello or your password manager keeps it, so you cannot lose it."
            }
            Self::Device => "Simple. Back it up with a recovery phrase.",
            Self::HardwareKey => "Strongest. Needs a YubiKey or another FIDO2 key.",
        }
    }

    /// The word in the chip next to the label, if it has one.
    pub const fn note(self) -> Option<&'static str> {
        match self {
            Self::Passkey => Some("Recommended"),
            Self::Device => None,
            Self::HardwareKey => Some("Optional"),
        }
    }

    pub const fn slug(self) -> &'static str {
        match self {
            Self::Passkey => "passkey",
            Self::Device => "device",
            Self::HardwareKey => "hardware-key",
        }
    }
}

/// "Restore your identity", or "Enter your recovery phrase" for an
/// identity whose key is missing from this device's keystore.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RestoreIdentity {
    pub method: RestoreMethod,
    /// What is typed or pasted into the boxes of the phrase: the words,
    /// separated by spaces.
    pub phrase: String,
    /// Why the last attempt was refused.
    pub error: Option<String>,
    /// The key the phrase was read as. Nothing is stored before the user
    /// saw its fingerprint and said that it is theirs: a phrase with a
    /// word out of place can still be a phrase, of another key.
    pub checked: Option<CheckedPhrase>,
    /// The fingerprint of the identity on record whose key the keystore
    /// no longer has: the step takes the phrase of that key only.
    pub missing: Option<String>,
}

impl Default for RestoreIdentity {
    fn default() -> Self {
        Self::new()
    }
}

/// A phrase that was read as a key.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CheckedPhrase {
    /// The words that were read, as [`RestoreIdentity::words`] gives them.
    pub words: Vec<String>,
    /// The fingerprint of the key they make, as Settings shows one.
    pub fingerprint: String,
}

impl RestoreIdentity {
    /// The step with nothing typed yet, the phrase chosen.
    pub const fn new() -> Self {
        Self {
            method: RestoreMethod::Phrase,
            phrase: String::new(),
            error: None,
            checked: None,
            missing: None,
        }
    }

    /// "Enter your recovery phrase" for the identity of `fingerprint`,
    /// whose key the keystore no longer has.
    pub fn missing(fingerprint: String) -> Self {
        Self {
            missing: Some(fingerprint),
            ..Self::new()
        }
    }

    /// The fingerprint of the key the phrase in the boxes makes, once it
    /// was read; `None` while it was not, or after a word changed.
    pub fn found(&self) -> Option<&str> {
        self.checked
            .as_ref()
            .filter(|checked| checked.words == self.words())
            .map(|checked| checked.fingerprint.as_str())
    }

    /// The words typed so far, in lower case, at most a whole phrase.
    pub fn words(&self) -> Vec<String> {
        self.phrase
            .split_whitespace()
            .take(PHRASE_WORDS)
            .map(str::to_lowercase)
            .collect()
    }

    /// The box the next letter goes into: the word being typed, or the one
    /// after a space. The last box when the phrase is full.
    pub fn active_box(&self) -> usize {
        let words = self.phrase.split_whitespace().count();
        let typing = !self.phrase.is_empty() && !self.phrase.ends_with(char::is_whitespace);
        let index = if typing {
            words.saturating_sub(1)
        } else {
            words
        };
        index.min(PHRASE_WORDS - 1)
    }

    /// "7 of 12 words": the words that are finished, without the one being
    /// typed. A full phrase counts its last word too.
    pub fn progress(&self) -> String {
        let words = self.words().len();
        let typing = !self.phrase.is_empty() && !self.phrase.ends_with(char::is_whitespace);
        let finished = if typing && words < PHRASE_WORDS {
            words - 1
        } else {
            words
        };
        format!("{finished} of {PHRASE_WORDS} words")
    }
}

/// The ways to bring a key back.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum RestoreMethod {
    Passkey,
    Phrase,
    KeyFile,
    HardwareKey,
}

impl RestoreMethod {
    pub const ALL: [RestoreMethod; 4] = [
        Self::Passkey,
        Self::Phrase,
        Self::KeyFile,
        Self::HardwareKey,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Passkey => "Passkey",
            Self::Phrase => "Recovery phrase",
            Self::KeyFile => "Key file",
            Self::HardwareKey => "Hardware key",
        }
    }

    pub const fn hint(self) -> &'static str {
        match self {
            Self::Passkey => "Windows Hello, iCloud Keychain or your password manager",
            Self::Phrase => "12 words, in their original order",
            Self::KeyFile => "A key file exported from another device",
            Self::HardwareKey => "Plug in or tap your key",
        }
    }

    pub const fn slug(self) -> &'static str {
        match self {
            Self::Passkey => "passkey",
            Self::Phrase => "phrase",
            Self::KeyFile => "key-file",
            Self::HardwareKey => "hardware-key",
        }
    }
}

/// "Save your recovery phrase", right after a key was made on this device.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BackupPhrase {
    /// The words, in order.
    pub words: Vec<String>,
    /// The user says they wrote them down.
    pub written: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn restore(phrase: &str) -> RestoreIdentity {
        RestoreIdentity {
            phrase: phrase.to_owned(),
            ..RestoreIdentity::new()
        }
    }

    #[test]
    fn a_key_found_for_a_phrase_holds_only_while_its_words_stay() {
        let mut step = restore("a b c d e f g h i j k l");
        assert_eq!(step.found(), None);
        step.checked = Some(CheckedPhrase {
            words: step.words(),
            fingerprint: "71:08:BB:6E:20:91:4F:3A".to_owned(),
        });
        assert_eq!(step.found(), Some("71:08:BB:6E:20:91:4F:3A"));
        // Spaces and case are not words.
        step.phrase = " A b c d e f g h i j k l ".to_owned();
        assert_eq!(step.found(), Some("71:08:BB:6E:20:91:4F:3A"));
        // Two words swapped are another phrase.
        step.phrase = "b a c d e f g h i j k l".to_owned();
        assert_eq!(step.found(), None);
    }

    #[test]
    fn the_caret_stands_in_the_word_being_typed() {
        assert_eq!(restore("").active_box(), 0);
        assert_eq!(restore("am").active_box(), 0);
        assert_eq!(restore("amber ").active_box(), 1);
        assert_eq!(restore("amber  vessel orb").active_box(), 2);
        let full = "a b c d e f g h i j k l";
        assert_eq!(restore(full).active_box(), 11);
        assert_eq!(restore(&format!("{full} m n")).active_box(), 11);
    }

    #[test]
    fn a_pasted_phrase_fills_the_boxes_in_lower_case() {
        let pasted = restore("  Amber\tVessel\nORBIT ");
        assert_eq!(pasted.words(), ["amber", "vessel", "orbit"]);
        assert_eq!(pasted.progress(), "3 of 12 words");
        assert_eq!(restore("amber ve").progress(), "1 of 12 words");
        assert_eq!(
            restore("a b c d e f g h i j k l").progress(),
            "12 of 12 words"
        );
    }
}
