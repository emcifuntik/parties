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
                "Creating your passkey",
                "Windows asks twice: to make it, then to use it.",
                "Choose Windows Hello, your password manager or a phone.",
            ),
            (KeyKind::Passkey, KeyTask::Add) => (
                "Adding a passkey",
                "Windows asks twice: to make it, then to use it.",
                "It becomes one more key of your identity.",
            ),
            (KeyKind::Passkey, KeyTask::Restore) => (
                "Restore from your passkey",
                "Windows is asking for the passkey of your identity.",
                "Choose where you kept it.",
            ),
            (KeyKind::Passkey, KeyTask::Unlock) => (
                "Unlock with your passkey",
                "Windows is asking for the passkey of your identity.",
                "Needed once on this PC.",
            ),
            (KeyKind::HardwareKey, KeyTask::Create) => (
                "Touch your security key",
                "Windows asks twice: to set it up, then to use it.",
                "Plug it in. Windows asks for its PIN.",
            ),
            (KeyKind::HardwareKey, KeyTask::Add) => (
                "Touch your security key",
                "Windows asks twice: to set it up, then to use it.",
                "It becomes one more key of your identity.",
            ),
            (KeyKind::HardwareKey, KeyTask::Restore) => (
                "Touch your security key",
                "Windows is asking for the key that holds your identity.",
                "Plug it in. Windows asks for its PIN.",
            ),
            (KeyKind::HardwareKey, KeyTask::Unlock) => (
                "Touch your security key",
                "Windows is asking for your key and its PIN.",
                "Needed each time Parties starts.",
            ),
            (KeyKind::Passkey, KeyTask::Reveal) => (
                "Show your recovery phrase",
                "Windows is asking for the passkey of your identity.",
                "The words show once it has answered.",
            ),
            (KeyKind::HardwareKey, KeyTask::Reveal) => (
                "Touch your security key",
                "Windows is asking for your key and its PIN.",
                "The words show once it has answered.",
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

    pub const fn title(self) -> &'static str {
        match (self.fault, self.passkey()) {
            (KeyFault::Unavailable, true) => "Passkeys are not available here",
            (KeyFault::Unavailable, false) => "Hardware keys are not available here",
            (KeyFault::TooOld { .. }, _) => "Windows needs an update for this",
            (KeyFault::NoPrf, true) => "This passkey cannot hold your key",
            (KeyFault::NoPrf, false) => "This security key cannot hold your key",
            (KeyFault::Unsupported, true) => "This passkey cannot be used",
            (KeyFault::Unsupported, false) => "This security key cannot be used",
            (KeyFault::NoAuthenticator, true) => "Nothing answered for the passkey",
            (KeyFault::NoAuthenticator, false) => "No security key found",
            (KeyFault::NoCredential, true) => "No passkey of Parties found",
            (KeyFault::NoCredential, false) => "No identity on this security key",
            (KeyFault::WrongKey, _) => "That is another identity",
            (KeyFault::AlreadyAdded, _) => "Already one of your keys",
            (KeyFault::Full, _) => "The security key is full",
            (KeyFault::Timeout, _) => "The request ran out of time",
            (KeyFault::PinInvalid, _) => "Wrong PIN",
            (KeyFault::PinBlocked, _) => "The security key is locked",
            (KeyFault::Failed { .. }, _) => "Windows could not finish",
        }
    }

    pub fn line(self) -> String {
        let line = match (self.fault, self.passkey()) {
            (KeyFault::Unavailable, _) => "The system gave the app no way to ask for one.",
            (KeyFault::TooOld { version }, _) => {
                return format!(
                    "It has version {version} of the passkey interface, {KEY_INTERFACE_NEEDED} is needed."
                );
            }
            (KeyFault::NoPrf, true) => "Its provider does not support the PRF extension yet.",
            (KeyFault::NoPrf, false) => "It does not support the hmac-secret extension.",
            (KeyFault::Unsupported, _) => "Windows says it does not support what was asked.",
            (KeyFault::NoAuthenticator, true) => {
                "No provider, phone or security key took the request."
            }
            (KeyFault::NoAuthenticator, false) => {
                "Plug it in or hold it to the reader, then try again."
            }
            (KeyFault::NoCredential, true) => "What answered has no passkey of this app.",
            (KeyFault::NoCredential, false) => "It has no passkey of this app on it.",
            (KeyFault::WrongKey, _) => "It gave a key that is not the key of this identity.",
            (KeyFault::AlreadyAdded, true) => {
                "This provider already has a passkey of this identity."
            }
            (KeyFault::AlreadyAdded, false) => "This security key is already one of your keys.",
            (KeyFault::Full, _) => "It has no room for another passkey.",
            (KeyFault::Timeout, _) => "Nothing answered before Windows gave up.",
            (KeyFault::PinInvalid, _) => "The security key refused the PIN.",
            (KeyFault::PinBlocked, _) => "Too many wrong PINs. It takes no more tries.",
            (KeyFault::Failed { code }, _) => {
                return format!("It reported error 0x{code:08X}.");
            }
        };
        line.to_owned()
    }

    /// What to try, one line each.
    pub const fn advice(self) -> [&'static str; 3] {
        match (self.fault, self.passkey()) {
            (KeyFault::Unavailable, _) => [
                "Passkeys and security keys need the Windows app.",
                "You can keep the key on this device instead.",
                "A recovery phrase backs it up.",
            ],
            (KeyFault::TooOld { .. }, _) => [
                "Install the latest updates of Windows.",
                "Then try again.",
                "Until then you can keep the key on this device.",
            ],
            (KeyFault::NoPrf, true) => [
                "The passkey named Parties is of no use: delete it.",
                "Try Windows Hello, another manager or your phone.",
                "Or keep the key on this device or a hardware key.",
            ],
            (KeyFault::NoPrf, false) => [
                "It needs FIDO2. A U2F-only key cannot do this.",
                "A YubiKey 5 or another current key works.",
                "The passkey named Parties on it is of no use.",
            ],
            (KeyFault::Unsupported, true) => [
                "It must keep a passkey and check that it is you.",
                "Try Windows Hello, another manager or your phone.",
                "Or keep the key on this device.",
            ],
            (KeyFault::Unsupported, false) => [
                "It must keep a passkey and check a PIN or a finger.",
                "A FIDO2 key with a PIN does both.",
                "A U2F-only key cannot do this.",
            ],
            (KeyFault::NoAuthenticator, true) => [
                "Windows Hello: set up a PIN, a face or a fingerprint.",
                "Password manager: turn it on in Settings, Passkeys.",
                "Phone: turn Bluetooth on, here and on the phone.",
            ],
            (KeyFault::NoAuthenticator, false) => [
                "USB: push the key in until its light comes on.",
                "NFC: hold the key flat against the reader.",
                "Close other apps that may be using the key.",
            ],
            (KeyFault::NoCredential, true) => [
                "Choose the provider or the phone you made it with.",
                "A passkey of another app does not work here.",
                "Your recovery phrase brings the same identity back.",
            ],
            (KeyFault::NoCredential, false) => [
                "Use the key you made the identity with.",
                "A key that was reset has lost it.",
                "A spare key or a linked device still signs you in.",
            ],
            (KeyFault::WrongKey, true) => [
                "Choose the passkey you made this identity with.",
                "Nothing was changed on this device.",
                "Your recovery phrase brings the right key back.",
            ],
            (KeyFault::WrongKey, false) => [
                "Use the security key you made this identity with.",
                "Nothing was changed on this device.",
                "To start over, use another identity.",
            ],
            (KeyFault::AlreadyAdded, _) => [
                "It is in the list of your keys.",
                "For a spare, choose another provider or key.",
                "Nothing was changed.",
            ],
            (KeyFault::Full, _) => [
                "Remove a passkey you no longer need from it.",
                "The app of the key's maker lists them.",
                "Or use another key.",
            ],
            (KeyFault::Timeout, _) => [
                "Try again and answer the dialog of Windows.",
                "Touch the key when its light blinks.",
                "Nothing was changed.",
            ],
            (KeyFault::PinInvalid, _) => [
                "Try again with the PIN of this key.",
                "A key locks itself after too many wrong PINs.",
                "Nothing was changed.",
            ],
            (KeyFault::PinBlocked, _) => [
                "Unplug the key, plug it in and try once more.",
                "After 8 wrong PINs in a row it has to be reset.",
                "A reset erases every passkey on it.",
            ],
            (KeyFault::Failed { .. }, _) => [
                "Try again.",
                "The log of the app has the details.",
                "Nothing was changed.",
            ],
        }
    }

    /// The way around the problem, on the button next to "Try again".
    pub const fn way_around(self) -> &'static str {
        match (self.task, self.passkey()) {
            (KeyTask::Create, _) => "Keep it on this device",
            (KeyTask::Restore, _) | (KeyTask::Unlock, true) => "Use recovery phrase instead",
            (KeyTask::Unlock, false) | (KeyTask::Add | KeyTask::Reveal, _) => "Close",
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
