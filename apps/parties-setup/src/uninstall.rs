//! Removing the client.
//!
//! What goes is what an installer put there, and nothing by guess: the
//! files its record names, the entries of the registry that still point to
//! this client, the shortcut, the downloads of updates. The folder goes
//! when nothing else is in it. The user's data (their identity, the
//! parties they are in, the settings) stays, unless they said otherwise.
//!
//! The entry of "Installed apps" and the record go last, so that a removal
//! that was interrupted can be started again.

use std::fs;
use std::io;
use std::path::Path;
use std::time::Duration;

use parties_update::desktop::{
    APP_USER_MODEL_KEY, CLIENT_EXE, FORGET_IDENTITY_OPTION, RECORD_FILE, RUN_KEY, RUN_VALUE,
    Record, SCHEME_COMMAND_KEY, SCHEME_KEY, SHORTCUT_FILE, UNINSTALL_EXE, UNINSTALL_KEY,
    UPDATES_DIR, autostart_command, link_command,
};

use crate::install::{remove_file, remove_unplaced};
use crate::system::{StillRuns, System, lock_folder};
use crate::texts::msg;

/// Why nothing was removed.
#[derive(Debug, thiserror::Error)]
pub enum UninstallError {
    /// There is no client an installer put there.
    #[error("{}", msg::error_not_installed())]
    NotInstalled,
    /// An installer is at work.
    #[error("{}", msg::error_busy())]
    Busy,
    /// The client did not close.
    #[error("{}", msg::error_running())]
    Running(StillRuns),
    /// The disk.
    #[error("{}", msg::error_because(msg::disk_folder_unreadable(), &.0.to_string()))]
    Disk(#[source] io::Error),
}

/// Removes the client, and with `remove_data` everything the user has in
/// it. Returns what is left behind and why.
///
/// # Errors
///
/// An [`UninstallError`]: nothing was removed then.
pub fn uninstall(
    system: &System<'_>,
    remove_data: bool,
    limit: Duration,
) -> Result<Vec<String>, UninstallError> {
    let folders = system.folders;
    let log = system.log;
    let folder = &folders.install;
    let Some(record) = Record::of(folder) else {
        // The rest of a client whose folder somebody deleted.
        let _ = system.registry.remove_key(UNINSTALL_KEY);
        return Err(UninstallError::NotInstalled);
    };
    let lock = lock_folder(folder)
        .map_err(UninstallError::Disk)?
        .ok_or(UninstallError::Busy)?;
    let client = folder.join(CLIENT_EXE);
    system
        .wait_until_free(&client, limit)
        .map_err(UninstallError::Disk)?
        .map_err(UninstallError::Running)?;

    let mut left = Vec::new();
    let mut check = |what: &str, done: io::Result<()>| {
        if let Err(error) = done {
            log(&format!("that failed: {error:?}"));
            left.push(msg::error_because(what, &error.to_string()));
        }
    };
    if remove_data && client.exists() {
        // The key of the identity is in the credential store of Windows,
        // under a name only the client's database knows.
        log("removing the identity");
        let forgotten = system
            .programs
            .run(&client, &[FORGET_IDENTITY_OPTION])
            .and_then(|done| {
                done.then_some(())
                    .ok_or_else(|| io::Error::other(msg::left_client_refused()))
            });
        check(msg::left_identity(), forgotten);
    }
    log("removing the shortcut");
    check(
        msg::left_shortcut(),
        remove_file(&folders.start_menu.join(SHORTCUT_FILE)),
    );
    log("removing the entries of the registry");
    check(msg::left_registry(), unregister(system, &client));
    let others = record.files.iter().filter(|name| *name != UNINSTALL_EXE);
    for name in others {
        log(&format!("removing {name}"));
        check(name, remove_file(&folder.join(name)));
    }
    remove_unplaced(folder);
    if remove_data {
        log("removing the data of the user");
        check(msg::left_data(), remove_folder(&folders.data));
    } else {
        log("removing the downloads");
        check(
            msg::left_downloads(),
            remove_folder(&folders.data.join(UPDATES_DIR)),
        );
    }
    log("removing the entry of the installed apps");
    check(msg::left_list(), system.registry.remove_key(UNINSTALL_KEY));
    log("removing the program that did this");
    check(
        msg::left_program(),
        remove_own(&folder.join(UNINSTALL_EXE), &folders.temp),
    );
    log("removing the record");
    check(msg::left_record(), remove_file(&folder.join(RECORD_FILE)));
    drop(lock);
    // What is not ours stays, and the folder with it.
    let _ = fs::remove_dir(folder);
    log("removed");
    Ok(left)
}

/// Removes the entries that lead to this client. Another copy of the
/// client may have written its own over them; they are that copy's.
fn unregister(system: &System<'_>, client: &Path) -> io::Result<()> {
    let registry = system.registry;
    if registry.text(RUN_KEY, RUN_VALUE).as_deref() == Some(&autostart_command(client)) {
        registry.remove_value(RUN_KEY, RUN_VALUE)?;
    }
    if registry.text(SCHEME_COMMAND_KEY, "").as_deref() == Some(&link_command(client)) {
        registry.remove_key(SCHEME_KEY)?;
        registry.remove_key(APP_USER_MODEL_KEY)?;
    }
    Ok(())
}

fn remove_folder(folder: &Path) -> io::Result<()> {
    match fs::remove_dir_all(folder) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
        _ => Ok(()),
    }
}

/// Removes the program that is doing this. Windows does not remove a
/// program that runs, but it lets one be renamed: it goes to the folder of
/// temporary files, which the system clears.
fn remove_own(own: &Path, temp: &Path) -> io::Result<()> {
    if remove_file(own).is_ok() {
        return Ok(());
    }
    let aside = temp.join(format!("parties-uninstall-{}.exe", std::process::id()));
    fs::rename(own, aside)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::system::{Asked, Registry as _};
    use crate::testing::Machine;

    const WAIT: Duration = Duration::from_secs(1);

    #[test]
    fn everything_installed_goes_and_the_data_stays() {
        let machine = Machine::with("2.0.0");
        let client = machine.folders.install.join(CLIENT_EXE);
        let registry = &machine.registry;
        // What the client writes while it runs.
        registry
            .set_text(RUN_KEY, RUN_VALUE, &autostart_command(&client))
            .expect("written");
        registry
            .set_text(APP_USER_MODEL_KEY, "DisplayName", "Parties")
            .expect("written");
        registry
            .set_text(RUN_KEY, "Another program", "other.exe")
            .expect("written");
        let left = uninstall(&machine.system(), false, WAIT).expect("removed");
        assert!(left.is_empty(), "{left:?}");
        assert!(!machine.folders.install.exists());
        assert_eq!(machine.shortcut(), None);
        assert_eq!(registry.keys(), [RUN_KEY], "{:?}", registry.keys());
        assert_eq!(
            registry.text(RUN_KEY, "Another program"),
            Some("other.exe".to_owned())
        );
        assert_eq!(registry.text(RUN_KEY, RUN_VALUE), None);
        assert!(machine.has_data());
        assert!(!machine.folders.data.join(UPDATES_DIR).exists());
        assert!(machine.programs.ran().is_empty());
        assert!(matches!(
            uninstall(&machine.system(), false, WAIT),
            Err(UninstallError::NotInstalled)
        ));
    }

    #[test]
    fn the_data_goes_when_the_user_says_so() {
        let machine = Machine::with("2.0.0");
        let left = uninstall(&machine.system(), true, WAIT).expect("removed");
        assert!(left.is_empty(), "{left:?}");
        assert!(!machine.folders.data.exists());
        // While the client and its database were still there.
        assert_eq!(
            machine.programs.ran(),
            [format!("{CLIENT_EXE} {FORGET_IDENTITY_OPTION}")]
        );
    }

    #[test]
    fn a_key_that_stays_in_the_credential_store_is_said() {
        let machine = Machine::with("2.0.0");
        machine.programs.fail_runs();
        let left = uninstall(&machine.system(), true, WAIT).expect("removed");
        assert_eq!(left.len(), 1);
        assert!(left[0].contains("credential store"), "{left:?}");
    }

    #[test]
    fn the_entries_of_another_copy_stay() {
        let machine = Machine::with("2.0.0");
        let other = Path::new("elsewhere").join(CLIENT_EXE);
        let registry = &machine.registry;
        registry
            .set_text(RUN_KEY, RUN_VALUE, &autostart_command(&other))
            .expect("written");
        registry
            .set_text(SCHEME_COMMAND_KEY, "", &link_command(&other))
            .expect("written");
        uninstall(&machine.system(), false, WAIT).expect("removed");
        assert_eq!(
            registry.text(RUN_KEY, RUN_VALUE),
            Some(autostart_command(&other))
        );
        assert_eq!(
            registry.text(SCHEME_COMMAND_KEY, ""),
            Some(link_command(&other))
        );
    }

    #[test]
    fn a_file_nobody_installed_stays_with_its_folder() {
        let machine = Machine::with("2.0.0");
        let strange = machine.folders.install.join("notes.txt");
        fs::write(&strange, b"the user's").expect("written");
        uninstall(&machine.system(), false, WAIT).expect("removed");
        assert_eq!(machine.installed_files(), ["notes.txt"]);
    }

    #[test]
    fn a_client_that_stays_is_not_removed() {
        let machine = Machine::with("2.0.0");
        let files = machine.installed_files();
        machine.run_client(Asked::InCall, u32::MAX);
        assert!(matches!(
            uninstall(&machine.system(), true, WAIT),
            Err(UninstallError::Running(StillRuns { in_call: true }))
        ));
        assert_eq!(machine.installed_files(), files);
        assert!(machine.has_data() && machine.programs.ran().is_empty());
    }

    #[test]
    fn a_removal_that_was_interrupted_is_finished_by_the_next() {
        let mut step = 0;
        loop {
            let machine = Machine::with("2.0.0");
            machine.interrupt_at(step);
            let whole = std::panic::catch_unwind(core::panic::AssertUnwindSafe(|| {
                uninstall(&machine.system(), false, WAIT).expect("removed");
            }))
            .is_ok();
            machine.interrupt_never();
            if !whole && machine.folders.install.exists() {
                uninstall(&machine.system(), false, WAIT).expect("finished");
            }
            assert!(!machine.folders.install.exists(), "step {step}");
            assert!(machine.registry.keys().is_empty(), "step {step}");
            assert!(machine.has_data());
            if whole {
                break;
            }
            step += 1;
        }
        assert!(step > 6, "the steps were counted: {step}");
    }

    /// Not a test: what the next one runs a copy of. Ends when its input
    /// does.
    #[test]
    #[ignore = "started by a_program_that_runs_is_moved_out_of_the_way"]
    fn wait_for_the_end_of_the_input() {
        println!("running");
        let _ = io::copy(&mut io::stdin(), &mut io::sink());
    }

    #[cfg(windows)]
    #[test]
    fn a_program_that_runs_is_moved_out_of_the_way() {
        use std::io::BufRead as _;
        use std::process::{Command, Stdio};

        let temp = tempfile::tempdir().expect("a directory");
        let folder = temp.path().join("Parties");
        fs::create_dir(&folder).expect("made");
        let own = folder.join(UNINSTALL_EXE);
        fs::copy(std::env::current_exe().expect("known"), &own).expect("copied");
        let mut child = Command::new(&own)
            .args([
                "uninstall::tests::wait_for_the_end_of_the_input",
                "--exact",
                "--ignored",
                "--nocapture",
            ])
            .current_dir(temp.path())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .expect("started");
        let mut lines = io::BufReader::new(child.stdout.take().expect("piped")).lines();
        assert!(
            lines
                .by_ref()
                .map_while(Result::ok)
                .any(|line| line.contains("running") && !line.starts_with("running 1"))
        );

        assert!(!crate::system::is_free(&own).expect("looked at"));
        assert!(fs::remove_file(&own).is_err(), "Windows does not let it go");
        remove_own(&own, temp.path()).expect("moved");
        fs::remove_dir(&folder).expect("the folder is empty");

        drop(child.stdin.take());
        assert!(child.wait().expect("ended").success());
    }
}
