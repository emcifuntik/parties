//! What the pages of the settings need done after every turn.

use super::super::effect::Effect;
use super::super::source::Sources;
use super::super::view::ViewState;
use super::{devices_upkeep, profile, updates_upkeep};
use crate::model::{SettingsPage, View};

/// Ends a capture of a shortcut when the turn changed the view or the page
/// of Settings: the keys pressed after that are not an answer to the
/// Hotkeys page. `before` is the view and the page before the turn.
pub fn capture_upkeep(view: &mut ViewState, before: (View, SettingsPage)) {
    if (view.view, view.settings_page) != before {
        view.hotkeys.capturing = None;
    }
}

/// The microphone test and the camera preview end with their page, and the
/// cameras are asked for when theirs comes into view; so are the updates.
/// The fields of a party's profile follow the party.
pub fn pages_upkeep(view: &mut ViewState, sources: &Sources) -> Vec<Effect> {
    profile::upkeep(view, sources);
    let mut effects = devices_upkeep(view, sources);
    effects.extend(updates_upkeep(view, sources));
    effects
}
