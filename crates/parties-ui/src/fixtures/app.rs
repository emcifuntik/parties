//! The App and notifications page of the fixture window, and the updater of
//! a client that has one, in each of its states.

use parties_update::FeatureName;

use crate::model::{
    AppSettings, AppSwitch, FeatureList, FeatureRow, Presence, ShellState, UpdateChannel,
    UpdateState, Updates,
};
use crate::view_model::ShellModel;
use crate::{l10n, msg};

/// The page as the design has it: a new client, without an updater.
pub(super) fn glass() -> AppSettings {
    AppSettings {
        switches: vec![
            AppSwitch::SoundMentions,
            AppSwitch::SoundRoom,
            AppSwitch::SoundStreams,
            AppSwitch::StartWithSystem,
            AppSwitch::CloseToTray,
            AppSwitch::CrashReports,
        ],
        language: (l10n::languages().len() > 1).then(|| l10n::name(parties_l10n::language())),
        notification_sound: msg::app_sound_chime().to_owned(),
        sounds: true,
        sound_volume: 100,
        do_not_disturb: false,
        version: "0.8.0".to_owned(),
        build: "Parties 0.8.0 \u{b7} protocol 2.0".to_owned(),
        updates: None,
        reports_crashes: true,
    }
}

/// `state` with the sound of the client "Off", as the list of sounds has it.
pub fn with_sound_off(mut state: ShellState) -> ShellState {
    state.app.sounds = false;
    msg::app_sound_off().clone_into(&mut state.app.notification_sound);
    state
}

/// `state` of a user who asked not to be disturbed.
pub fn with_do_not_disturb(mut state: ShellState) -> ShellState {
    state.app.do_not_disturb = true;
    state.me.presence = Presence::DoNotDisturb;
    state
}

/// A client with an updater that follows Stable and found `state`.
pub fn updates(state: UpdateState) -> Updates {
    Updates {
        channel: UpdateChannel::Stable,
        feature: None,
        removed: None,
        state,
        features: None,
    }
}

/// The feature of that name.
///
/// # Panics
///
/// When a fixture gives a name no feature has.
pub fn feature(name: &str) -> FeatureName {
    FeatureName::parse(name).expect("a name of a feature")
}

/// A row of the dialog, as a feed would have it.
pub fn row(name: &str, version: &str, when: String) -> FeatureRow {
    FeatureRow {
        name: feature(name),
        version: version.to_owned(),
        when,
    }
}

/// The features the fixture's feed has.
pub fn features() -> Vec<FeatureRow> {
    vec![
        row("video", "2.1.0-video.3", msg::ago_hours(3)),
        row(
            "new-mixer",
            "2.0.9-new-mixer.12",
            msg::ago_yesterday().to_owned(),
        ),
        row("vertical-tabs", "2.0.8", msg::ago_days(6)),
    ]
}

/// As many features as somebody may put on a feed.
pub fn many_features(count: usize) -> Vec<FeatureRow> {
    (1..=count)
        .map(|index| {
            let version = format!("2.1.0-try-{index}.4");
            row(
                &format!("try-{index}"),
                &version,
                msg::ago_days(index as i64 + 1),
            )
        })
        .collect()
}

/// The longest name a feature can have, and a version with it.
pub fn long_feature() -> FeatureRow {
    let name = "screen-sharing-with-many-windows";
    let version = format!("2.1.0-{name}.12");
    row(name, &version, msg::ago_hours(3))
}

/// The updater of a client in the state that is called `what`; `None` for
/// any other name.
fn updates_called(what: &str) -> Option<Updates> {
    let on = |feature: FeatureName, state| Updates {
        feature: Some(feature),
        ..updates(state)
    };
    let dialog = |list| Updates {
        features: Some(list),
        ..updates(UpdateState::UpToDate)
    };
    let listed = |count| dialog(FeatureList::Listed(many_features(count)));
    Some(match what {
        "none" | "held" => updates(UpdateState::UpToDate),
        "ready" => updates(UpdateState::Ready("2.0.5".to_owned())),
        "feature" => on(
            feature("video"),
            UpdateState::Downloading("2.1.0-video.3".to_owned()),
        ),
        "long" => {
            let long = long_feature();
            on(long.name, UpdateState::Ready(long.version))
        }
        "removed" => Updates {
            removed: Some(feature("video")),
            ..updates(UpdateState::UpToDate)
        },
        "data" => updates(UpdateState::DataTooNew("2.0.9".to_owned())),
        "looking" => dialog(FeatureList::Looking),
        "failed" => dialog(FeatureList::Failed),
        "list-0" => dialog(FeatureList::Listed(Vec::new())),
        "list-1" => listed(1),
        "list-6" => listed(6),
        "list-7" => listed(7),
        "list-100" => listed(100),
        // The one that is followed is not the newest, and one has the
        // longest name there can be.
        "list" => {
            let mut rows = features();
            rows.swap(0, 1);
            rows.push(long_feature());
            Updates {
                feature: Some(feature("new-mixer")),
                features: Some(FeatureList::Listed(rows)),
                ..updates(UpdateState::UpToDate)
            }
        }
        _ => return None,
    })
}

/// `state` in a client with an updater that is in the state called `what`.
/// `None` when no state is called so.
pub fn with_updates(mut state: ShellState, what: &str) -> Option<ShellState> {
    let updates = updates_called(what)?;
    // The version that runs is one of the feature with the longest name.
    if let Some(feature) = updates.feature.as_ref().filter(|_| what == "long") {
        state.app.version = format!("2.1.0-{feature}.11");
        state.app.build = format!("Parties {} \u{b7} protocol 2.0", state.app.version);
    }
    state.app.updates = Some(updates);
    Some(state)
}

/// Gives the window the state of [`with_updates`] that is called
/// `updates-<what>`; "held" is with the key down that shows "Features".
/// Whether there is one.
pub fn show_updates(model: &ShellModel, name: &str) -> bool {
    let Some(what) = name.strip_prefix("updates-") else {
        return false;
    };
    let Some(state) = with_updates(model.snapshot(), what) else {
        return false;
    };
    model.apply(state);
    model.hold_features_key(what == "held");
    true
}
