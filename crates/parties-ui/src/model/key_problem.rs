//! What went wrong with a passkey or a security key: its words, what to try,
//! and the way around it.

use super::{KeyKind, KeyTask};
use crate::msg;

/// What went wrong with a key: the fault, the kind of key that was asked,
/// and what it was asked for, which is what "Try again" does again.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct KeyProblem {
    pub fault: KeyFault,
    pub kind: KeyKind,
    pub task: KeyTask,
    pub asker: KeyAsker,
}

/// Who spoke with the user while the key was asked. It decides the words:
/// what Windows showed is no advice where Windows showed nothing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeyAsker {
    /// A dialog of the system.
    System,
    /// This window, step by step.
    Window,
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

    /// A problem after a dialog of the system.
    pub const fn new(fault: KeyFault, kind: KeyKind, task: KeyTask) -> Self {
        Self {
            fault,
            kind,
            task,
            asker: KeyAsker::System,
        }
    }

    /// The same problem, in the words of `asker`.
    #[must_use]
    pub const fn asked_by(self, asker: KeyAsker) -> Self {
        Self { asker, ..self }
    }

    /// The fault of a key this window asked itself.
    const fn own_fault(self) -> Option<KeyFault> {
        match self.asker {
            KeyAsker::Window => Some(self.fault),
            KeyAsker::System => None,
        }
    }

    const fn passkey(self) -> bool {
        matches!(self.kind, KeyKind::Passkey)
    }

    pub fn title(self) -> &'static str {
        match self.own_fault() {
            Some(KeyFault::Failed { .. }) => return msg::key_fault_failed_own(),
            Some(KeyFault::TooOld { .. }) => return msg::key_fault_unsupported_hardware(),
            _ => {}
        }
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
        match self.own_fault() {
            Some(KeyFault::Timeout) => return msg::key_fault_timeout_line_own().to_owned(),
            Some(KeyFault::Unsupported | KeyFault::TooOld { .. }) => {
                return msg::key_fault_unsupported_line_own().to_owned();
            }
            Some(KeyFault::NoAuthenticator) => return msg::key_plug_in_line().to_owned(),
            _ => {}
        }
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

    /// What to try after this window asked the key itself, where that is
    /// something else than after a dialog of the system.
    fn own_advice(self) -> Option<[&'static str; 3]> {
        Some(match self.own_fault()? {
            KeyFault::Timeout => [
                msg::key_try_touch_blinking(),
                msg::key_try_no_light(),
                msg::key_try_unchanged(),
            ],
            KeyFault::PinBlocked => match self.task {
                KeyTask::Create | KeyTask::Add => [
                    msg::key_try_maker_resets(),
                    msg::key_try_reset_erases_all(),
                    msg::key_try_unchanged(),
                ],
                KeyTask::Restore | KeyTask::Unlock | KeyTask::Reveal => [
                    msg::key_try_maker_resets(),
                    msg::key_try_reset_erases_key(),
                    msg::key_try_spare(),
                ],
            },
            KeyFault::NoAuthenticator => [
                msg::key_try_usb(),
                msg::key_try_plug_directly(),
                msg::key_try_other_apps(),
            ],
            KeyFault::Unavailable => [
                msg::key_try_other_apps(),
                msg::key_try_then_again(),
                msg::key_try_unchanged(),
            ],
            KeyFault::TooOld { .. } => [
                msg::key_try_must_check_pin(),
                msg::key_try_fido2_with_pin(),
                msg::key_try_not_u2f(),
            ],
            _ => return None,
        })
    }

    /// The label of the button that goes on: the same thing once more, or
    /// with a key that is locked, the same with another one.
    pub fn again(self) -> &'static str {
        match self.own_fault() {
            Some(KeyFault::PinBlocked) => msg::key_use_another(),
            _ => msg::common_try_again(),
        }
    }

    /// What to try, one line each.
    pub fn advice(self) -> [&'static str; 3] {
        if let Some(own) = self.own_advice() {
            return own;
        }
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
    use crate::model::KeyWait;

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
                    for asker in [KeyAsker::System, KeyAsker::Window] {
                        let problem = KeyProblem::new(fault, kind, task).asked_by(asker);
                        assert!(problem.title().len() <= 40, "{}", problem.title());
                        assert!(problem.line().len() <= 58, "{}", problem.line());
                        for advice in problem.advice() {
                            assert!(advice.len() <= 54, "{advice}");
                        }
                        assert!(problem.way_around().len() <= 27);
                        assert!(problem.again().len() <= 16);
                    }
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

    /// Where this window asks the key there is no dialog of Windows: none
    /// of its words, of any task, names it. A dialog of Windows is named.
    #[test]
    fn a_key_this_window_asked_has_no_words_of_windows() {
        let said = |problem: KeyProblem| {
            let mut said = vec![problem.title().to_owned(), problem.line()];
            said.extend(problem.advice().map(str::to_owned));
            said.extend([problem.again().to_owned(), problem.way_around().to_owned()]);
            said.join("\n")
        };
        for fault in FAULTS {
            for task in TASKS {
                let problem = KeyProblem::new(fault, KeyKind::HardwareKey, task);
                let own = said(problem.asked_by(KeyAsker::Window));
                assert!(!own.contains("Windows"), "{fault:?} {task:?}: {own}");
                assert!(!own.contains("NFC"), "{own}");
            }
        }
        let timeout = KeyProblem::new(KeyFault::Timeout, KeyKind::HardwareKey, KeyTask::Add);
        assert!(said(timeout).contains("Nothing answered before Windows gave up."));
    }

    #[test]
    fn a_key_this_window_asked_says_what_to_do_with_it() {
        let own = |fault, task| {
            KeyProblem::new(fault, KeyKind::HardwareKey, task).asked_by(KeyAsker::Window)
        };
        let timeout = own(KeyFault::Timeout, KeyTask::Unlock);
        assert_eq!(timeout.title(), "The request ran out of time");
        assert_eq!(timeout.line(), "The key was not touched in time.");
        assert_eq!(
            timeout.advice(),
            [
                "Touch the key when its light blinks.",
                "No light? Take it out and put it in again.",
                "Nothing was changed.",
            ]
        );
        let unsupported = own(KeyFault::Unsupported, KeyTask::Add);
        assert_eq!(unsupported.title(), "This security key cannot be used");
        assert_eq!(unsupported.line(), "It cannot do what Parties needs.");
        assert_eq!(
            own(KeyFault::Failed { code: 1 }, KeyTask::Add).title(),
            "The security key did not finish"
        );

        let locked = own(KeyFault::PinBlocked, KeyTask::Unlock);
        assert_eq!(locked.title(), "The security key is locked");
        assert_eq!(
            locked.line(),
            "Too many wrong PINs. It takes no more tries."
        );
        assert_eq!(
            locked.advice(),
            [
                "Only the program of its maker can reset it.",
                "A reset erases your key for Parties from it.",
                "A spare key or a linked device still signs you in.",
            ]
        );
        assert_eq!(
            (locked.way_around(), locked.again()),
            ("Close", "Use another key")
        );
        for task in [KeyTask::Create, KeyTask::Add] {
            assert_eq!(
                own(KeyFault::PinBlocked, task).advice()[1..],
                [
                    "A reset erases everything that is on it.",
                    "Nothing was changed."
                ]
            );
        }
        assert_eq!(timeout.again(), "Try again");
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
