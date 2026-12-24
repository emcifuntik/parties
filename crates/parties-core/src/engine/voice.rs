//! What the sessions settle among each other: which of them has the
//! microphone, where the user is on the way to, and how they muted
//! themselves.

use std::sync::MutexGuard;

use super::{Arc, EngineState, SessionId, Shared, lock};
use crate::voice::microphone::{Microphone, Press};

impl Shared {
    /// Says in the state what became of the microphone. Called with its lock
    /// held, so that the state follows the order of what happened.
    pub(super) fn publish_microphone(&self, microphone: &MutexGuard<'_, Microphone>) {
        self.update_state(|state| {
            state.microphone = microphone.owner();
            state.on_the_way = microphone.on_the_way_to();
            state.over = microphone.over();
        });
    }

    /// Changes the state of the engine; who reads it hears of a change only.
    fn update_state(&self, update: impl FnOnce(&mut EngineState)) {
        self.state.send_if_modified(|state| {
            let mut now = EngineState::clone(state);
            update(&mut now);
            let changed = **state != now;
            if changed {
                *state = Arc::new(now);
            }
            changed
        });
    }

    fn with_microphone<T>(&self, work: impl FnOnce(&mut Microphone) -> T) -> T {
        let mut microphone = lock(&self.microphone);
        let done = work(&mut microphone);
        self.publish_microphone(&microphone);
        done
    }

    /// The user asks a session for a voice room, or, not `into_room`, to be
    /// in none: from now on this press counts, on every session.
    pub(crate) fn voice_pressed(&self, id: SessionId, into_room: bool) -> Press {
        self.with_microphone(|microphone| microphone.pressed(id, into_room))
    }

    /// A session took a press, or never will.
    pub(crate) fn voice_arrived(&self, id: SessionId, press: Press) {
        self.with_microphone(|microphone| microphone.arrived(id, press));
    }

    /// A session knows what became of its presses up to `press`.
    pub(crate) fn voice_settled(&self, id: SessionId, press: Press) {
        self.with_microphone(|microphone| microphone.settled(id, press));
    }

    /// Whether the user pressed something on another session after `press`
    /// on this one.
    pub(crate) fn voice_overtaken(&self, id: SessionId, press: Press) -> bool {
        lock(&self.microphone).is_overtaken(id, press)
    }

    /// A session is in the voice room `press` led to: it takes the
    /// microphone, and the sessions of other servers leave their rooms.
    /// `false` when the user is elsewhere since: it is this one that leaves.
    pub(crate) fn voice_joined(&self, id: SessionId, press: Press) -> bool {
        self.with_microphone(|microphone| microphone.joined(id, press))
    }

    /// A session is in no voice room any more.
    pub(crate) fn voice_left(&self, id: SessionId) {
        self.with_microphone(|microphone| microphone.left(id));
    }

    /// The user muted or deafened themselves, or undid it: for every session.
    pub(crate) fn set_flags(&self, muted: Option<bool>, deafened: Option<bool>) {
        self.update_state(|state| {
            state.muted = muted.unwrap_or(state.muted);
            state.deafened = deafened.unwrap_or(state.deafened);
        });
    }
}
