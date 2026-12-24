//! The small dialogs around keys: a passkey being made or asked for, a
//! hardware key being added, touched or unlocked, and what went wrong.

use super::{KeyKind, Secret};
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
    Problem(KeyProblem),
    /// "Your recovery phrase": the words, in order, for as long as the
    /// dialog is open and no longer.
    RecoveryPhrase(Secret<Vec<String>>),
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
            Self::Pin(pin) => pin.pin = text.into(),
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
    /// "Needed once on this computer", "Signing in to Night Shift".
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

/// The PIN of a hardware key, which the key itself checks.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KeyPin {
    /// The party that asks for the PIN as well as a touch.
    pub party: String,
    /// What is typed. It never leaves the dialog but for the key.
    pub pin: Secret<String>,
    /// The PIN is shown as typed.
    pub shown: bool,
    /// How many wrong tries the key still allows.
    pub attempts_left: u32,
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
            title: title.to_owned(),
            line: line.to_owned(),
            note: note.to_owned(),
            another_key: false,
        }
    }
}

/// What went wrong with a key: the fault, the kind of key that was asked,
/// and what it was asked for, which is what "Try again" does again.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct KeyProblem {
    pub fault: KeyFault,
    pub kind: KeyKind,
    pub task: KeyTask,
}

/// Why a passkey or a hardware key did not give a key. Each is said in
/// its own words, and only when it is what happened.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum KeyFault {
    /// This build has no way to ask the system for a passkey or a security
    /// key.
    Unavailable,
    /// The system's interface is older than reading a key from a
    /// credential needs; `version` is the one it has.
    TooOld { version: u32 },
    /// The credential exists and cannot give a secret: the provider has no
    /// PRF extension, the security key no `hmac-secret`.
    NoPrf,
    /// What answered cannot do what was asked of it at all: keep a
    /// passkey, or check who uses it.
    Unsupported,
    /// Nothing that could answer was found.
    NoAuthenticator,
    /// What answered has no credential of this application.
    NoCredential,
    /// The key it gave is not the key of the identity on record.
    WrongKey,
    /// It already holds a key of this identity.
    AlreadyAdded,
    /// It has no room for another credential.
    Full,
    /// The system gave up waiting.
    Timeout,
    /// The security key refused the PIN.
    PinInvalid,
    /// The security key takes no more PINs.
    PinBlocked,
    /// The system reported something this version has no words for.
    Failed { code: u32 },
}

/// The oldest version of the system's interface that can read a key from
/// a credential, as [`KeyFault::TooOld`] names it.
pub const KEY_INTERFACE_NEEDED: u32 = 4;

impl KeyProblem {
    /// The passkey that cannot give a key, at the first run.
    pub const PASSKEY_UNSUPPORTED: Self =
        Self::new(KeyFault::NoPrf, KeyKind::Passkey, KeyTask::Create);
    /// No security key answered while one was being added.
    pub const NO_HARDWARE_KEY: Self = Self::new(
        KeyFault::NoAuthenticator,
        KeyKind::HardwareKey,
        KeyTask::Add,
    );

    pub const fn new(fault: KeyFault, kind: KeyKind, task: KeyTask) -> Self {
        Self { fault, kind, task }
    }

    const fn passkey(self) -> bool {
        matches!(self.kind, KeyKind::Passkey)
    }

    pub fn title(self) -> &'static str {
        match (self.fault, self.passkey()) {
            (KeyFault::Unavailable, true) => msg::key_fault_no_passkeys(),
            (KeyFault::Unavailable, false) => msg::key_fault_no_hardware_keys(),
            (KeyFault::TooOld { .. }, _) => msg::key_fault_too_old(),
            (KeyFault::NoPrf, true) => msg::key_fault_no_prf_passkey(),
            (KeyFault::NoPrf, false) => msg::key_fault_no_prf_hardware(),
            (KeyFault::Unsupported, true) => msg::key_fault_unsupported_passkey(),
            (KeyFault::Unsupported, false) => msg::key_fault_unsupported_hardware(),
            (KeyFault::NoAuthenticator, true) => msg::key_fault_silent_passkey(),
            (KeyFault::NoAuthenticator, false) => msg::key_fault_silent_hardware(),
            (KeyFault::NoCredential, true) => msg::key_fault_none_passkey(),
            (KeyFault::NoCredential, false) => msg::key_fault_none_hardware(),
            (KeyFault::WrongKey, _) => msg::key_fault_wrong_key(),
            (KeyFault::AlreadyAdded, _) => msg::key_fault_already_added(),
            (KeyFault::Full, _) => msg::key_fault_full(),
            (KeyFault::Timeout, _) => msg::key_fault_timeout(),
            (KeyFault::PinInvalid, _) => msg::key_fault_pin_wrong(),
            (KeyFault::PinBlocked, _) => msg::key_fault_pin_locked(),
            (KeyFault::Failed { .. }, _) => msg::key_fault_failed(),
        }
    }

    pub fn line(self) -> String {
        let line = match (self.fault, self.passkey()) {
            (KeyFault::Unavailable, _) => msg::key_fault_no_way_line(),
            (KeyFault::TooOld { version }, _) => {
                return msg::key_fault_too_old_line(version, KEY_INTERFACE_NEEDED);
            }
            (KeyFault::NoPrf, true) => msg::key_fault_no_prf_passkey_line(),
            (KeyFault::NoPrf, false) => msg::key_fault_no_prf_hardware_line(),
            (KeyFault::Unsupported, _) => msg::key_fault_unsupported_line(),
            (KeyFault::NoAuthenticator, true) => msg::key_fault_silent_passkey_line(),
            (KeyFault::NoAuthenticator, false) => msg::key_fault_silent_hardware_line(),
            (KeyFault::NoCredential, true) => msg::key_fault_none_passkey_line(),
            (KeyFault::NoCredential, false) => msg::key_fault_none_hardware_line(),
            (KeyFault::WrongKey, _) => msg::key_fault_wrong_key_line(),
            (KeyFault::AlreadyAdded, true) => msg::key_fault_already_added_passkey_line(),
            (KeyFault::AlreadyAdded, false) => msg::key_fault_already_added_hardware_line(),
            (KeyFault::Full, _) => msg::key_fault_full_line(),
            (KeyFault::Timeout, _) => msg::key_fault_timeout_line(),
            (KeyFault::PinInvalid, _) => msg::key_fault_pin_wrong_line(),
            (KeyFault::PinBlocked, _) => msg::key_fault_pin_locked_line(),
            (KeyFault::Failed { code }, _) => {
                return msg::key_fault_failed_line(&format!("0x{code:08X}"));
            }
        };
        line.to_owned()
    }

    /// What to try, one line each.
    pub fn advice(self) -> [&'static str; 3] {
        match (self.fault, self.passkey()) {
            (KeyFault::Unavailable, _) => [
                msg::key_try_windows_app(),
                msg::key_try_this_device(),
                msg::key_try_phrase(),
            ],
            (KeyFault::TooOld { .. }, _) => [
                msg::key_try_update(),
                msg::key_try_then_again(),
                msg::key_try_until_then(),
            ],
            (KeyFault::NoPrf, true) => [
                msg::key_try_delete_passkey(),
                msg::key_try_another_provider(),
                msg::key_try_device_or_hardware(),
            ],
            (KeyFault::NoPrf, false) => [
                msg::key_try_fido2(),
                msg::key_try_yubikey(),
                msg::key_try_passkey_of_no_use(),
            ],
            (KeyFault::Unsupported, true) => [
                msg::key_try_must_check_you(),
                msg::key_try_another_provider(),
                msg::key_try_or_this_device(),
            ],
            (KeyFault::Unsupported, false) => [
                msg::key_try_must_check_pin(),
                msg::key_try_fido2_with_pin(),
                msg::key_try_not_u2f(),
            ],
            (KeyFault::NoAuthenticator, true) => [
                msg::key_try_windows_hello(),
                msg::key_try_manager(),
                msg::key_try_phone(),
            ],
            (KeyFault::NoAuthenticator, false) => [
                msg::key_try_usb(),
                msg::key_try_nfc(),
                msg::key_try_other_apps(),
            ],
            (KeyFault::NoCredential, true) => [
                msg::key_try_provider_made_with(),
                msg::key_try_not_another_app(),
                msg::key_try_phrase_same_identity(),
            ],
            (KeyFault::NoCredential, false) => [
                msg::key_try_key_made_with(),
                msg::key_try_reset_lost(),
                msg::key_try_spare(),
            ],
            (KeyFault::WrongKey, true) => [
                msg::key_try_passkey_made_with(),
                msg::key_try_device_unchanged(),
                msg::key_try_phrase_right_key(),
            ],
            (KeyFault::WrongKey, false) => [
                msg::key_try_hardware_made_with(),
                msg::key_try_device_unchanged(),
                msg::key_try_start_over(),
            ],
            (KeyFault::AlreadyAdded, _) => [
                msg::key_try_in_your_list(),
                msg::key_try_for_a_spare(),
                msg::key_try_unchanged(),
            ],
            (KeyFault::Full, _) => [
                msg::key_try_remove_one(),
                msg::key_try_maker_app(),
                msg::key_try_another_key(),
            ],
            (KeyFault::Timeout, _) => [
                msg::key_try_answer_dialog(),
                msg::key_try_touch_blinking(),
                msg::key_try_unchanged(),
            ],
            (KeyFault::PinInvalid, _) => [
                msg::key_try_pin_again(),
                msg::key_try_locks_itself(),
                msg::key_try_unchanged(),
            ],
            (KeyFault::PinBlocked, _) => [
                msg::key_try_unplug(),
                msg::key_try_reset_after(),
                msg::key_try_reset_erases(),
            ],
            (KeyFault::Failed { .. }, _) => [
                msg::key_try_again(),
                msg::key_try_log(),
                msg::key_try_unchanged(),
            ],
        }
    }

    /// The way around the problem, on the button next to "Try again".
    pub fn way_around(self) -> &'static str {
        match (self.task, self.passkey()) {
            (KeyTask::Create, _) => msg::key_around_device(),
            (KeyTask::Restore, _) | (KeyTask::Unlock, true) => msg::key_around_phrase(),
            (KeyTask::Unlock, false) | (KeyTask::Add | KeyTask::Reveal, _) => msg::common_close(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FAULTS: [KeyFault; 13] = [
        KeyFault::Unavailable,
        KeyFault::TooOld { version: 3 },
        KeyFault::NoPrf,
        KeyFault::Unsupported,
        KeyFault::NoAuthenticator,
        KeyFault::NoCredential,
        KeyFault::WrongKey,
        KeyFault::AlreadyAdded,
        KeyFault::Full,
        KeyFault::Timeout,
        KeyFault::PinInvalid,
        KeyFault::PinBlocked,
        KeyFault::Failed { code: 0x8009_0027 },
    ];
    const KINDS: [KeyKind; 2] = [KeyKind::Passkey, KeyKind::HardwareKey];
    const TASKS: [KeyTask; 5] = [
        KeyTask::Create,
        KeyTask::Restore,
        KeyTask::Unlock,
        KeyTask::Add,
        KeyTask::Reveal,
    ];

    /// The dialog has one line for each text, at a fixed width: a text
    /// that is longer than these would be cut.
    #[test]
    fn every_text_fits_its_line() {
        for fault in FAULTS {
            for kind in KINDS {
                for task in TASKS {
                    let problem = KeyProblem::new(fault, kind, task);
                    assert!(problem.title().len() <= 40, "{}", problem.title());
                    assert!(problem.line().len() <= 58, "{}", problem.line());
                    for advice in problem.advice() {
                        assert!(advice.len() <= 54, "{advice}");
                    }
                    assert!(problem.way_around().len() <= 27);
                    let wait = KeyWait::of(kind, task);
                    assert!(wait.title.len() <= 40, "{}", wait.title);
                    assert!(wait.line.len() <= 58, "{}", wait.line);
                    assert!(wait.note.len() <= 60, "{}", wait.note);
                }
            }
        }
    }

    /// No two faults say the same thing about the same kind of key.
    #[test]
    fn every_fault_has_its_own_words() {
        for kind in KINDS {
            let mut said = std::collections::BTreeSet::new();
            for fault in FAULTS {
                let problem = KeyProblem::new(fault, kind, KeyTask::Create);
                assert!(
                    said.insert((problem.title(), problem.line())),
                    "{fault:?} says what another fault says"
                );
            }
        }
    }

    /// "No security key found" is what is said when none answered, and
    /// for nothing else.
    #[test]
    fn no_security_key_found_means_that_none_answered() {
        for fault in FAULTS {
            for kind in KINDS {
                let title = KeyProblem::new(fault, kind, KeyTask::Create).title();
                assert_eq!(
                    title == "No security key found",
                    fault == KeyFault::NoAuthenticator && kind == KeyKind::HardwareKey,
                    "{fault:?} {kind:?}"
                );
            }
        }
    }

    #[test]
    fn a_failure_without_words_shows_its_code() {
        let problem = KeyProblem::new(
            KeyFault::Failed { code: 0x8009_0027 },
            KeyKind::Passkey,
            KeyTask::Add,
        );
        assert_eq!(problem.line(), "It reported error 0x80090027.");
        let old = KeyProblem::new(
            KeyFault::TooOld { version: 3 },
            KeyKind::Passkey,
            KeyTask::Add,
        );
        assert_eq!(
            old.line(),
            "It has version 3 of the passkey interface, 4 is needed."
        );
    }

    #[test]
    fn the_way_around_is_where_the_task_can_go_instead() {
        let way = |kind, task| KeyProblem::new(KeyFault::Timeout, kind, task).way_around();
        for kind in KINDS {
            assert_eq!(way(kind, KeyTask::Create), "Keep it on this device");
            assert_eq!(way(kind, KeyTask::Restore), "Use recovery phrase instead");
            assert_eq!(way(kind, KeyTask::Add), "Close");
        }
        assert_eq!(
            way(KeyKind::Passkey, KeyTask::Unlock),
            "Use recovery phrase instead"
        );
        // A hardware key has no phrase on record.
        assert_eq!(way(KeyKind::HardwareKey, KeyTask::Unlock), "Close");
    }
}
