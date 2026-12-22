//! What the updater of the shell and the window tell each other. The updater
//! itself is the shell's.

use super::super::LiveCore;
use super::{Input, lock};
use crate::model::UpdateState;

impl LiveCore {
    /// What the updater of the shell does or found, for the title bar and
    /// the App page. The shell says so whenever that changes, from any
    /// thread. A core that is never told has no updater, and the window
    /// says nothing about updates.
    pub fn set_updates(&self, state: UpdateState) {
        self.shared.background(&self.model, Input::Updates(state));
    }

    /// Whether the user is in a voice room, or in one again as soon as its
    /// server has said so. It is what the question before a restart goes by
    /// ([`Command::RestartToUpdate`](crate::Command::RestartToUpdate)): the
    /// room itself is on show a moment later
    /// ([`SelfState::room`](crate::model::SelfState::room)), and after a lost
    /// connection only once the user is back in it.
    #[must_use]
    pub fn is_in_call(&self) -> bool {
        lock(&self.shared.core)
            .sources
            .microphone_session()
            .is_some()
    }
}
