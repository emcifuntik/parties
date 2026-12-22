//! The updater in a running shell: what the window shows, when an
//! installer is started and when it is not.
//!
//! The feed is in memory, the releases are signed with a key made for the
//! test, the installer is a fake that only remembers that it was started,
//! and the downloads go into a temporary data directory.

mod support;

use std::collections::BTreeMap;
use std::io::{Cursor, Read};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

use parties_desktop::instance::{Answer, Handover};
use parties_desktop::services::fake::Fakes;
use parties_desktop::shell::{Setup, Shell};
use parties_desktop::updates::{Pace, UpdateSetup};
use parties_ui::Command;
use parties_ui::model::{Onboarding, Prompt, ShellState, UpdateChannel, UpdateState, View};
use parties_update::feed::{Feed, FeedError};
use parties_update::{Channel, Manifest, Package, ReleaseSecret, SignedAt, parse_version};
use sha2::{Digest as _, Sha256};
use support::scripted::ScriptedServer;
use support::{TestServer, Wire, settled, setup, shows, soon, start, until};

const PLATFORM: &str = "test-platform";

/// A feed in memory. Without a network it fails every request.
#[derive(Default)]
struct Shelf {
    files: Mutex<BTreeMap<String, Vec<u8>>>,
    fetched: Mutex<Vec<String>>,
    offline: AtomicBool,
}

impl Feed for Shelf {
    fn open(&self, name: &str) -> Result<Box<dyn Read + Send>, FeedError> {
        self.fetched.lock().expect("the list").push(name.to_owned());
        if self.offline.load(Ordering::Acquire) {
            return Err(FeedError::Status(503));
        }
        let files = self.files.lock().expect("the files");
        let bytes = files.get(name).ok_or(FeedError::Status(404))?;
        Ok(Box::new(Cursor::new(bytes.clone())))
    }
}

struct Releases {
    shelf: Arc<Shelf>,
    secret: ReleaseSecret,
}

impl Releases {
    fn new() -> Self {
        Self {
            shelf: Arc::default(),
            secret: ReleaseSecret::generate().expect("a key"),
        }
    }

    fn publish(&self, channel: Channel, version: &str) {
        let bytes = format!("the installer of {version}").into_bytes();
        let name = format!("setup-{version}.exe");
        let manifest = Manifest {
            channel,
            signed: SignedAt::of(SystemTime::now()).expect("a moment"),
            version: parse_version(version).expect("a version"),
            rollout: 100,
            packages: vec![Package {
                platform: PLATFORM.to_owned(),
                size: bytes.len() as u64,
                sha256: Sha256::digest(&bytes).into(),
                name: name.clone(),
            }],
        };
        let sealed = manifest.seal(&self.secret).expect("sealed");
        let mut files = self.shelf.files.lock().expect("the files");
        files.insert(channel.manifest_name(), sealed);
        files.insert(name, bytes);
    }

    fn offline(&self, offline: bool) {
        self.shelf.offline.store(offline, Ordering::Release);
    }

    fn fetched(&self) -> usize {
        self.shelf.fetched.lock().expect("the list").len()
    }

    /// A start of version 2.0.0 with this feed.
    fn setup(&self, data: &Path) -> Setup {
        Setup {
            updates: Some(UpdateSetup {
                feed: self.shelf.clone(),
                key: self.secret.public(),
                publisher: None,
                version: parse_version("2.0.0").expect("a version"),
                platform: PLATFORM.to_owned(),
                // One check at the start; the others are asked for.
                pace: Pace {
                    first: Duration::ZERO,
                    period: Duration::from_secs(3600),
                    retry: Duration::from_secs(3600),
                },
            }),
            ..setup(data, false)
        }
    }
}

fn state_of(state: &ShellState) -> Option<&UpdateState> {
    state.app.updates.as_ref().map(|updates| &updates.state)
}

async fn shows_update(shell: &Shell, wanted: &UpdateState) {
    shows(&shell.model(), &format!("{wanted:?}"), |state| {
        state_of(state) == Some(wanted)
    })
    .await;
}

fn ready(version: &str) -> UpdateState {
    UpdateState::Ready(version.to_owned())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_client_without_an_updater_says_nothing_about_updates() {
    support::log_dir();
    let data = tempfile::tempdir().expect("a directory");
    let fakes = Fakes::new();
    let shell = start(setup(data.path(), false), &fakes).await;
    let model = shell.model();
    assert_eq!(model.snapshot().app.updates, None);
    model.dispatch(Command::CheckForUpdates);
    model.dispatch(Command::RestartToUpdate);
    settled(&shell).await;
    assert_eq!(model.snapshot().app.updates, None);
    assert!(fakes.installer.started().is_empty());
    assert!(!data.path().join("updates").exists());
    soon(shell.stop()).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_update_is_fetched_and_waits_for_the_user() {
    support::log_dir();
    let releases = Releases::new();
    releases.publish(Channel::Stable, "2.0.1");
    let data = tempfile::tempdir().expect("a directory");
    let fakes = Fakes::new();
    let shell = start(releases.setup(data.path()), &fakes).await;
    let model = shell.model();
    shows_update(&shell, &ready("2.0.1")).await;
    assert!(fakes.installer.started().is_empty(), "nobody asked for it");
    assert!(!fakes.window.has_quit());

    // The user says when. The installer gets the update and a log, and
    // the client ends for it.
    model.dispatch(Command::RestartToUpdate);
    until("the client ends", || {
        shell.run_ui();
        fakes.window.has_quit()
    })
    .await;
    let started = fakes.installer.started();
    let [(program, args)] = &started[..] else {
        panic!("one installer: {started:?}");
    };
    let updates = data.path().join("updates");
    assert!(program.starts_with(&updates), "{program:?}");
    assert_eq!(
        std::fs::read(program).expect("readable"),
        b"the installer of 2.0.1"
    );
    assert_eq!(
        args[..],
        [
            "--update".into(),
            "--log".into(),
            updates.join("setup.log").into_os_string()
        ]
    );
    soon(shell.stop()).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_update_that_is_ready_outlives_a_check_that_fails() {
    support::log_dir();
    let releases = Releases::new();
    releases.offline(true);
    let data = tempfile::tempdir().expect("a directory");
    let fakes = Fakes::new();
    let shell = start(releases.setup(data.path()), &fakes).await;
    let model = shell.model();
    shows_update(&shell, &UpdateState::Failed).await;

    // A check the user asks for, with nothing newer, and then something.
    releases.offline(false);
    releases.publish(Channel::Stable, "2.0.0");
    model.dispatch(Command::CheckForUpdates);
    shows_update(&shell, &UpdateState::UpToDate).await;
    releases.publish(Channel::Stable, "2.0.1");
    model.dispatch(Command::CheckForUpdates);
    shows_update(&shell, &ready("2.0.1")).await;

    releases.offline(true);
    let before = releases.fetched();
    model.dispatch(Command::CheckForUpdates);
    until("the check that fails", || releases.fetched() > before).await;
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(state_of(&model.snapshot()), Some(&ready("2.0.1")));
    soon(shell.stop()).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_channel_is_the_users_and_is_kept() {
    support::log_dir();
    let releases = Releases::new();
    releases.publish(Channel::Stable, "2.0.0");
    releases.publish(Channel::Beta, "2.1.0-beta.1");
    let data = tempfile::tempdir().expect("a directory");
    let fakes = Fakes::new();
    let shell = start(releases.setup(data.path()), &fakes).await;
    shows_update(&shell, &UpdateState::UpToDate).await;
    shell
        .model()
        .dispatch(Command::SetUpdateChannel(UpdateChannel::Beta));
    shows_update(&shell, &ready("2.1.0-beta.1")).await;
    settled(&shell).await;
    soon(shell.stop()).await;

    // The next start asks the same channel, and finds the file it has.
    let shell = start(releases.setup(data.path()), &fakes).await;
    shows_update(&shell, &ready("2.1.0-beta.1")).await;
    let fetched = releases.shelf.fetched.lock().expect("the list").clone();
    assert_eq!(
        fetched
            .iter()
            .filter(|name| name.as_str() == "setup-2.1.0-beta.1.exe")
            .count(),
        1
    );
    // Back on stable, the test version is not offered any more, even
    // while the feed does not answer.
    releases.offline(true);
    let model = shell.model();
    model.dispatch(Command::SetUpdateChannel(UpdateChannel::Stable));
    shows_update(&shell, &UpdateState::Failed).await;
    releases.offline(false);
    model.dispatch(Command::CheckForUpdates);
    shows_update(&shell, &UpdateState::UpToDate).await;
    soon(shell.stop()).await;
}

/// Presses the button, and waits for the reason nothing was started.
async fn refused(shell: &Shell, fakes: &Fakes, reason: &str) {
    shell.model().dispatch(Command::RestartToUpdate);
    shows(&shell.model(), reason, |state| {
        state.toasts.iter().any(|toast| toast.text.contains(reason))
    })
    .await;
    shell.run_ui();
    assert!(fakes.installer.started().is_empty());
    assert!(!fakes.window.has_quit(), "the client stays");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_file_that_changed_on_the_disk_is_not_started() {
    support::log_dir();
    let releases = Releases::new();
    releases.publish(Channel::Stable, "2.0.1");
    let data = tempfile::tempdir().expect("a directory");
    let fakes = Fakes::new();
    let shell = start(releases.setup(data.path()), &fakes).await;
    shows_update(&shell, &ready("2.0.1")).await;

    let folder = data.path().join("updates").join("2.0.1");
    let file = std::fs::read_dir(&folder)
        .expect("the folder of the version")
        .next()
        .expect("the package")
        .expect("readable")
        .path();
    std::fs::write(&file, b"the installer of 6.6.6").expect("written");
    refused(&shell, &fakes, "damaged").await;

    // It is fetched again, and what the feed has is what is started.
    shows_update(&shell, &ready("2.0.1")).await;
    until("the file is whole again", || {
        std::fs::read(&file).is_ok_and(|bytes| bytes == b"the installer of 2.0.1")
    })
    .await;
    soon(shell.stop()).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_build_that_expects_a_publisher_starts_nobody_elses_installer() {
    support::log_dir();
    let releases = Releases::new();
    releases.publish(Channel::Stable, "2.0.1");
    let data = tempfile::tempdir().expect("a directory");
    let fakes = Fakes::new();
    let mut setup = releases.setup(data.path());
    if let Some(updates) = &mut setup.updates {
        updates.publisher = Some("Parties".to_owned());
    }
    let shell = start(setup, &fakes).await;
    shows_update(&shell, &ready("2.0.1")).await;
    refused(&shell, &fakes, "publisher").await;
    let signer = |name: &str| {
        *fakes.installer.signed_by.lock().expect("the name") = Some(name.to_owned());
    };
    signer("Somebody else");
    refused(&shell, &fakes, "publisher").await;

    // The right name, and a system that does not start it.
    signer("Parties");
    fakes.installer.refuses.store(true, Ordering::Release);
    refused(&shell, &fakes, "could not be started").await;
    fakes.installer.refuses.store(false, Ordering::Release);
    shell.model().dispatch(Command::RestartToUpdate);
    until("the installer", || fakes.installer.started().len() == 1).await;
    soon(shell.stop()).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_folder_the_user_may_not_change_is_explained() {
    support::log_dir();
    let releases = Releases::new();
    releases.publish(Channel::Stable, "2.0.1");
    let data = tempfile::tempdir().expect("a directory");
    let fakes = Fakes::new();
    let shell = start(releases.setup(data.path()), &fakes).await;
    shows_update(&shell, &ready("2.0.1")).await;
    // What the last update left was removed once, before the first check.
    let cleaned = || fakes.installer.cleaned.lock().expect("the list").clone();
    assert_eq!(cleaned(), [data.path().join("updates")]);

    // Any other failure does not send the user to look at their folders.
    fakes.installer.refuses.store(true, Ordering::Release);
    refused(&shell, &fakes, "could not be started").await;
    let speaks_of_a_folder = |state: &ShellState| {
        let mut toasts = state.toasts.iter();
        toasts.any(|toast| toast.text.contains("folder"))
    };
    assert!(!speaks_of_a_folder(&shell.model().snapshot()));
    fakes.installer.refuses.store(false, Ordering::Release);

    fakes.installer.locked_folder.store(true, Ordering::Release);
    refused(&shell, &fakes, "move it to a folder of your own").await;
    let state = shell.model().snapshot();
    let mut toasts = state.toasts.iter();
    let reason = toasts.find(|toast| toast.text.contains("folder"));
    // What a notice has room for (`parties_ui::components::notices`).
    assert!(reason.is_some_and(|toast| toast.text.chars().count() <= 3 * 44));
    // The update stays ready, and the client can go on and try again.
    assert_eq!(state_of(&shell.model().snapshot()), Some(&ready("2.0.1")));
    fakes
        .installer
        .locked_folder
        .store(false, Ordering::Release);
    let before = releases.fetched();
    shell.model().dispatch(Command::CheckForUpdates);
    until("another check", || releases.fetched() > before).await;
    shell.model().dispatch(Command::RestartToUpdate);
    until("the installation", || fakes.installer.started().len() == 1).await;
    assert_eq!(cleaned().len(), 1, "never while something may be installed");
    soon(shell.stop()).await;
}

/// Makes an identity in `shell` and joins the party behind `link`.
async fn join_a_party(shell: &Shell, link: &str) {
    let model = shell.model();
    model.onboarding_name_signal().set("Mila".to_owned());
    model.dispatch(Command::CreateIdentity);
    shows(&model, "the recovery phrase", |state| {
        matches!(state.onboarding, Some(Onboarding::Backup(_)))
    })
    .await;
    model.dispatch(Command::SetPhraseWritten(true));
    model.dispatch(Command::FinishBackup);
    shell.open_link(link.to_owned());
    shows(&model, "the join dialog", |state| state.join.is_some()).await;
    until("the link in the dialog", || {
        model.join_code_dialog_signal().get_untracked() == link
    })
    .await;
    model.dispatch(Command::ContinueJoin);
    shows(&model, "the party", |state| {
        matches!(state.switcher.view, View::Party(_)) && !state.voice_rooms.is_empty()
    })
    .await;
}

/// Joins the first voice room of the party.
async fn join_a_room(shell: &Shell) {
    let model = shell.model();
    model.dispatch(Command::JoinRoom(model.snapshot().voice_rooms[0].id));
    shows(&model, "the user in the room", |state| {
        state.me.room.is_some()
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_call_is_ended_by_the_user_alone() {
    support::log_dir();
    let server_dir = tempfile::tempdir().expect("a directory");
    let server = TestServer::start(server_dir.path());
    let mut owner = Wire::claim(&server, 1).await;
    let link = server.link(&owner.create_code().await);
    let releases = Releases::new();
    releases.publish(Channel::Stable, "2.0.1");
    let data = tempfile::tempdir().expect("a directory");
    let fakes = Fakes::new();
    let shell = start(releases.setup(data.path()), &fakes).await;
    let model = shell.model();
    join_a_party(&shell, &link).await;
    shows_update(&shell, &ready("2.0.1")).await;

    // The user asks for the update outside a call, and joins one while it
    // is being installed: nobody asked them about that call.
    let says = |text: &'static str| {
        shows(&model, text, move |state| {
            state.toasts.iter().any(|toast| toast.text.contains(text))
        })
    };
    fakes.installer.held.store(true, Ordering::Release);
    model.dispatch(Command::RestartToUpdate);
    until("the installation", || fakes.installer.is_busy()).await;
    says("is being installed").await;
    join_a_room(&shell).await;
    fakes.installer.held.store(false, Ordering::Release);
    says("You joined a voice room").await;
    settled(&shell).await;
    shell.run_ui();
    assert!(fakes.installer.started().is_empty());
    assert!(!fakes.window.has_quit(), "the call goes on");
    let state = model.snapshot();
    assert!(state.me.room.is_some());
    assert_eq!(state_of(&state), Some(&ready("2.0.1")));

    // An installer the user started by hand is told to wait.
    assert_eq!(shell.handover(Handover::Close), Answer::Busy);
    // The button asks first.
    model.dispatch(Command::RestartToUpdate);
    shows(&model, "the question", |state| {
        matches!(state.prompt, Some(Prompt::Confirm(_)))
    })
    .await;
    settled(&shell).await;
    shell.run_ui();
    assert!(fakes.installer.started().is_empty());
    assert!(!fakes.window.has_quit());

    model.dispatch(Command::AcceptPrompt);
    until("the client ends", || {
        shell.run_ui();
        fakes.window.has_quit()
    })
    .await;
    assert_eq!(fakes.installer.started().len(), 1);
    soon(shell.stop()).await;
    server.shutdown().await;
}

/// The server has let the user into the room, and has not said yet that they
/// are in it: the window shows no room, and asks about the call.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn who_agreed_to_leave_a_room_that_is_not_on_show_yet_has_agreed() {
    support::log_dir();
    let server = ScriptedServer::start();
    let releases = Releases::new();
    releases.publish(Channel::Stable, "2.0.1");
    let data = tempfile::tempdir().expect("a directory");
    let fakes = Fakes::new();
    let shell = start(releases.setup(data.path()), &fakes).await;
    let model = shell.model();
    let link = server.link.clone();
    join_a_party(&shell, &link).await;
    let mut session = server.session().await;
    shows_update(&shell, &ready("2.0.1")).await;

    model.dispatch(Command::JoinRoom(model.snapshot().voice_rooms[0].id));
    session.let_into_the_room().await;
    let core = shell.core().expect("the shell is running");
    until("the call", || core.is_in_call()).await;
    assert!(model.snapshot().me.room.is_none());
    assert_eq!(shell.handover(Handover::Close), Answer::Busy);

    fakes.installer.held.store(true, Ordering::Release);
    model.dispatch(Command::RestartToUpdate);
    shows(&model, "the question", |state| {
        matches!(state.prompt, Some(Prompt::Confirm(_)))
    })
    .await;
    model.dispatch(Command::AcceptPrompt);
    until("the installation", || fakes.installer.is_busy()).await;
    // The room shows while the update is being installed. It is the one the
    // user was asked about, and not one they joined since.
    session.say_who_is_in_the_room().await;
    shows(&model, "the room", |state| state.me.room.is_some()).await;
    fakes.installer.held.store(false, Ordering::Release);
    until("the client ends", || {
        shell.run_ui();
        fakes.window.has_quit()
    })
    .await;
    assert_eq!(fakes.installer.started().len(), 1);
    drop(core);
    soon(shell.stop()).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_installer_asks_a_client_outside_a_call_to_close() {
    support::log_dir();
    let data = tempfile::tempdir().expect("a directory");
    let fakes = Fakes::new();
    let shell = start(setup(data.path(), false), &fakes).await;
    shell.window_started(Arc::new(|| {}));
    assert_eq!(shell.handover(Handover::Close), Answer::Taken);
    shell.run_ui();
    assert!(fakes.window.has_quit());
    soon(shell.stop()).await;
}
