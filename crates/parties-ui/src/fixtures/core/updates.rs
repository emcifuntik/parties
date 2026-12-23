//! The updater of the fixture: it finds what the design shows, at once.

use parties_update::FeatureName;

use super::super::app;
use crate::model::{Confirm, FeatureList, Prompt, ShellState, UpdateChannel, UpdateState, Updates};

pub(super) fn choose_channel(state: &mut ShellState, channel: UpdateChannel) {
    if let Some(updates) = &mut state.app.updates {
        updates.channel = channel;
        updates.feature = None;
        updates.removed = None;
    }
}

pub(super) fn check(state: &mut ShellState) {
    if let Some(updates) = &mut state.app.updates {
        updates.state = UpdateState::Checking;
    }
}

pub(super) fn list_features(state: &mut ShellState) {
    if let Some(updates) = &mut state.app.updates {
        updates.features = Some(FeatureList::Listed(app::features()));
    }
}

pub(super) fn close_features(state: &mut ShellState) {
    if let Some(updates) = &mut state.app.updates {
        updates.features = None;
    }
}

pub(super) fn follow_feature(state: &mut ShellState, feature: FeatureName) {
    if let Some(updates) = &mut state.app.updates {
        *updates = Updates {
            channel: updates.channel,
            feature: Some(feature),
            removed: None,
            state: UpdateState::Checking,
            features: None,
        };
    }
}

/// The restart is not the window's; in a call it asks first.
pub(super) fn restart(state: &mut ShellState) {
    let updates = state.app.updates.as_ref();
    if let Some(version) = updates.and_then(|updates| updates.state.ready())
        && state.me.room.is_some()
    {
        state.prompt = Some(Prompt::Confirm(Confirm::restart_in_a_call(version)));
    }
}
