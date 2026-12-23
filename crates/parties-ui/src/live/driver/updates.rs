//! What the updater of the shell and the window tell each other. The updater
//! itself is the shell's.

use std::sync::Arc;

use parties_update::features::Feature;
use parties_update::{Channel, FeatureName};

use super::super::LiveCore;
use super::super::updates::{Told, UpdaterAsk};
use super::{Input, Shared, lock};
use crate::model::UpdateState;
use crate::view_model::ShellModel;

impl LiveCore {
    /// The client has an updater and was built for this channel: the App
    /// page has its Updates card from now on. A core that is never told has
    /// none, and the window says nothing about updates.
    pub fn set_updater(&self, build: Channel) {
        self.tell(Told::Built(build));
    }

    /// What the updater of the shell does or found, for the title bar and
    /// the App page. The shell says so whenever that changes, from any
    /// thread.
    pub fn set_updates(&self, state: UpdateState) {
        self.tell(Told::State(state));
    }

    /// The feature the client followed is not on the feed any more. The
    /// client follows its ordinary channel again, and the App page says why
    /// the next time it is on show.
    pub fn feature_removed(&self, feature: FeatureName) {
        self.tell(Told::FeatureRemoved(feature));
    }

    /// The features with a build for this computer, for the dialog that
    /// asked for them; `None` when the feed came to no answer.
    pub fn set_features(&self, features: Option<Vec<Feature>>) {
        self.tell(Told::Features(features));
    }

    fn tell(&self, told: Told) {
        self.shared.background(&self.model, Input::Updates(told));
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

impl Shared {
    /// Asks the updater, where there is one.
    pub(super) fn ask_updater(self: &Arc<Self>, model: &ShellModel, ask: UpdaterAsk) {
        match (&self.options.updater, ask) {
            (Some(updater), UpdaterAsk::Restart) => updater.restart(),
            (Some(updater), UpdaterAsk::Follow(follows)) => updater.follow(follows),
            (Some(updater), UpdaterAsk::ListFeatures) => updater.list_features(),
            // Nobody will answer: the dialog does not wait for them.
            (None, UpdaterAsk::ListFeatures) => {
                self.background(model, Input::Updates(Told::Features(None)));
            }
            (None, UpdaterAsk::Restart | UpdaterAsk::Follow(_)) => {}
        }
    }
}
