//! The features of the update feed in a running shell: which of them the
//! dialog lists, what it takes to go into one and out of it, and what becomes
//! of a client whose feature was removed.
//!
//! The feed, its key and the installer are the ones of `tests/updates.rs`.

mod support;

use parties_desktop::services::fake::Fakes;
use parties_desktop::shell::{Setup, Shell};
use parties_ui::Command;
use parties_ui::model::{
    FeatureList, SettingsPage, ShellState, UpdateChannel, UpdateState, Updates, View,
};
use parties_update::desktop::ALLOW_OLDER_OPTION;
use parties_update::{Channel, FeatureName, parse_version};
use support::releases::{PLATFORM, Releases, ready, shows_update};
use support::{make_identity, settled, shows, soon, start, until};

fn name(text: &str) -> FeatureName {
    FeatureName::parse(text).expect("a name")
}

fn feature(text: &str) -> Channel {
    Channel::Feature(name(text))
}

fn updates(state: &ShellState) -> Updates {
    state.app.updates.clone().expect("an updater")
}

/// `setup` of a client that was made for `build` and is version `version`,
/// with data of the version `data` more than this client's.
fn built(mut setup: Setup, build: Channel, version: &str, newer_data: u32) -> Setup {
    let updates = setup.updates.as_mut().expect("an updater");
    updates.build = build;
    updates.version = parse_version(version).expect("a version");
    updates.data += newer_data;
    setup
}

/// Presses "Restart to update" and gives the arguments of the installer.
async fn installed(shell: &Shell, fakes: &Fakes) -> Vec<String> {
    let before = fakes.installer.started().len();
    shell.model().dispatch(Command::RestartToUpdate);
    until("the installer", || fakes.installer.started().len() > before).await;
    let (_, args) = fakes.installer.started().pop().expect("the installer");
    let text = |arg: std::ffi::OsString| arg.to_string_lossy().into_owned();
    args.into_iter().map(text).collect()
}

/// The user goes into a feature with an older version, and back.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_feature_is_followed_across_starts_until_the_user_leaves_it() {
    support::log_dir();
    let releases = Releases::new();
    releases.publish(&Channel::Stable, "2.0.0");
    releases.publish(&feature("video"), "1.9.0-video.3");
    let data = tempfile::tempdir().expect("a directory");
    let fakes = Fakes::new();
    let shell = start(releases.setup(data.path()), &fakes).await;
    shows_update(&shell, &UpdateState::UpToDate).await;
    let follow = Command::FollowFeature(name("video"));
    shell.model().dispatch(follow);
    shows_update(&shell, &ready("1.9.0-video.3")).await;
    let args = installed(&shell, &fakes).await;
    assert!(args.iter().any(|arg| arg == ALLOW_OLDER_OPTION), "{args:?}");
    settled(&shell).await;
    soon(shell.stop()).await;

    // The build of the feature follows it, and knows of the choice.
    let own = |version| built(releases.setup(data.path()), feature("video"), version, 0);
    let shell = start(own("1.9.0-video.3"), &fakes).await;
    shows_update(&shell, &UpdateState::UpToDate).await;
    let state = updates(&shell.model().snapshot());
    assert_eq!(state.feature, Some(name("video")));
    assert_eq!(state.channel, UpdateChannel::Stable);
    // Within the feature an older version is none.
    releases.publish(&feature("video"), "1.9.0-video.2");
    let asked = releases.asked_for("video/manifest");
    shell.model().dispatch(Command::CheckForUpdates);
    until("the check", || releases.asked_for("video/manifest") > asked).await;
    shows_update(&shell, &UpdateState::UpToDate).await;

    let leave = Command::SetUpdateChannel(UpdateChannel::Stable);
    shell.model().dispatch(leave);
    shows_update(&shell, &ready("2.0.0")).await;
    assert_eq!(updates(&shell.model().snapshot()).feature, None);
    let args = installed(&shell, &fakes).await;
    assert!(!args.iter().any(|arg| arg == ALLOW_OLDER_OPTION), "newer");
    settled(&shell).await;
    soon(shell.stop()).await;

    // A feature that is ahead: the way back is an older version.
    let shell = start(own("2.1.0-video.1"), &fakes).await;
    shows_update(&shell, &ready("2.0.0")).await;
    let args = installed(&shell, &fakes).await;
    assert!(args.iter().any(|arg| arg == ALLOW_OLDER_OPTION), "{args:?}");
    soon(shell.stop()).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_client_goes_back_from_a_feature_that_was_removed_and_says_so_once() {
    support::log_dir();
    let releases = Releases::new();
    releases.publish(&Channel::Beta, "2.0.0-beta.1");
    releases.publish(&feature("video"), "2.0.0-video.1");
    let data = tempfile::tempdir().expect("a directory");
    let fakes = Fakes::new();
    let build = || {
        let setup = releases.setup(data.path());
        built(setup, feature("video"), "2.0.0-video.1", 0)
    };
    let shell = start(build(), &fakes).await;
    let model = shell.model();
    make_identity(&shell).await;
    model.dispatch(Command::SetUpdateChannel(UpdateChannel::Beta));
    shows_update(&shell, &ready("2.0.0-beta.1")).await;
    model.dispatch(Command::FollowFeature(name("video")));
    shows_update(&shell, &UpdateState::UpToDate).await;

    // A feed that does not answer has not said that the feature is gone.
    releases.offline(true);
    model.dispatch(Command::CheckForUpdates);
    shows_update(&shell, &UpdateState::Failed).await;
    assert_eq!(updates(&model.snapshot()).feature, Some(name("video")));
    releases.offline(false);

    releases.delete(&feature("video"));
    model.dispatch(Command::CheckForUpdates);
    shows_update(&shell, &ready("2.0.0-beta.1")).await;
    let state = updates(&model.snapshot());
    assert_eq!((state.feature, state.channel), (None, UpdateChannel::Beta));
    settled(&shell).await;
    soon(shell.stop()).await;
    let asked = releases.asked_for("video/manifest");

    // Nobody saw it: the next start says it, on the page and once.
    let shell = start(build(), &fakes).await;
    let model = shell.model();
    shows_update(&shell, &ready("2.0.0-beta.1")).await;
    assert_eq!(updates(&model.snapshot()).feature, None);
    assert_eq!(releases.asked_for("video/manifest"), asked, "no more");
    let page = |page| Command::ShowSettingsPage(page);
    model.dispatch(Command::ShowView(View::Settings));
    model.dispatch(page(SettingsPage::AppAndNotifications));
    shows(&model, "the word about it", |state| {
        updates(state).removed == Some(name("video"))
    })
    .await;
    model.dispatch(page(SettingsPage::Profile));
    model.dispatch(page(SettingsPage::AppAndNotifications));
    settled(&shell).await;
    assert_eq!(updates(&model.snapshot()).removed, None);
    soon(shell.stop()).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_version_that_cannot_open_the_data_is_not_offered() {
    support::log_dir();
    let releases = Releases::new();
    releases.publish(&Channel::Stable, "2.0.0");
    releases.publish(&feature("video"), "2.1.0-video.1");
    let data = tempfile::tempdir().expect("a directory");
    let fakes = Fakes::new();
    let setup = releases.setup(data.path());
    let setup = built(setup, feature("video"), "2.1.0-video.1", 1);
    let shell = start(setup, &fakes).await;
    let model = shell.model();
    shows_update(&shell, &UpdateState::UpToDate).await;
    model.dispatch(Command::SetUpdateChannel(UpdateChannel::Stable));
    shows_update(&shell, &UpdateState::DataTooNew("2.0.0".to_owned())).await;
    // Not even fetched, and there is nothing to restart into.
    assert_eq!(releases.asked_for("stable/setup-2.0.0.exe"), 0);
    model.dispatch(Command::RestartToUpdate);
    settled(&shell).await;
    assert!(fakes.installer.started().is_empty());
    soon(shell.stop()).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_dialog_lists_the_features_with_a_build_for_this_system() {
    support::log_dir();
    let releases = Releases::new();
    releases.publish(&Channel::Stable, "2.0.0");
    releases.list(&[
        ("video", &["another-platform", PLATFORM]),
        ("elsewhere", &["another-platform"]),
    ]);
    let data = tempfile::tempdir().expect("a directory");
    let fakes = Fakes::new();
    let shell = start(releases.setup(data.path()), &fakes).await;
    let model = shell.model();
    shows_update(&shell, &UpdateState::UpToDate).await;
    assert_eq!(releases.asked_for("features"), 0, "only a dialog asks");

    releases.offline(true);
    model.dispatch(Command::OpenFeatures);
    shows(&model, "the failure", |state| {
        updates(state).features == Some(FeatureList::Failed)
    })
    .await;
    releases.offline(false);
    model.dispatch(Command::LoadFeatures);
    shows(&model, "the list", |state| {
        matches!(updates(state).features, Some(FeatureList::Listed(_)))
    })
    .await;
    let Some(FeatureList::Listed(rows)) = updates(&model.snapshot()).features else {
        panic!("a list");
    };
    let names: Vec<&str> = rows.iter().map(|row| row.name.as_str()).collect();
    assert_eq!(names, ["video"]);
    // The list alone installs nothing: the feature has no manifest here.
    // That it is not found is a failure, and not the end of the feature.
    model.dispatch(Command::FollowFeature(name("video")));
    shows_update(&shell, &UpdateState::Failed).await;
    assert_eq!(updates(&model.snapshot()).feature, Some(name("video")));
    releases.delete(&feature("video"));
    model.dispatch(Command::CheckForUpdates);
    shows_update(&shell, &UpdateState::UpToDate).await;
    settled(&shell).await;
    assert_eq!(updates(&model.snapshot()).feature, None);
    soon(shell.stop()).await;
}
