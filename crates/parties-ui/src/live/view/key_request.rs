//! The request to a passkey or a security key that is under way, as far as
//! the window knows it, and which of the two it can ask for at all.
//!
//! Where a dialog of the system asks the user, the window shows one wait
//! from the press to the answer. Where the window asks, the dialog follows
//! the key: each step it tells is another dialog, and time says something
//! too, when no key is seen.

use super::ViewState;
use crate::live::authenticator::Authenticator;
use crate::live::effect::KeyRequestId;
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
    /// The key whose parties "Passkey added" lists while they take it.
    pub linking: Option<u32>,
    /// The keys being removed. Each is here once, until the driver says
    /// what came of it.
    pub removing: Vec<u32>,
    /// The request that is under way.
    under_way: Option<UnderWay>,
    /// The id of the last request that was begun.
    last: KeyRequestId,
    /// How many dialogs have asked for a PIN so far: each begins empty.
    openings: u32,
}

/// A request to a key, from the press that begins it to its end.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct UnderWay {
    pub id: KeyRequestId,
    pub kind: KeyKind,
    pub task: KeyTask,
    /// What the key waits for, once it said so.
    step: Option<KeyStep>,
    /// When something else is said if nothing happens until then, in
    /// milliseconds since the Unix epoch.
    due_ms: Option<i64>,
    /// The key answered and its answer is being stored: the request ends by
    /// itself, and no other way any more.
    kept: bool,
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
            linking: None,
            removing: Vec::new(),
            under_way: None,
            last: KeyRequestId::NONE,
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

    /// The request that is under way.
    pub fn request(&self) -> Option<KeyRequestId> {
        self.under_way.map(|under_way| under_way.id)
    }

    /// The key answered `request`: whether the answer may be stored, which
    /// it may not once the user ended the request. After a yes there is
    /// nothing left to end.
    pub fn keep_answer(&mut self, request: KeyRequestId) -> bool {
        match &mut self.under_way {
            Some(under_way) if under_way.id == request => {
                under_way.kept = true;
                true
            }
            _ => false,
        }
    }

    /// Whether the answer of the key is being stored.
    pub fn is_kept(&self) -> bool {
        self.under_way.is_some_and(|under_way| under_way.kept)
    }
}

impl ViewState {
    /// Whether a key is being asked: there is one request at a time.
    pub const fn asks_a_key(&self) -> bool {
        self.keys.under_way.is_some()
    }

    /// A key is asked from now on; returns the id of the request. Where the
    /// window asks, the dialog comes with the first step, or once the key
    /// has been looked for long enough to be missed.
    pub fn begin_key_request(&mut self, kind: KeyKind, task: KeyTask, now_ms: i64) -> KeyRequestId {
        self.key_named = None;
        let id = self.keys.last.next();
        self.keys.last = id;
        let (dialog, due_ms) = match self.keys.asker {
            KeyAsker::System => (Some(KeyDialog::Waiting(KeyWait::of(kind, task))), None),
            KeyAsker::Window => (None, due(now_ms, KEY_LOOKING)),
        };
        self.key_dialog = dialog;
        self.keys.under_way = Some(UnderWay {
            id,
            kind,
            task,
            step: None,
            due_ms,
            kept: false,
        });
        id
    }

    /// The key is at `step`: the dialog says so, where the window asks.
    pub fn key_step(&mut self, step: KeyStep, now_ms: i64) {
        if self.keys.asker == KeyAsker::System {
            return;
        }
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
    /// it closes. Returns the request, when there was one.
    pub fn end_key_request(&mut self) -> Option<UnderWay> {
        let ended = self.keys.under_way.take();
        if ended.is_some() {
            self.key_dialog = None;
        }
        ended
    }
}
