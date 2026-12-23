//! The Updates card and the dialog of features, on sources made by hand:
//! what is stored, what the updater is told, and what the window shows.

use parties_update::features::Feature;
use parties_update::{Channel, FeatureName, Follows, SignedAt, Version};

use super::super::project::project;
use super::super::source::SessionKey;
use super::super::testing::{
    LOBBY, ME, MY_SESSION, NOW, data, one_party, sources, table, voice_state,
};
use super::super::updates::{Told, UpdaterAsk, UpdatesView};
use super::*;
use crate::model::{FeatureList, FeatureRow, UpdateChannel, UpdateState, Updates};

const DAY_MS: i64 = 24 * 60 * 60 * 1000;

fn name(text: &str) -> FeatureName {
    FeatureName::parse(text).expect("a name")
}

fn follow(text: &str) -> Command {
    Command::FollowFeature(name(text))
}

/// The App and notifications page of a client with an updater, built for
/// `build`.
fn on_page(build: Channel) -> ViewState {
    let mut view = ViewState::new(true, "Mila");
    view.view = View::Settings;
    view.settings_page = SettingsPage::AppAndNotifications;
    view.updates = Some(UpdatesView::new(build));
    view
}

/// A turn of the core: the command, and the upkeep that follows it.
fn go(view: &mut ViewState, sources: &mut Sources, command: Command) -> Vec<Effect> {
    let effects = route(view, sources, command, NOW);
    settled(view, sources, effects)
}

fn tell(view: &mut ViewState, sources: &mut Sources, told: Told) -> Vec<Effect> {
    let effects = updates_told(view, sources, told, NOW);
    settled(view, sources, effects)
}

fn settled(view: &mut ViewState, sources: &mut Sources, mut effects: Vec<Effect>) -> Vec<Effect> {
    write_through(sources, &effects);
    let kept = updates_upkeep(view, sources);
    write_through(sources, &kept);
    effects.extend(kept);
    effects
}

/// What the window shows.
fn shown(view: &ViewState, sources: &Sources) -> Updates {
    project(sources, view, NOW).app.updates.expect("the card")
}

/// The channel, the feature and the removed feature of the database.
fn stored_rows(sources: &Sources) -> (Option<&str>, Option<&str>, Option<&str>) {
    let updates = &sources.client.settings.updates;
    (
        updates.channel.map(stored::UpdateChannel::name),
        updates.feature.as_deref(),
        updates.removed_feature.as_deref(),
    )
}

/// What the updater was told to follow; it is told once at most.
fn followed(effects: &[Effect]) -> Option<Channel> {
    let mut told = effects.iter().filter_map(|effect| match effect {
        Effect::Updater(UpdaterAsk::Follow(follows)) => Some(follows.channel()),
        _ => None,
    });
    let first = told.next();
    assert_eq!(told.next(), None, "{effects:?}");
    first
}

fn feature(text: &str, version: &str, days_ago: i64) -> Feature {
    let ms = u64::try_from(NOW - days_ago * DAY_MS).expect("after 1970");
    let time = std::time::UNIX_EPOCH + core::time::Duration::from_millis(ms);
    Feature {
        name: name(text),
        version: Version::parse(version).expect("a version"),
        signed: SignedAt::of(time).expect("a time"),
        platforms: vec!["windows-x86_64".to_owned()],
    }
}

fn rows(updates: Updates) -> Vec<FeatureRow> {
    match updates.features {
        Some(FeatureList::Listed(rows)) => rows,
        other => panic!("a list was expected, not {other:?}"),
    }
}

#[test]
fn a_restart_into_an_update_asks_first_in_a_call() {
    let ready = |view: &mut ViewState| {
        let mut updates = UpdatesView::new(Channel::Stable);
        updates.state = UpdateState::Ready("2.0.1".to_owned());
        view.updates = Some(updates);
    };
    // Outside a call the button is all it takes.
    let mut sources = one_party();
    let mut view = on_page(Channel::Stable);
    ready(&mut view);
    assert_eq!(
        go(&mut view, &mut sources, Command::RestartToUpdate),
        [Effect::Updater(UpdaterAsk::Restart)]
    );
    // An update that is not there yet restarts nothing, and neither does one
    // that is not offered.
    for state in [
        UpdateState::Downloading("2.0.1".to_owned()),
        UpdateState::DataTooNew("2.0.1".to_owned()),
    ] {
        tell(&mut view, &mut sources, Told::State(state));
        assert!(go(&mut view, &mut sources, Command::RestartToUpdate).is_empty());
    }

    // In a voice room it takes a second word, whichever view is in front.
    data(&mut sources).voice_states = table(vec![voice_state(MY_SESSION, ME, LOBBY)], |state| {
        state.session_id
    });
    sources.microphone = Some(SessionKey(1));
    let mut view = ViewState::new(true, "Mila");
    ready(&mut view);
    assert!(go(&mut view, &mut sources, Command::RestartToUpdate).is_empty());
    assert_eq!(
        view.prompt,
        Some(Prompt::Confirm(Confirm::restart_in_a_call("2.0.1")))
    );
    assert!(go(&mut view, &mut sources, Command::CancelPrompt).is_empty());
    assert_eq!(view.prompt, None);
    go(&mut view, &mut sources, Command::RestartToUpdate);
    assert_eq!(
        go(&mut view, &mut sources, Command::AcceptPrompt),
        [Effect::Updater(UpdaterAsk::Restart)]
    );
}

#[test]
fn the_update_channel_is_a_setting() {
    let mut sources = sources(Vec::new());
    let mut view = on_page(Channel::Beta);
    assert_eq!(shown(&view, &sources).channel, UpdateChannel::Beta);

    // The channel of the build, chosen: a later build does not change it.
    let beta = Command::SetUpdateChannel(UpdateChannel::Beta);
    let effects = go(&mut view, &mut sources, beta);
    assert_eq!(stored_rows(&sources), (Some("beta"), None, None));
    assert_eq!(followed(&effects), None, "it was followed already");

    let stable = Command::SetUpdateChannel(UpdateChannel::Stable);
    let effects = go(&mut view, &mut sources, stable.clone());
    assert_eq!(stored_rows(&sources), (Some("stable"), None, None));
    assert_eq!(followed(&effects), Some(Channel::Stable));
    assert_eq!(shown(&view, &sources).channel, UpdateChannel::Stable);
    assert!(go(&mut view, &mut sources, stable).is_empty());
}

#[test]
fn a_feature_goes_first_and_either_channel_leaves_it() {
    for (channel, left_for) in [
        (UpdateChannel::Stable, Channel::Stable),
        // The one it was followed beside.
        (UpdateChannel::Beta, Channel::Beta),
    ] {
        let mut sources = sources(Vec::new());
        let mut view = on_page(Channel::Beta);
        go(&mut view, &mut sources, Command::OpenFeatures);
        let effects = go(&mut view, &mut sources, follow("video"));
        // The channel is kept with it: the build of the feature that is
        // installed next does not know that this one was made for Beta.
        assert_eq!(stored_rows(&sources), (Some("beta"), Some("video"), None));
        assert_eq!(followed(&effects), Some(Channel::Feature(name("video"))));
        let card = shown(&view, &sources);
        assert_eq!(card.feature, Some(name("video")));
        assert_eq!(card.features, None, "the dialog closed");

        // Once more: it closes the dialog and changes nothing.
        go(&mut view, &mut sources, Command::OpenFeatures);
        let effects = go(&mut view, &mut sources, follow("video"));
        assert!(effects.is_empty(), "{effects:?}");
        assert_eq!(shown(&view, &sources).features, None);

        let leave = Command::SetUpdateChannel(channel);
        let effects = go(&mut view, &mut sources, leave);
        assert_eq!(followed(&effects), Some(left_for));
        let card = shown(&view, &sources);
        assert_eq!((card.channel, card.feature), (channel, None));
    }
}

#[test]
fn what_another_channel_had_ready_is_not_offered_any_more() {
    let ready = || Told::State(UpdateState::Ready("2.0.1".to_owned()));
    let stable = Command::SetUpdateChannel(UpdateChannel::Stable);
    let mut sources = sources(Vec::new());
    let mut view = on_page(Channel::Stable);
    // The channel that is followed anyway: nothing changes.
    tell(&mut view, &mut sources, ready());
    go(&mut view, &mut sources, stable.clone());
    let state = |view: &ViewState, sources: &Sources| shown(view, sources).state;
    assert_eq!(state(&view, &sources).ready(), Some("2.0.1"));

    let beta = Command::SetUpdateChannel(UpdateChannel::Beta);
    for command in [beta, follow("video"), follow("mixer"), stable] {
        tell(&mut view, &mut sources, ready());
        go(&mut view, &mut sources, command.clone());
        assert_eq!(state(&view, &sources), UpdateState::Checking, "{command:?}");
        // And a press that comes too late restarts nothing.
        assert!(go(&mut view, &mut sources, Command::RestartToUpdate).is_empty());
    }
    // The same when the feed took the feature away.
    go(&mut view, &mut sources, follow("video"));
    tell(&mut view, &mut sources, ready());
    let removed = Told::FeatureRemoved(name("video"));
    tell(&mut view, &mut sources, removed);
    assert_eq!(state(&view, &sources), UpdateState::Checking);
}

#[test]
fn a_build_of_a_feature_follows_it_until_somebody_chooses() {
    let mut sources = sources(Vec::new());
    let mut view = on_page(Channel::Feature(name("video")));
    assert_eq!(shown(&view, &sources).feature, Some(name("video")));
    let stable = Command::SetUpdateChannel(UpdateChannel::Stable);
    let effects = go(&mut view, &mut sources, stable);
    assert_eq!(followed(&effects), Some(Channel::Stable));
    assert_eq!(shown(&view, &sources).feature, None);
}

#[test]
fn a_removed_feature_is_left_and_said_once() {
    let video = name("video");
    let card_says = |view: &ViewState, sources: &Sources| shown(view, sources).removed;
    let mut sources = sources(Vec::new());
    let mut view = on_page(Channel::Beta);
    go(&mut view, &mut sources, follow("video"));

    // It happens while the card is not on show: it waits, in the database.
    view.view = View::Home;
    let removed = Told::FeatureRemoved(video.clone());
    let effects = tell(&mut view, &mut sources, removed);
    assert_eq!(followed(&effects), Some(Channel::Beta));
    assert_eq!(stored_rows(&sources), (Some("beta"), None, Some("video")));
    assert_eq!(card_says(&view, &sources), None);

    // The next start of the client, hidden in the tray.
    let mut view = on_page(Channel::Beta);
    view.shown = false;
    assert!(settled(&mut view, &mut sources, Vec::new()).is_empty());
    assert_eq!(card_says(&view, &sources), None);

    // On show: said, and never to be said again.
    view.shown = true;
    let effects = settled(&mut view, &mut sources, Vec::new());
    assert!(matches!(&effects[..], [Effect::SaveSettings(_)]));
    assert_eq!(stored_rows(&sources), (Some("beta"), None, None));
    assert_eq!(card_says(&view, &sources), Some(video.clone()));
    assert!(settled(&mut view, &mut sources, Vec::new()).is_empty());
    assert_eq!(card_says(&view, &sources), Some(video), "it stands");

    // It goes with a choice, and with the page.
    let mut chosen = view.clone();
    let stable = Command::SetUpdateChannel(UpdateChannel::Stable);
    go(&mut chosen, &mut sources, stable);
    assert_eq!(card_says(&chosen, &sources), None);
    for page in [SettingsPage::Profile, SettingsPage::AppAndNotifications] {
        view.settings_page = page;
        settled(&mut view, &mut sources, Vec::new());
        assert_eq!(card_says(&view, &sources), None, "{page:?}");
    }
}

#[test]
fn a_late_word_about_a_feature_that_was_left_changes_nothing() {
    let mut sources = sources(Vec::new());
    let mut view = on_page(Channel::Stable);
    go(&mut view, &mut sources, follow("mixer"));
    let before = sources.client.settings.clone();
    let late = Told::FeatureRemoved(name("video"));
    let effects = tell(&mut view, &mut sources, late);
    assert!(effects.is_empty(), "{effects:?}");
    assert_eq!(sources.client.settings, before);
    assert_eq!(shown(&view, &sources).removed, None);
}

#[test]
fn a_row_with_no_name_of_a_feature_says_and_follows_nothing() {
    let mut sources = sources(Vec::new());
    sources.client.settings.updates.feature = Some("../stable".to_owned());
    sources.client.settings.updates.removed_feature = Some("<b>".to_owned());
    let mut view = on_page(Channel::Beta);
    settled(&mut view, &mut sources, Vec::new());
    let card = shown(&view, &sources);
    assert_eq!((card.feature, card.removed), (None, None));
    assert_eq!(card.channel, UpdateChannel::Beta);
    assert_eq!(sources.client.settings.updates.removed_feature, None);
}

#[test]
fn the_dialog_lists_the_followed_one_and_then_the_newest() {
    let mut sources = sources(Vec::new());
    let mut view = on_page(Channel::Stable);
    go(&mut view, &mut sources, follow("video"));
    assert_eq!(
        go(&mut view, &mut sources, Command::OpenFeatures),
        [Effect::Updater(UpdaterAsk::ListFeatures)]
    );
    let looking = shown(&view, &sources).features;
    assert_eq!(looking, Some(FeatureList::Looking));
    // It has asked: neither command asks twice.
    for command in [Command::OpenFeatures, Command::LoadFeatures] {
        assert!(go(&mut view, &mut sources, command).is_empty());
    }
    let found = vec![
        feature("alpha", "2.1.0", 3),
        feature("bravo", "2.1.0", 0),
        feature("charlie", "2.1.0-charlie.4", 3),
        feature("video", "2.0.9", 40),
    ];
    tell(&mut view, &mut sources, Told::Features(Some(found)));
    let rows = rows(shown(&view, &sources));
    let names: Vec<&str> = rows.iter().map(|row| row.name.as_str()).collect();
    assert_eq!(names, ["video", "bravo", "alpha", "charlie"]);
    assert_eq!(rows[1].when, msg::ago_now());
    let charlie = FeatureRow {
        name: name("charlie"),
        version: "2.1.0-charlie.4".to_owned(),
        when: msg::ago_days(3),
    };
    assert_eq!(rows[3], charlie);
}

#[test]
fn the_dialog_asks_again_after_a_failure_and_takes_nothing_once_closed() {
    let mut sources = sources(Vec::new());
    let mut view = on_page(Channel::Stable);
    let list = |view: &ViewState, sources: &Sources| shown(view, sources).features;
    go(&mut view, &mut sources, Command::OpenFeatures);
    tell(&mut view, &mut sources, Told::Features(None));
    assert_eq!(list(&view, &sources), Some(FeatureList::Failed));
    assert_eq!(
        go(&mut view, &mut sources, Command::LoadFeatures),
        [Effect::Updater(UpdaterAsk::ListFeatures)]
    );
    assert_eq!(list(&view, &sources), Some(FeatureList::Looking));
    assert!(go(&mut view, &mut sources, Command::CloseFeatures).is_empty());
    let late = Told::Features(Some(vec![feature("video", "2.1.0", 1)]));
    tell(&mut view, &mut sources, late);
    assert_eq!(list(&view, &sources), None);
    // Closed, there is nothing to load for.
    assert!(go(&mut view, &mut sources, Command::LoadFeatures).is_empty());
}

#[test]
fn a_client_without_an_updater_has_none_of_it() {
    let mut sources = sources(Vec::new());
    let mut view = on_page(Channel::Stable);
    view.updates = None;
    let before = view.clone();
    for command in [
        Command::OpenFeatures,
        Command::LoadFeatures,
        Command::CloseFeatures,
        follow("video"),
    ] {
        let effects = go(&mut view, &mut sources, command);
        assert!(effects.is_empty(), "{effects:?}");
    }
    tell(&mut view, &mut sources, Told::State(UpdateState::UpToDate));
    assert_eq!(view, before);
    assert_eq!(project(&sources, &view, NOW).app.updates, None);
    // The updater of the shell says that it is there.
    tell(&mut view, &mut sources, Told::Built(Channel::Stable));
    assert_eq!(shown(&view, &sources).state, UpdateState::Checking);
}

#[test]
fn what_is_followed_is_said_in_the_order_it_was_chosen() {
    let follows = Follows::new(None, None, &Channel::Stable);
    assert!(Effect::Updater(UpdaterAsk::Follow(follows)).in_order());
}
