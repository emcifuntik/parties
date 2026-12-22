//! Starts of the client that need no server: a trial that leaves the
//! system alone, a run without shortcuts, an identity brought back from the
//! file the backup step saves, where the window opens, and a start that
//! fails.
//!
//! All of it runs on the fake services, with keys in a file, silent audio
//! and temporary data directories.

mod support;

use parties_desktop::forget::forget_identity;
use parties_desktop::paths::DataDir;
use parties_desktop::platform::KeystoreChoice;
use parties_desktop::policy::Start;
use parties_desktop::services::Services;
use parties_desktop::services::fake::Fakes;
use parties_desktop::shell::{Shell, StartError};
use parties_store::settings::{Key, Modifiers};
use parties_ui::Command;
use parties_ui::model::{self, AppSwitch, Onboarding, RestoreMethod, ShellState};
use support::{settled, setup, shows, soon, start, until};

/// Whether a notice with this text is on the window.
fn says(state: &ShellState, text: &str) -> bool {
    state.toasts.iter().any(|toast| toast.text.contains(text))
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_trial_leaves_the_system_as_it_is() {
    support::log_dir();
    let data = tempfile::tempdir().expect("a directory");
    let fakes = Fakes::new();
    // `--data-dir`, or `--no-autostart-change`: this client may not
    // register.
    let shell = start(setup(data.path(), false), &fakes).await;
    let model = shell.model();
    assert_eq!(fakes.links.registered(), 0, "no link handler");
    assert_eq!(fakes.autostart.writes(), 0, "no autostart entry");

    // The switch is the user's to set, and it is kept; the system is not
    // touched, and the window says why.
    model.dispatch(Command::SetAppSwitch(AppSwitch::StartWithSystem, true));
    shows(&model, "why it does not start with the system", |state| {
        says(state, "its own data directory")
    })
    .await;
    settled(&shell).await;
    assert!(model.app().is_on(AppSwitch::StartWithSystem));
    assert_eq!(fakes.autostart.writes(), 0);
    assert!(!fakes.autostart.enabled());
    model.dispatch(Command::SetAppSwitch(AppSwitch::StartWithSystem, false));
    settled(&shell).await;
    assert_eq!(fakes.autostart.writes(), 0);

    // Everything is under the data directory, and nowhere else.
    assert!(data.path().join("client.sqlite").is_file());
    assert!(data.path().join("logs").is_dir());
    assert!(data.path().join("keystore").is_dir());
    soon(shell.stop()).await;

    // The same switch, on a client that may register: the entry follows
    // the setting at the next start, and is taken away with it.
    let installed = Fakes::new();
    let shell = start(setup(data.path(), true), &installed).await;
    assert_eq!(installed.links.registered(), 1);
    assert_eq!(installed.autostart.writes(), 0, "the setting was left off");
    shell
        .model()
        .dispatch(Command::SetAppSwitch(AppSwitch::StartWithSystem, true));
    until("the entry", || installed.autostart.enabled()).await;
    shell
        .model()
        .dispatch(Command::SetAppSwitch(AppSwitch::StartWithSystem, false));
    until("the entry is gone", || !installed.autostart.enabled()).await;
    soon(shell.stop()).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn without_shortcuts_nothing_reads_the_keys() {
    support::log_dir();
    let data = tempfile::tempdir().expect("a directory");
    let fakes = Fakes::new();
    // `--no-hotkeys`: the services come without a keyboard.
    let services = Services {
        keys: None,
        ..fakes.services(0)
    };
    let shell = soon(Shell::start(setup(data.path(), false), services))
        .await
        .expect("the shell starts");
    let model = shell.model();
    assert!(shell.hotkeys_idle());

    // The Hotkeys page still shows the shortcuts, and a capture ends at
    // once with a word about why: the page must not wait for keys nobody
    // reads.
    assert_eq!(
        model
            .hotkeys()
            .shortcut(model::HotkeyAction::ToggleMute)
            .and_then(|shortcut| shortcut.keys.clone())
            .as_deref(),
        Some("Ctrl + Shift + M")
    );
    model.dispatch(Command::CaptureHotkey(model::HotkeyAction::ToggleMute));
    shows(&model, "the capture is over", |state| {
        state.hotkeys.capturing.is_none() && says(state, "Shortcuts are turned off")
    })
    .await;
    // Keys change nothing.
    fakes.keys.hold(Modifiers::NONE, &[Key::Mouse(4)]);
    model.dispatch(Command::SetInputMode(model::InputMode::PushToTalk));
    settled(&shell).await;
    tokio::time::sleep(std::time::Duration::from_millis(60)).await;
    assert!(!shell.talking());
    soon(shell.stop()).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_identity_comes_back_from_the_file_the_backup_saves() {
    support::log_dir();
    let temp = tempfile::tempdir().expect("a directory");
    let phrase_file = temp.path().join("phrase.txt");

    // One device: a new identity, its phrase saved as a file.
    let fakes = Fakes::new();
    let shell = start(setup(&temp.path().join("one"), false), &fakes).await;
    let model = shell.model();
    model.onboarding_name_signal().set("Mila".to_owned());
    model.dispatch(Command::CreateIdentity);
    shows(&model, "the recovery phrase", |state| {
        matches!(state.onboarding, Some(Onboarding::Backup(_)))
    })
    .await;
    *fakes.dialogs.phrase_file.lock().expect("the answer") = Some(phrase_file.clone());
    model.dispatch(Command::SaveRecoveryPhrase);
    shows(&model, "the notice that it was saved", |state| {
        says(state, "Recovery phrase saved")
    })
    .await;
    model.dispatch(Command::SetPhraseWritten(true));
    model.dispatch(Command::FinishBackup);
    let fingerprint = shows(&model, "the identity", |state| {
        state.onboarding.is_none() && !state.home.identity.fingerprint.is_empty()
    })
    .await
    .home
    .identity
    .fingerprint;
    soon(shell.stop()).await;

    // Another device: "Key file" on the restore step, and the file.
    let fakes = Fakes::new();
    let shell = start(setup(&temp.path().join("two"), false), &fakes).await;
    let model = shell.model();
    model.dispatch(Command::ShowRestore);
    model.dispatch(Command::SetRestoreMethod(RestoreMethod::KeyFile));

    // A file that holds no phrase: a word about it, and nothing changes.
    let other = temp.path().join("other.txt");
    std::fs::write(
        &other,
        "twelve words that are not a recovery phrase at all, sorry\n",
    )
    .expect("written");
    *fakes.dialogs.key_file.lock().expect("the answer") = Some(other);
    model.dispatch(Command::ChooseKeyFile);
    shows(&model, "the notice about the file", |state| {
        says(state, "does not hold a recovery phrase")
    })
    .await;
    // A file that is far too long is not read as one either.
    let long = temp.path().join("long.txt");
    std::fs::write(&long, "abandon ".repeat(4096)).expect("written");
    *fakes.dialogs.key_file.lock().expect("the answer") = Some(long);
    model.dispatch(Command::ChooseKeyFile);
    until("the third dialog", || fakes.dialogs.asked().len() == 2).await;
    // A dialog the user closes.
    model.dispatch(Command::ChooseKeyFile);
    until("the fourth dialog", || fakes.dialogs.asked().len() == 3).await;
    assert!(matches!(
        model.snapshot().onboarding,
        Some(Onboarding::Restore(ref restore)) if restore.method == RestoreMethod::KeyFile
    ));

    // The file the backup saved: its words go into the boxes of the
    // phrase, and the user restores from there.
    *fakes.dialogs.key_file.lock().expect("the answer") = Some(phrase_file.clone());
    model.dispatch(Command::ChooseKeyFile);
    let words = std::fs::read_to_string(&phrase_file).expect("readable");
    let words = words.trim().to_owned();
    until("the words in the boxes", || {
        model.onboarding_phrase_signal().get_untracked() == words
    })
    .await;
    shows(&model, "the phrase step", |state| {
        matches!(
            state.onboarding,
            Some(Onboarding::Restore(ref restore)) if restore.method == RestoreMethod::Phrase
        )
    })
    .await;
    // The first press shows the key of the words; the second restores it.
    model.dispatch(Command::RestoreIdentity);
    shows(&model, "the key of the phrase", |state| {
        matches!(
            state.onboarding,
            Some(Onboarding::Restore(ref restore)) if restore.found().is_some()
        )
    })
    .await;
    model.dispatch(Command::RestoreIdentity);
    let restored = shows(&model, "the identity is back", |state| {
        state.onboarding.is_none() && !state.home.identity.fingerprint.is_empty()
    })
    .await;
    assert_eq!(restored.home.identity.fingerprint, fingerprint);
    soon(shell.stop()).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_window_opens_where_it_was_and_hides_only_when_the_system_started_it() {
    support::log_dir();
    let data = tempfile::tempdir().expect("a directory");
    let fakes = Fakes::new();
    let shell = start(setup(data.path(), false), &fakes).await;
    assert_eq!(shell.window_place(), None, "a first run has no place");
    assert!(!shell.starts_hidden());
    shell
        .model()
        .dispatch(Command::SetAppSwitch(AppSwitch::StartMinimised, true));
    settled(&shell).await;
    shell.window_moved(10, 20);
    shell.window_moved(300, 200);
    shell.window_resized(1440, 900);
    soon(shell.stop()).await;

    // Started by hand: the window is shown, where it was.
    let shell = start(setup(data.path(), false), &fakes).await;
    assert_eq!(shell.window_place(), Some((300, 200)));
    shell.set_tray_available(true);
    assert!(!shell.starts_hidden(), "the user started it");
    // It moves to a monitor that is then unplugged (the fake screen is
    // 1920 by 1080 at the origin).
    shell.window_moved(-1500, 100);
    soon(shell.stop()).await;

    // Started by the system, with the setting on and a tray icon: hidden.
    let by_system = Start {
        by_system: true,
        with_link: false,
    };
    let mut at_sign_in = setup(data.path(), false);
    at_sign_in.start = by_system;
    let shell = start(at_sign_in.clone(), &fakes).await;
    assert_eq!(
        shell.window_place(),
        None,
        "a place that is on no screen is not gone back to"
    );
    assert!(!shell.starts_hidden(), "no tray icon yet");
    shell.set_tray_available(true);
    assert!(shell.starts_hidden());
    // Hiding is a job for the window's thread.
    assert!(fakes.window.visible());
    shell.hide_window();
    assert!(!fakes.window.visible());
    soon(shell.stop()).await;

    // The same start with a link to open shows its window.
    at_sign_in.start = Start {
        by_system: true,
        with_link: true,
    };
    let shell = start(at_sign_in, &fakes).await;
    shell.set_tray_available(true);
    assert!(!shell.starts_hidden());
    soon(shell.stop()).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn jobs_wait_for_the_windows_thread_while_there_is_a_window() {
    support::log_dir();
    let data = tempfile::tempdir().expect("a directory");
    let fakes = Fakes::new();
    let shell = start(setup(data.path(), false), &fakes).await;

    // A window is open: its thread is woken, and runs the job when it
    // gets to it.
    let woken = std::sync::Arc::new(std::sync::atomic::AtomicU32::new(0));
    shell.window_started({
        let woken = std::sync::Arc::clone(&woken);
        std::sync::Arc::new(move || {
            woken.fetch_add(1, std::sync::atomic::Ordering::AcqRel);
        })
    });
    shell.hide_window();
    assert_eq!(woken.load(std::sync::atomic::Ordering::Acquire), 1);
    assert!(
        fakes.window.visible(),
        "not before the window's thread runs"
    );
    shell.run_ui();
    assert!(!fakes.window.visible());

    // The window is gone: what waited runs, and what comes later runs
    // where it is asked for.
    assert_eq!(
        shell.handover(parties_desktop::instance::Handover::Activate),
        parties_desktop::instance::Answer::Taken
    );
    assert!(!fakes.window.visible(), "it waits for the window's thread");
    shell.window_closed();
    assert!(fakes.window.visible(), "the job ran when the window went");
    // A client whose window closed is ending: a start is told that it
    // took nothing, and waits to run itself.
    assert_eq!(
        shell.handover(parties_desktop::instance::Handover::Activate),
        parties_desktop::instance::Answer::Leaving
    );
    shell.hide_window();
    assert!(!fakes.window.visible());
    soon(shell.stop()).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_database_that_is_not_one_stops_the_start_and_is_left_alone() {
    let data = tempfile::tempdir().expect("a directory");
    let database = data.path().join("client.sqlite");
    let garbage = "this is not a client database\n".repeat(200);
    std::fs::write(&database, &garbage).expect("written");
    let fakes = Fakes::new();
    let failed = soon(Shell::start(setup(data.path(), true), fakes.services(0)))
        .await
        .expect_err("the start fails");
    assert!(matches!(failed, StartError::Store(_)), "{failed}");
    assert_eq!(
        std::fs::read_to_string(&database).expect("readable"),
        garbage
    );
    // Nothing of the system was touched on the way.
    assert_eq!(fakes.links.registered(), 0);
    assert_eq!(fakes.autostart.writes(), 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_installer_turns_the_start_with_the_system_on() {
    support::log_dir();
    let data = tempfile::tempdir().expect("a directory");
    let fakes = Fakes::new();
    let mut chosen = setup(data.path(), true);
    chosen.start_with_system = true;
    let shell = start(chosen, &fakes).await;
    assert!(shell.model().app().is_on(AppSwitch::StartWithSystem));
    assert!(fakes.autostart.enabled(), "the entry follows the setting");
    soon(shell.stop()).await;

    // It is the user's setting from then on.
    let shell = start(setup(data.path(), true), &fakes).await;
    assert!(shell.model().app().is_on(AppSwitch::StartWithSystem));
    soon(shell.stop()).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_uninstaller_can_have_the_identity_removed() {
    support::log_dir();
    let temp = tempfile::tempdir().expect("a directory");
    let data = DataDir::custom(temp.path().join("data"));
    // Where there is nothing, nothing is made.
    forget_identity(&data, &KeystoreChoice::File).expect("nothing to do");
    assert!(!data.root().exists());

    let fakes = Fakes::new();
    let shell = start(setup(data.root(), false), &fakes).await;
    let model = shell.model();
    model.onboarding_name_signal().set("Mila".to_owned());
    model.dispatch(Command::CreateIdentity);
    shows(&model, "the recovery phrase", |state| {
        matches!(state.onboarding, Some(Onboarding::Backup(_)))
    })
    .await;
    settled(&shell).await;
    soon(shell.stop()).await;
    let keys = || {
        std::fs::read_dir(data.keystore())
            .expect("the keystore")
            .count()
    };
    assert!(keys() > 0, "the identity has a key");

    forget_identity(&data, &KeystoreChoice::File).expect("removed");
    assert_eq!(keys(), 0);
    let shell = start(setup(data.root(), false), &fakes).await;
    assert!(
        shell.model().snapshot().onboarding.is_some(),
        "there is no identity any more"
    );
    soon(shell.stop()).await;
}
