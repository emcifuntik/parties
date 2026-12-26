//! The steps of the first run that wait for the engine: a key that is made,
//! and one that is brought back.

use super::super::effect::Effect;
use super::super::view::ViewState;
use super::ask_key;
use crate::model::{
    CheckedPhrase, KeyHome, KeyKind, KeyTask, Onboarding, PHRASE_WORDS, RestoreMethod, Secret,
};
use crate::msg;

/// "Continue" of the first step.
pub(super) fn create(view: &mut ViewState, now_ms: i64) -> Vec<Effect> {
    let Some(Onboarding::Create(create)) = &mut view.onboarding else {
        return Vec::new();
    };
    let name = create.name.trim().to_owned();
    // One key at a time: a second press would make another one.
    if name.is_empty() || create.making {
        return Vec::new();
    }
    match create.home {
        KeyHome::Device => {
            create.making = true;
            vec![Effect::CreateIdentity { name }]
        }
        KeyHome::Passkey => ask_key(view, KeyKind::Passkey, KeyTask::Create, now_ms),
        KeyHome::HardwareKey => ask_key(view, KeyKind::HardwareKey, KeyTask::Create, now_ms),
    }
}

/// "Restore": what is typed is read as a key first, and stored once the user
/// said that the key is theirs.
pub(super) fn restore(view: &mut ViewState, now_ms: i64) -> Vec<Effect> {
    let Some(Onboarding::Restore(restore)) = &mut view.onboarding else {
        return Vec::new();
    };
    match restore.method {
        RestoreMethod::Phrase => {}
        // The system asks for the passkey or the hardware key: for the one
        // on record, or for whichever the user has.
        RestoreMethod::Passkey | RestoreMethod::HardwareKey => {
            let kind = if restore.method == RestoreMethod::Passkey {
                KeyKind::Passkey
            } else {
                KeyKind::HardwareKey
            };
            let task = if restore.missing.is_some() {
                KeyTask::Unlock
            } else {
                KeyTask::Restore
            };
            restore.error = None;
            return ask_key(view, kind, task, now_ms);
        }
        // A key file is chosen in a dialog of the shell: no source yet.
        RestoreMethod::KeyFile => return Vec::new(),
    }
    // A second press asks nothing about the same words.
    if restore.is_asking() {
        return Vec::new();
    }
    if restore.words().len() < PHRASE_WORDS {
        restore.error = Some(msg::phrase_word_count().to_owned());
        return Vec::new();
    }
    restore.error = None;
    restore.asking = Some(restore.words().into());
    let phrase = restore.phrase.clone();
    vec![if restore.missing.is_some() {
        // The key on record says which phrase is the right one: nothing
        // else is taken.
        Effect::RestoreSecret { phrase }
    } else if restore.found().is_some() {
        // The user saw the key of these words, and says it is theirs.
        Effect::RestoreIdentity { phrase }
    } else {
        Effect::CheckPhrase { phrase }
    }]
}

/// The key was not made or not brought back, for the reason `text`.
pub(super) fn failed(view: &mut ViewState, text: String, now_ms: i64) {
    match &mut view.onboarding {
        Some(Onboarding::Restore(restore)) => {
            restore.asking = None;
            restore.error = Some(text);
            return;
        }
        Some(Onboarding::Create(create)) => create.making = false,
        Some(Onboarding::Backup(_)) | None => {}
    }
    view.failed(text, now_ms);
}

/// `words` were read as the key with that fingerprint, or as none.
pub(super) fn phrase_checked(
    view: &mut ViewState,
    words: Secret<Vec<String>>,
    read: Result<String, String>,
) {
    let Some(Onboarding::Restore(restore)) = &mut view.onboarding else {
        return;
    };
    if restore.asking.as_ref() == Some(&words) {
        restore.asking = None;
    }
    match read {
        // The step shows the key and asks; a phrase edited in the meantime
        // is not the one that was read, and `found` says nothing for it.
        Ok(fingerprint) => restore.checked = Some(CheckedPhrase { words, fingerprint }),
        Err(text) => restore.error = Some(text),
    }
}
