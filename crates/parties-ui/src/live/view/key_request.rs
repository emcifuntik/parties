//! The request to a passkey or a security key that is under way, as far as
//! the window knows it, and which of the two it can ask for at all.
//!
//! Where a dialog of the system asks the user, the window shows one wait
//! from the press to the answer. Where the window asks, the dialog follows
//! the key: each step it tells is another dialog, and time says something
//! too, when no key is seen.

use super::ViewState;
use crate::live::authenticator::Authenticator;
use crate::live::limits::{KEY_LOOKING, KEY_UNSEEN};
use crate::model::{KeyAsker, KeyDialog, KeyKind, KeyOffer, KeyStep, KeyTask, KeyWait, TypedPin};

/// What the window knows of keys that are not on this device.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KeyRequests {
    /// What this system can be asked for.
    pub offer: KeyOffer,
    /// Who speaks with the user while a key is asked.
    pub asker: KeyAsker,
    /// What was in the fields for a PIN as the user went on: for this one
    /// turn, on its way to the key.
    pub typed: Option<TypedPin>,
    /// The request the window asks for step by step.
    under_way: Option<UnderWay>,
    /// How many dialogs have asked for a PIN so far: each begins empty.
    openings: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct UnderWay {
    kind: KeyKind,
    task: KeyTask,
    /// What the key waits for, once it said so.
    step: Option<KeyStep>,
    /// When something else is said if nothing happens until then, in
    /// milliseconds since the Unix epoch.
    due_ms: Option<i64>,
}

/// `after` from `now_ms` on.
fn due(now_ms: i64, after: core::time::Duration) -> Option<i64> {
    let after = i64::try_from(after.as_millis()).unwrap_or(i64::MAX);
    Some(now_ms.saturating_add(after))
}

impl KeyRequests {
    /// A system whose own dialogs ask for keys of every kind: what a core
    /// is before it was told about its authenticator.
    pub const fn of_the_system() -> Self {
        Self {
            offer: KeyOffer::ALL,
            asker: KeyAsker::System,
            typed: None,
            under_way: None,
            openings: 0,
        }
    }

    /// What `authenticator` can be asked for, and how; nothing without one.
    pub fn of(authenticator: Option<&dyn Authenticator>) -> Self {
        let Some(authenticator) = authenticator else {
            return Self {
                offer: KeyOffer::NONE,
                ..Self::of_the_system()
            };
        };
        Self {
            offer: KeyOffer {
                passkeys: authenticator.has(KeyKind::Passkey),
                hardware_keys: authenticator.has(KeyKind::HardwareKey),
            },
            asker: if authenticator.asks_in_window() {
                KeyAsker::Window
            } else {
                KeyAsker::System
            },
            ..Self::of_the_system()
        }
    }

    /// When the dialog says something else if nothing happens until then.
    pub fn next_due(&self) -> Option<i64> {
        self.under_way?.due_ms
    }
}

impl ViewState {
    /// Whether a key is being asked: there is one request at a time.
    pub const fn asks_a_key(&self) -> bool {
        self.keys.under_way.is_some() || matches!(self.key_dialog, Some(KeyDialog::Waiting(_)))
    }

    /// A key is asked from now on. Where the window asks, the dialog comes
    /// with the first step, or once the key has been looked for long
    /// enough to be missed.
    pub fn begin_key_request(&mut self, kind: KeyKind, task: KeyTask, now_ms: i64) {
        self.key_cancelled = false;
        self.key_named = None;
        self.key_dialog = match self.keys.asker {
            KeyAsker::System => Some(KeyDialog::Waiting(KeyWait::of(kind, task))),
            KeyAsker::Window => {
                self.keys.under_way = Some(UnderWay {
                    kind,
                    task,
                    step: None,
                    due_ms: due(now_ms, KEY_LOOKING),
                });
                None
            }
        };
    }

    /// The key is at `step`: the dialog says so. Without a request, as
    /// after a cancel, it says nothing.
    pub fn key_step(&mut self, step: KeyStep, now_ms: i64) {
        let Some(request) = &mut self.keys.under_way else {
            return;
        };
        request.step = Some(step);
        request.due_ms = match step {
            KeyStep::PlugIn { .. } => due(now_ms, KEY_UNSEEN),
            _ => None,
        };
        let (kind, task) = (request.kind, request.task);
        if matches!(step, KeyStep::Pin { .. } | KeyStep::NewPin { .. }) {
            self.keys.openings = self.keys.openings.wrapping_add(1);
        }
        self.key_dialog = Some(KeyDialog::of_step(kind, task, step, self.keys.openings));
    }

    /// Time passed: a key nobody saw is asked for, and one that is still
    /// not seen may be in already.
    pub fn key_request_tick(&mut self, now_ms: i64) {
        let Some(request) = &mut self.keys.under_way else {
            return;
        };
        if request.due_ms.is_none_or(|due| now_ms < due) {
            return;
        }
        request.due_ms = None;
        if request.step.is_none() {
            self.key_step(KeyStep::PlugIn { taken_out: false }, now_ms);
        } else if let Some(KeyDialog::Waiting(wait)) = &mut self.key_dialog {
            wait.no_key_seen();
        }
    }

    /// The request is over, however it ended: the dialog that was open for
    /// it closes. Returns what the key had been asked for, where the window
    /// asked.
    pub fn end_key_request(&mut self) -> Option<KeyTask> {
        let ended = self.keys.under_way.take();
        if ended.is_some() || matches!(self.key_dialog, Some(KeyDialog::Waiting(_))) {
            self.key_dialog = None;
        }
        ended.map(|request| request.task)
    }
}
