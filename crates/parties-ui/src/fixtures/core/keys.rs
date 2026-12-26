//! The keys of the fixture's identity. A fixture has no system to ask and
//! no key to touch: each dialog goes on at once, as if they had answered.

use super::super::{keys::hardware_key_wait, passkey_links};
use super::FixtureCore;
use crate::{
    commands::Command,
    model::{
        KeyDialog, KeyEntry, KeyKind, KeyPin, KeyProblem, KeyReply, PinAsked, ShellState, TypedPin,
    },
};

/// The PIN the fixture's hardware key refuses.
pub const WRONG_PIN: &str = "000000";

impl FixtureCore {
    /// [`FixtureCore::handle`], with what was in the fields for a PIN as
    /// the user went on.
    pub(crate) fn handle_with_pin(
        &mut self,
        state: &mut ShellState,
        command: Command,
        typed: Option<TypedPin>,
    ) {
        match typed {
            Some(typed) => answer_key(state, typed),
            None => self.handle(state, command),
        }
    }
}

/// Gives the key the PIN that was typed: it takes every one but
/// [`WRONG_PIN`].
fn answer_key(state: &mut ShellState, typed: TypedPin) {
    let Some(dialog) = &mut state.key_dialog else {
        return;
    };
    let Some(reply) = dialog.answer(typed) else {
        return;
    };
    state.key_dialog = match (&*dialog, reply) {
        (KeyDialog::Pin(pin), KeyReply::Pin(typed)) if typed.expose() == WRONG_PIN => {
            let left = pin.attempts_left.saturating_sub(1);
            Some(KeyDialog::Pin(KeyPin::new(
                PinAsked::Wrong,
                left,
                pin.opening.wrapping_add(1),
            )))
        }
        _ => None,
    };
}

fn add_key(state: &mut ShellState, kind: KeyKind, name: &str) {
    let id = state.keys.keys.iter().map(|key| key.id).max().unwrap_or(0) + 1;
    state.keys.keys.push(KeyEntry {
        id,
        kind,
        name: name.to_owned(),
        detail: "Added just now".to_owned(),
    });
}

/// Goes on from the dialog about a key, as the system and the key would
/// answer: a fixture has neither.
pub(super) fn key_dialog_accept(state: &mut ShellState) {
    let Some(dialog) = state.key_dialog.take() else {
        return;
    };
    state.key_dialog = match dialog {
        // The system or the key answers a wait, not a button; and without
        // a PIN there is nothing to give the key.
        stays @ (KeyDialog::Waiting(_)
        | KeyDialog::Replug(_)
        | KeyDialog::Pin(_)
        | KeyDialog::SetPin(_)) => Some(stays),
        KeyDialog::PasskeyIntro => {
            add_key(state, KeyKind::Passkey, "Passkey \u{b7} Windows Hello");
            Some(KeyDialog::PasskeyLinked(passkey_links()))
        }
        KeyDialog::PasskeyLinked(_) | KeyDialog::RecoveryPhrase(_) => None,
        KeyDialog::NameHardwareKey(name) => {
            let trimmed = name.name.trim().to_owned();
            if trimmed.is_empty() {
                Some(KeyDialog::NameHardwareKey(name))
            } else {
                add_key(state, KeyKind::HardwareKey, &trimmed);
                None
            }
        }
        // "Try again" starts over where the problem came up.
        KeyDialog::Problem(KeyProblem::PASSKEY_UNSUPPORTED) => Some(KeyDialog::PasskeyIntro),
        KeyDialog::Problem(KeyProblem::NO_HARDWARE_KEY) => {
            Some(KeyDialog::Waiting(hardware_key_wait()))
        }
        // The fixtures show those two problems only.
        KeyDialog::Problem(_) => None,
    };
}
