//! What a passkey or a hardware key did, or did not do.

use super::super::super::authenticator::KeyFailure;
use super::super::super::text;
use super::super::super::view::ViewState;
use crate::model::{
    HardwareKeyName, KeyDialog, KeyFault, KeyKind, KeyProblem, KeyTask, PartyLinkLine,
};

/// A key was not of use: the dialog that says why, or a notice where there
/// is nothing to try.
pub(super) fn key_failed(
    view: &mut ViewState,
    kind: KeyKind,
    task: KeyTask,
    failure: KeyFailure,
    now_ms: i64,
) {
    view.end_key_request();
    let cancelled = core::mem::take(&mut view.key_cancelled);
    let fault = match failure {
        KeyFailure::Asked(error) => match error.fault() {
            Some(fault) => fault,
            // The user closed the system's dialog. When they closed the
            // window's own instead, they know.
            None => {
                if !cancelled {
                    view.failed(text::key_cancelled(task), now_ms);
                }
                return;
            }
        },
        KeyFailure::WrongKey => KeyFault::WrongKey,
        KeyFailure::NotKept(text) => {
            view.failed(text, now_ms);
            return;
        }
    };
    let problem = KeyProblem::new(fault, kind, task).asked_by(view.keys.asker);
    view.key_dialog = Some(KeyDialog::Problem(problem));
}

/// One more key of the identity was made.
pub(super) fn key_added(view: &mut ViewState, kind: KeyKind, key: u32, links: Vec<PartyLinkLine>) {
    view.end_key_request();
    view.key_cancelled = false;
    view.key_dialog = Some(match kind {
        KeyKind::Passkey => KeyDialog::PasskeyLinked(links),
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
