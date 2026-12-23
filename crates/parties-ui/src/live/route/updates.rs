//! The Updates card of the App and notifications page and the dialog of
//! features: what the commands of the two do, and what follows from what the
//! updater of the shell says.
//!
//! What the client follows is worked out in one place
//! ([`follows`](super::super::updates::follows)), from the settings and the
//! channel of the build. A feature that is removed stays in the settings
//! until the card was on show and said so, across a restart as well.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use parties_store::settings as stored;
use parties_update::features::Feature;
use parties_update::{Channel, FeatureName};

use super::super::effect::Effect;
use super::super::source::Sources;
use super::super::text;
use super::super::updates::{Told, UpdaterAsk, UpdatesView, follows};
use super::super::view::ViewState;
use super::save;
use crate::model::{
    Confirm, FeatureList, FeatureRow, Prompt, SettingsPage, UpdateChannel, UpdateState, View,
};

/// The settings with a change to what the client follows, and the updater
/// that is told when it follows something else. What was found on another
/// channel than the one it comes to is not offered any more.
fn change(
    view: &mut ViewState,
    sources: &Sources,
    change: impl FnOnce(&mut stored::UpdateSettings),
) -> Vec<Effect> {
    let before = &sources.client.settings.updates;
    let mut effects = save(sources, |settings| change(&mut settings.updates));
    if let (Some(UpdatesView { build, state, .. }), Some(Effect::SaveSettings(settings))) =
        (&mut view.updates, effects.first())
    {
        let (then, now) = (follows(before, build), follows(&settings.updates, build));
        if now.channel() != then.channel() {
            *state = UpdateState::Checking;
        }
        if now != then {
            effects.push(Effect::Updater(UpdaterAsk::Follow(now)));
        }
    }
    effects
}

const fn stored_channel(channel: &Channel) -> stored::UpdateChannel {
    match channel {
        Channel::Beta => stored::UpdateChannel::Beta,
        Channel::Stable | Channel::Feature(_) => stored::UpdateChannel::Stable,
    }
}

/// "Stable" or "Beta": the feature that went before it, if any, is left.
pub(super) fn choose_channel(
    view: &mut ViewState,
    sources: &Sources,
    channel: UpdateChannel,
) -> Vec<Effect> {
    if let Some(updates) = &mut view.updates {
        updates.removed = None;
    }
    change(view, sources, |settings| {
        *settings = stored::UpdateSettings {
            channel: Some(match channel {
                UpdateChannel::Stable => stored::UpdateChannel::Stable,
                UpdateChannel::Beta => stored::UpdateChannel::Beta,
            }),
            ..stored::UpdateSettings::default()
        };
    })
}

/// A feature of the dialog, which closes. The channel to come back to is
/// kept beside it: a build of the feature does not know it.
pub(super) fn follow_feature(
    view: &mut ViewState,
    sources: &Sources,
    feature: &FeatureName,
) -> Vec<Effect> {
    let Some(updates) = &mut view.updates else {
        return Vec::new();
    };
    updates.features = None;
    let followed = follows(&sources.client.settings.updates, &updates.build);
    if followed.feature() == Some(feature) {
        return Vec::new();
    }
    updates.removed = None;
    change(view, sources, |settings| {
        *settings = stored::UpdateSettings {
            channel: Some(stored_channel(followed.base())),
            feature: Some(feature.as_str().to_owned()),
            removed_feature: None,
        };
    })
}

/// Opens the dialog of features, which asks for them.
pub(super) fn open_features(view: &mut ViewState) -> Vec<Effect> {
    match &mut view.updates {
        Some(updates) if updates.features.is_none() => {
            updates.features = Some(FeatureList::Looking);
            vec![Effect::Updater(UpdaterAsk::ListFeatures)]
        }
        _ => Vec::new(),
    }
}

/// Asks again, in the open dialog. While it waits for an answer it has
/// asked already.
pub(super) fn load_features(view: &mut ViewState) -> Vec<Effect> {
    let list = view.updates.as_mut().and_then(|has| has.features.as_mut());
    match list {
        Some(list) if *list != FeatureList::Looking => {
            *list = FeatureList::Looking;
            vec![Effect::Updater(UpdaterAsk::ListFeatures)]
        }
        _ => Vec::new(),
    }
}

/// Closes the dialog of features.
pub(super) fn close_features(view: &mut ViewState) -> Vec<Effect> {
    if let Some(updates) = &mut view.updates {
        updates.features = None;
    }
    Vec::new()
}

/// "Restart to update": in a call it takes a second word.
pub(super) fn restart(view: &mut ViewState, sources: &Sources) -> Vec<Effect> {
    let state = view.updates.as_ref().map(|updates| &updates.state);
    let Some(version) = state.and_then(UpdateState::ready) else {
        return Vec::new();
    };
    // A restart ends a call: only a second word does that.
    if sources.microphone_session().is_some() {
        view.prompt = Some(Prompt::Confirm(Confirm::restart_in_a_call(version)));
        Vec::new()
    } else {
        vec![Effect::Updater(UpdaterAsk::Restart)]
    }
}

/// Takes in what the updater of the shell says.
pub fn updates_told(
    view: &mut ViewState,
    sources: &Sources,
    told: Told,
    now_ms: i64,
) -> Vec<Effect> {
    if let Told::Built(build) = told {
        view.updates = Some(UpdatesView::new(build));
        return Vec::new();
    }
    let Some(updates) = &mut view.updates else {
        return Vec::new();
    };
    let followed = follows(&sources.client.settings.updates, &updates.build);
    match told {
        Told::Built(_) => {}
        Told::State(state) => updates.state = state,
        // The user may have left it meanwhile: that was their choice.
        Told::FeatureRemoved(feature) if followed.feature() == Some(&feature) => {
            return change(view, sources, |settings| {
                *settings = stored::UpdateSettings {
                    channel: Some(stored_channel(followed.base())),
                    feature: None,
                    removed_feature: Some(feature.as_str().to_owned()),
                };
            });
        }
        Told::FeatureRemoved(_) => {}
        // Of a dialog that was closed: nobody asks any more.
        Told::Features(found) => {
            if let Some(list) = &mut updates.features {
                *list = found.map_or(FeatureList::Failed, |features| {
                    FeatureList::Listed(rows(features, followed.feature(), now_ms))
                });
            }
        }
    }
    Vec::new()
}

/// The rows of the dialog: the one that is followed first, then the newest,
/// then by name.
fn rows(
    mut features: Vec<Feature>,
    followed: Option<&FeatureName>,
    now_ms: i64,
) -> Vec<FeatureRow> {
    features.sort_by(|one, other| {
        let is_followed = |feature: &Feature| followed == Some(&feature.name);
        is_followed(other)
            .cmp(&is_followed(one))
            .then_with(|| other.signed.cmp(&one.signed))
            .then_with(|| one.name.cmp(&other.name))
    });
    let now = UNIX_EPOCH + Duration::from_millis(u64::try_from(now_ms).unwrap_or_default());
    features
        .into_iter()
        .map(|feature| FeatureRow {
            when: published(&feature, now, now_ms),
            name: feature.name,
            version: feature.version.to_string(),
        })
        .collect()
}

fn published(feature: &Feature, now: SystemTime, now_ms: i64) -> String {
    let passed = i64::try_from(feature.signed.age(now).as_millis()).unwrap_or(i64::MAX);
    text::ago(now_ms, now_ms.saturating_sub(passed))
}

/// The word about a feature that was removed: said while the card is on
/// show, once. It goes with the page.
pub fn updates_upkeep(view: &mut ViewState, sources: &Sources) -> Vec<Effect> {
    let page_open = view.onboarding.is_none()
        && view.view == View::Settings
        && view.settings_page == SettingsPage::AppAndNotifications;
    let Some(updates) = &mut view.updates else {
        return Vec::new();
    };
    if !page_open {
        updates.removed = None;
        return Vec::new();
    }
    let unsaid = &sources.client.settings.updates.removed_feature;
    let (true, Some(feature)) = (view.shown, unsaid) else {
        return Vec::new();
    };
    updates.removed = FeatureName::parse(feature);
    save(sources, |settings| settings.updates.removed_feature = None)
}
