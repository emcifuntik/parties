//! The first run: making an identity, bringing one back, and writing down
//! the recovery phrase of a key that lives on this device.

use super::{KeyKind, Picture, Secret};
use crate::{ON_A_MAC, msg};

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

impl Onboarding {
    /// "Restore your identity", asked for from this step.
    pub fn restores(self) -> Self {
        let left = match self {
            Self::Create(create) => Some(CreateIdentity {
                making: false,
                ..create
            }),
            Self::Restore(restore) => restore.left,
            Self::Backup(_) => None,
        };
        Self::Restore(RestoreIdentity {
            left,
            ..RestoreIdentity::new()
        })
    }

    /// The first step: the one this was opened from, as it was left, or
    /// this one if it is that. What was typed since is forgotten.
    pub fn left(self) -> Option<Self> {
        match self {
            Self::Restore(restore) => restore.left.map(Self::Create),
            Self::Create(_) => Some(self),
            Self::Backup(_) => None,
        }
    }
}

/// "Create your identity".
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CreateIdentity {
    /// The text in the display name field.
    pub name: String,
    pub picture: Option<Picture>,
    /// Where the new key will live.
    pub home: KeyHome,
    /// The key is being made on this device.
    pub making: bool,
}

impl CreateIdentity {
    /// The step for a user who may be called `name`, with a key in `home`.
    pub const fn new(name: String, home: KeyHome) -> Self {
        Self {
            name,
            picture: None,
            home,
            making: false,
        }
    }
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

    pub fn label(self) -> &'static str {
        match self {
            Self::Passkey => msg::key_home_passkey(),
            Self::Device => msg::key_home_device(),
            Self::HardwareKey => msg::key_home_hardware(),
        }
    }

    /// The line under the label. A passkey is a copy that cannot be lost,
    /// not a stronger lock, and the words say so.
    pub fn hint(self) -> &'static str {
        match self {
            Self::Passkey if ON_A_MAC => msg::key_home_passkey_hint_mac(),
            Self::Passkey => msg::key_home_passkey_hint(),
            Self::Device => msg::key_home_device_hint(),
            Self::HardwareKey => msg::key_home_hardware_hint(),
        }
    }

    /// The word in the chip next to the label, if it has one.
    pub fn note(self) -> Option<&'static str> {
        match self {
            Self::Passkey => Some(msg::key_home_recommended()),
            Self::Device => None,
            Self::HardwareKey => Some(msg::key_home_optional()),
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

/// "Restore your identity", or the step that brings back the key of the
/// identity on record: "Enter your recovery phrase" for a key that is
/// missing from this device's keystore, "Unlock with your passkey",
/// "Unlock with your hardware key".
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RestoreIdentity {
    pub method: RestoreMethod,
    /// What is typed or pasted into the boxes of the phrase: the words,
    /// separated by spaces.
    pub phrase: Secret<String>,
    /// Why the last attempt was refused.
    pub error: Option<String>,
    /// The words that were sent, while what comes of them is not known.
    pub asking: Option<Secret<Vec<String>>>,
    /// The key the phrase was read as. Nothing is stored before the user
    /// saw its fingerprint and said that it is theirs: a phrase with a
    /// word out of place can still be a phrase, of another key.
    pub checked: Option<CheckedPhrase>,
    /// The fingerprint of the identity on record whose key is not at
    /// hand: the step takes that key only.
    pub missing: Option<String>,
    /// Where the key of the identity on record is kept, when it is not
    /// this device alone: a passkey gives it back to the keystore, a
    /// hardware key to this run of the client.
    pub kept: Option<KeyKind>,
    /// The first step as it was left for this one: back leads to it with
    /// the name and the picture that were chosen there.
    pub left: Option<CreateIdentity>,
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
    pub words: Secret<Vec<String>>,
    /// The fingerprint of the key they make, as Settings shows one.
    pub fingerprint: String,
}

impl RestoreIdentity {
    /// The step with nothing typed yet, the phrase chosen.
    pub const fn new() -> Self {
        Self {
            method: RestoreMethod::Phrase,
            phrase: Secret::new(String::new()),
            error: None,
            asking: None,
            checked: None,
            missing: None,
            kept: None,
            left: None,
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

    /// "Unlock with your passkey" or "Unlock with your hardware key" for
    /// the identity of `fingerprint`: its key is kept in one, and is not
    /// at hand on this device or in this run.
    pub fn locked(fingerprint: String, kept: KeyKind) -> Self {
        Self {
            method: match kept {
                KeyKind::Passkey => RestoreMethod::Passkey,
                KeyKind::HardwareKey => RestoreMethod::HardwareKey,
            },
            missing: Some(fingerprint),
            kept: Some(kept),
            ..Self::new()
        }
    }

    /// The heading of the step.
    pub fn title(&self) -> &'static str {
        match (&self.missing, self.kept) {
            (None, _) => msg::restore_title(),
            (Some(_), None) => msg::restore_title_phrase(),
            (Some(_), Some(KeyKind::Passkey)) => msg::restore_title_passkey(),
            (Some(_), Some(KeyKind::HardwareKey)) => msg::restore_title_hardware(),
        }
    }

    /// The line under the heading.
    pub fn line(&self) -> &'static str {
        match (&self.missing, self.kept) {
            (None, _) => msg::restore_line(),
            (Some(_), None) => msg::restore_line_phrase(),
            (Some(_), Some(KeyKind::Passkey)) => msg::restore_line_passkey(),
            (Some(_), Some(KeyKind::HardwareKey)) => msg::restore_line_hardware(),
        }
    }

    /// The ways the step offers. The key on record is brought back by what
    /// keeps it, and by nothing else.
    pub const fn methods(&self) -> &'static [RestoreMethod] {
        match (&self.missing, self.kept) {
            (None, _) => &RestoreMethod::ALL,
            (Some(_), None) => &[RestoreMethod::Phrase],
            // The key of a passkey has a recovery phrase too.
            (Some(_), Some(KeyKind::Passkey)) => &[RestoreMethod::Passkey, RestoreMethod::Phrase],
            // A hardware key has none on record.
            (Some(_), Some(KeyKind::HardwareKey)) => &[RestoreMethod::HardwareKey],
        }
    }

    /// The label of the button that goes on.
    pub fn accept(&self) -> &'static str {
        let asks_a_key = matches!(
            self.method,
            RestoreMethod::Passkey | RestoreMethod::HardwareKey
        );
        if self.missing.is_some() && asks_a_key {
            msg::restore_unlock()
        } else if self.missing.is_none() && self.found().is_some() {
            msg::restore_this_key()
        } else {
            msg::restore_accept()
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

    /// Whether the words in the boxes were sent and are not answered yet.
    pub fn is_asking(&self) -> bool {
        self.asking
            .as_ref()
            .is_some_and(|asked| *asked == self.words())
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
        msg::restore_progress(finished, PHRASE_WORDS)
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

    pub fn label(self) -> &'static str {
        match self {
            Self::Passkey => msg::restore_with_passkey(),
            Self::Phrase => msg::restore_with_phrase(),
            Self::KeyFile => msg::restore_with_key_file(),
            Self::HardwareKey => msg::restore_with_hardware_key(),
        }
    }

    pub fn hint(self) -> &'static str {
        match self {
            Self::Passkey => msg::restore_with_passkey_hint(),
            Self::Phrase => msg::restore_with_phrase_hint(),
            Self::KeyFile => msg::restore_with_key_file_hint(),
            Self::HardwareKey if ON_A_MAC => msg::restore_with_hardware_key_hint_mac(),
            Self::HardwareKey => msg::restore_with_hardware_key_hint(),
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

/// "Save your recovery phrase", right after a key was made on this device
/// or in a passkey.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BackupPhrase {
    /// The words, in order.
    pub words: Secret<Vec<String>>,
    /// The user says they wrote them down.
    pub written: bool,
    /// The key is in a passkey, which brings the identity to the user's
    /// other devices: the words are for when the passkey is lost.
    pub in_passkey: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn restore(phrase: &str) -> RestoreIdentity {
        RestoreIdentity {
            phrase: phrase.to_owned().into(),
            ..RestoreIdentity::new()
        }
    }

    #[test]
    fn a_key_found_for_a_phrase_holds_only_while_its_words_stay() {
        let mut step = restore("a b c d e f g h i j k l");
        assert_eq!(step.found(), None);
        step.checked = Some(CheckedPhrase {
            words: step.words().into(),
            fingerprint: "71:08:BB:6E:20:91:4F:3A".to_owned(),
        });
        assert_eq!(step.found(), Some("71:08:BB:6E:20:91:4F:3A"));
        // Spaces and case are not words.
        step.phrase = " A b c d e f g h i j k l ".to_owned().into();
        assert_eq!(step.found(), Some("71:08:BB:6E:20:91:4F:3A"));
        // Two words swapped are another phrase.
        step.phrase = "b a c d e f g h i j k l".to_owned().into();
        assert_eq!(step.found(), None);
    }

    #[test]
    fn the_step_offers_what_keeps_the_key_on_record() {
        let new = RestoreIdentity::new();
        assert_eq!(new.title(), "Restore your identity");
        assert_eq!(new.methods(), RestoreMethod::ALL);
        assert_eq!(new.accept(), "Restore");

        let missing = RestoreIdentity::missing("71:08".to_owned());
        assert_eq!(missing.title(), "Enter your recovery phrase");
        assert_eq!(missing.methods(), [RestoreMethod::Phrase]);
        assert_eq!(missing.method, RestoreMethod::Phrase);
        assert_eq!(missing.accept(), "Restore");

        let mut passkey = RestoreIdentity::locked("71:08".to_owned(), KeyKind::Passkey);
        assert_eq!(passkey.title(), "Unlock with your passkey");
        assert_eq!(
            passkey.methods(),
            [RestoreMethod::Passkey, RestoreMethod::Phrase]
        );
        assert_eq!(passkey.method, RestoreMethod::Passkey);
        assert_eq!(passkey.accept(), "Unlock");
        // Its phrase is the other way in.
        passkey.method = RestoreMethod::Phrase;
        assert_eq!(passkey.accept(), "Restore");

        let hardware = RestoreIdentity::locked("71:08".to_owned(), KeyKind::HardwareKey);
        assert_eq!(hardware.title(), "Unlock with your hardware key");
        assert_eq!(hardware.methods(), [RestoreMethod::HardwareKey]);
        assert_eq!(hardware.method, RestoreMethod::HardwareKey);
        assert_eq!(hardware.accept(), "Unlock");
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
