//! What a passkey or a hardware key did, or did not do.

use super::super::super::authenticator::KeyFailure;
use super::super::super::effect::{KeyOutcome, KeyRequestId};
use super::super::super::source::Sources;
use super::super::super::text;
use super::super::super::view::{UnderWay, ViewState};
use crate::model::{
    BackupPhrase, HardwareKeyName, KeyDialog, KeyFault, KeyKind, KeyProblem, Onboarding,
    PartyLinkLine, View,
};
use crate::msg;

/// Something came of `request`, or it is a step further. When it is not
/// the request under way it is over: the user ended it while this was on
/// its way, and what the window shows since is about something else.
pub(super) fn key_came(
    view: &mut ViewState,
    sources: &Sources,
    request: KeyRequestId,
    came: KeyOutcome,
    now_ms: i64,
) {
    if view.keys.request() != Some(request) {
        return;
    }
    if let KeyOutcome::Step(step) = came {
        view.key_step(step, now_ms);
        return;
    }
    let Some(over) = view.end_key_request() else {
        return;
    };
    match came {
        KeyOutcome::Step(_) => {}
        // A key in a passkey has a recovery phrase as a key on this device
        // has (doc 13, 7.2): the passkey just gave it, and it is written
        // down before the identity is used.
        KeyOutcome::Created { words: Some(words) } => {
            take_name(view, sources);
            view.onboarding = Some(Onboarding::Backup(BackupPhrase {
                words,
                written: false,
                in_passkey: true,
            }));
        }
        KeyOutcome::Created { words: None } | KeyOutcome::Restored => {
            identity_in_use(view, sources);
        }
        KeyOutcome::Added { key, links } => key_added(view, over.kind, key, links),
        KeyOutcome::Words(words) => view.key_dialog = Some(KeyDialog::RecoveryPhrase(words)),
        KeyOutcome::Failed(failure) => key_failed(view, over, failure, now_ms),
    }
}

/// The name of the account, as it was stored with the identity.
fn take_name(view: &mut ViewState, sources: &Sources) {
    view.display_name
        .clone_from(&sources.client.settings.account.display_name);
}

/// The identity of this device is there: the window opens on Home.
pub(super) fn identity_in_use(view: &mut ViewState, sources: &Sources) {
    take_name(view, sources);
    view.onboarding = None;
    view.view = View::Home;
}

/// A key was not of use: the dialog that says why, or a notice where there
/// is nothing to try.
fn key_failed(view: &mut ViewState, over: UnderWay, failure: KeyFailure, now_ms: i64) {
    let fault = match failure {
        KeyFailure::Asked(error) => match error.fault() {
            Some(fault) => fault,
            // The user closed the system's dialog.
            None => {
                view.failed(text::key_cancelled(over.task), now_ms);
                return;
            }
        },
        KeyFailure::WrongKey => KeyFault::WrongKey,
        KeyFailure::NotKept(text) => {
            view.failed(text, now_ms);
            return;
        }
    };
    let problem = KeyProblem::new(fault, over.kind, over.task).asked_by(view.keys.asker);
    view.key_dialog = Some(KeyDialog::Problem(problem));
}

/// One more key of the identity is stored.
fn key_added(view: &mut ViewState, kind: KeyKind, key: u32, links: Vec<PartyLinkLine>) {
    view.key_dialog = Some(match kind {
        KeyKind::Passkey => {
            view.keys.linking = Some(key);
            KeyDialog::PasskeyLinked(links)
        }
        // The key is stored under a name of its kind; its last step asks
        // for the user's own.
        KeyKind::HardwareKey => {
            view.key_named = Some(key);
            KeyDialog::NameHardwareKey(HardwareKeyName {
                name: String::new(),
            })
        }
    });
}

/// A party took a key that was added, or did not: "Passkey added" says so,
/// while it is open for that key.
pub(super) fn key_links(view: &mut ViewState, key: u32, links: Vec<PartyLinkLine>) {
    if view.keys.linking != Some(key) {
        return;
    }
    if let Some(KeyDialog::PasskeyLinked(shown)) = &mut view.key_dialog {
        *shown = links;
    }
}

/// A key is removed, or stays for a reason.
pub(super) fn key_removed(
    view: &mut ViewState,
    key: u32,
    removed: Result<(), String>,
    now_ms: i64,
) {
    view.keys.removing.retain(|removing| *removing != key);
    match removed {
        Ok(()) => view.done(msg::key_removed(), now_ms),
        Err(text) => view.failed(text, now_ms),
    }
}
