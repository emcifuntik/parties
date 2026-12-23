//! What the window shows of the updates.

use parties_store::settings as stored;
use parties_update::Channel;

use super::super::updates::{UpdatesView, follows};
use crate::model::{UpdateChannel, Updates};

/// The Updates card and its dialog.
pub(super) fn updates(settings: &stored::UpdateSettings, view: &UpdatesView) -> Updates {
    let follows = follows(settings, &view.build);
    Updates {
        channel: match follows.base() {
            Channel::Beta => UpdateChannel::Beta,
            Channel::Stable | Channel::Feature(_) => UpdateChannel::Stable,
        },
        feature: follows.feature().cloned(),
        removed: view.removed.clone(),
        state: view.state.clone(),
        features: view.features.clone(),
    }
}
