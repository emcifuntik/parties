//! Starts of the client that need no server: the first run and its import,
//! a trial that leaves the system alone, a run without shortcuts, an
//! identity brought back from the file the backup step saves, where the
//! window opens, and a start that fails.
//!
//! All of it runs on the fake services, with keys in a file, silent audio
//! and temporary data directories.

mod support;

use std::path::Path;

use parties_desktop::policy::Start;
use parties_desktop::services::Services;
use parties_desktop::services::fake::Fakes;
use parties_desktop::shell::{Shell, StartError, first_run_import};
use parties_store::settings::{Key, Modifiers};
use parties_store::{MemoryKeystore, Store, Timestamp};
use parties_ui::Command;
use parties_ui::model::{self, AppSwitch, Onboarding, RestoreMethod, ShellState};
use support::{settled, setup, shows, soon, start, until};

/// Whether a notice with this text is on the window.
fn says(state: &ShellState, text: &str) -> bool {
    state.toasts.iter().any(|toast| toast.text.contains(text))
}

/// A database as the 1.x client leaves it, with one saved server and no
/// identity (`client/src/settings.cpp`; the tables are the ones
/// `parties_store::v1` reads).
fn v1_database(path: &Path) {
    let conn = rusqlite::Connection::open(path).expect("a database");
    conn.execute_batch(
        "CREATE TABLE identity (id INTEGER PRIMARY KEY CHECK (id = 1), seed_phrase TEXT NOT NULL,
                                public_key BLOB NOT NULL, secret_key BLOB NOT NULL);
         CREATE TABLE tofu_certs (host TEXT NOT NULL, port INTEGER NOT NULL,
                                  fingerprint TEXT NOT NULL, PRIMARY KEY (host, port));
         CREATE TABLE saved_servers (id INTEGER PRIMARY KEY AUTOINCREMENT, name TEXT NOT NULL,
                                     host TEXT NOT NULL, port INTEGER NOT NULL DEFAULT 7800,
                                     fingerprint TEXT NOT NULL DEFAULT '',
                                     last_username TEXT NOT NULL DEFAULT '', UNIQUE(host, port));
         CREATE TABLE preferences (key TEXT PRIMARY KEY, value TEXT NOT NULL);
         INSERT INTO saved_servers (name, host, port) VALUES ('Old Haunt', 'old.example', 7800);
         INSERT INTO preferences (key, value) VALUES ('audio.ptt_delay', '350');",
    )
    .expect("the tables of 1.x");
}

#[test]
fn a_1x_database_is_imported_once_on_a_first_run() {
    let temp = tempfile::tempdir().expect("a directory");
    let old = temp.path().join("parties_client.db");
    v1_database(&old);
    let before = std::fs::read(&old).expect("readable");
    let notes = temp.path().join("notes.txt");
    std::fs::write(&notes, "not a database at all\n".repeat(60)).expect("written");
    let missing = temp.path().join("missing.db");
    let candidates = [missing.clone(), notes, old.clone()];

    let keystore = MemoryKeystore::new();
    let now = Timestamp::from_unix_millis(1_780_000_000_000);
    let mut store = Store::open(temp.path().join("client.sqlite")).expect("a new database");
    let report = first_run_import(&mut store, &keystore, &candidates, now)
        .expect("imported")
        .expect("a 1.x database was found");
    assert!(!report.entries().is_empty());
    let parties = store.parties().expect("readable");
    assert_eq!(parties.len(), 1);
    assert_eq!(parties[0].name, "Old Haunt");
    assert_eq!(store.v1_import_time().expect("readable"), Some(now));
    assert!(keystore.is_empty(), "the 1.x database had no identity");

    // The 1.x file is as it was, and a file that is not there was not made.
    assert_eq!(std::fs::read(&old).expect("readable"), before);
    assert!(!missing.exists());
    // Never twice.
    assert!(
        first_run_import(&mut store, &keystore, &candidates, now)
            .expect("looked")
            .is_none()
    );
    assert_eq!(store.parties().expect("readable").len(), 1);
}

#[test]
fn nothing_is_imported_into_a_client_that_is_in_use_or_from_nothing() {
    let temp = tempfile::tempdir().expect("a directory");
    let old = temp.path().join("parties_client.db");
    v1_database(&old);
    let keystore = MemoryKeystore::new();
    let now = Timestamp::from_unix_millis(1_780_000_000_000);

    // No candidate is a 1.x database: a plain first run.
    let mut empty = Store::open(temp.path().join("empty.sqlite")).expect("a new database");
    let none: [std::path::PathBuf; 0] = [];
    assert!(
        first_run_import(&mut empty, &keystore, &none, now)
            .expect("looked")
            .is_none()
    );
    assert!(
        first_run_import(&mut empty, &keystore, &[temp.path().to_owned()], now)
            .expect("looked")
            .is_none(),
        "a folder is not a database"
    );
    assert_eq!(empty.v1_import_time().expect("readable"), None);

    // A client that already has a party is not a first run.
    let mut used = Store::open(temp.path().join("used.sqlite")).expect("a new database");
    let address = parties_store::PartyAddress::new(
        parties_identity::Host::parse("voice.example.org").expect("a host"),
        7800,
    )
    .expect("an address");
    used.add_party(&parties_store::NewParty::new(address, "Night Shift"), now)
        .expect("added");
    assert!(
        first_run_import(&mut used, &keystore, &[old], now)
            .expect("looked")
            .is_none()
    );
    assert_eq!(used.parties().expect("readable").len(), 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_client_starts_with_what_1x_left() {
    support::log_dir();
    let temp = tempfile::tempdir().expect("a directory");
    let old = temp.path().join("parties_client.db");
    v1_database(&old);
    let data = temp.path().join("data");
    let fakes = Fakes::new();
    let mut first = setup(&data, false);
    first.v1_candidates = vec![old.clone()];
    let shell = start(first.clone(), &fakes).await;
    let state = shell.model().snapshot();
    assert_eq!(state.home.parties.len(), 1);
    assert_eq!(state.home.parties[0].name, "Old Haunt");
    assert!(
        matches!(state.onboarding, Some(Onboarding::Create(_))),
        "1.x had no identity: the first run asks for one"
    );
    soon(shell.stop()).await;

    // A second start does not import again.
    let shell = start(first, &Fakes::new()).await;
    assert_eq!(shell.model().snapshot().home.parties.len(), 1);
    soon(shell.stop()).await;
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
    shell.handover(parties_desktop::instance::Handover::Activate);
    assert!(!fakes.window.visible(), "it waits for the window's thread");
    shell.window_closed();
    assert!(fakes.window.visible(), "the job ran when the window went");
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
