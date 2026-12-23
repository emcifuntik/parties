//! Installing, and updating what is installed.
//!
//! The order is what makes an interruption harmless, at whatever moment
//! the power goes:
//!
//! 1. Every file of the package is unpacked and checked, and written next
//!    to its place as `<name>.new`, down to the disk. Nothing that is
//!    installed was touched.
//! 2. The client is asked to close, and waited for.
//! 3. The record names the old files and the new ones, so that removing
//!    the client removes whatever of both is there.
//! 4. Each file takes its place in one step of the file system, the client
//!    itself last: until then the old one is there whole, after it the new
//!    one. The other files (the program that removes the client, the
//!    licence, the icon) fit either.
//! 5. Files of the old version that the new one has no more are removed,
//!    and the record is written anew.
//! 6. The system is told: the entry of "Installed apps", the link handler,
//!    the shortcut. What fails here is reported and does not undo an
//!    installation that works.
//!
//! Running the installer again finishes whatever was interrupted.

use std::fs::{self, File};
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};
use std::time::Duration;

use parties_update::Version;
use parties_update::bundle::{Bundle, BundleError};
use parties_update::desktop::{
    CLIENT_EXE, ICON_FILE, RECORD_FILE, Record, SCHEME_COMMAND_KEY, SCHEME_KEY, SHORTCUT_FILE,
    UNINSTALL_EXE, UNINSTALL_KEY, link_command,
};

use crate::system::{StillRuns, System, lock_folder};
use crate::texts::msg;
use crate::version::check_version;

/// The end of the name of a file that waits for its place.
const NEW: &str = ".new";

/// Why nothing was installed. What was installed before works as before.
#[derive(Debug, thiserror::Error)]
pub enum InstallError {
    /// The package.
    #[error("{}", package_text(.0))]
    Package(#[from] BundleError),
    /// The package is not one of the client for this system.
    #[error("{}", msg::error_contents(&.0.text()))]
    Contents(Contents),
    /// A newer version is installed.
    #[error("{}", msg::error_newer(&.0.to_string()))]
    Newer(Version),
    /// Another installer is at work.
    #[error("{}", msg::error_busy())]
    Busy,
    /// The client did not close.
    #[error("{}", msg::error_running())]
    Running(StillRuns),
    /// The disk.
    #[error("{}", msg::error_because(&what.text(), &error.to_string()))]
    Disk {
        /// What was being done.
        what: Work,
        /// What the system says.
        #[source]
        error: io::Error,
    },
}

/// What was installed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Installed {
    /// The version.
    pub version: Version,
    /// The client.
    pub client: PathBuf,
    /// What the system would not take. The client works without it.
    pub warnings: Vec<String>,
}

/// What is wrong with a package, for the user.
fn package_text(error: &BundleError) -> String {
    match error {
        BundleError::Malformed(reason) => msg::error_package(reason),
        BundleError::Damaged(file) => msg::error_package_file(file),
        // Only who makes a package is told this.
        BundleError::Refused(reason) => msg::error_package(reason),
    }
}

/// What is wrong with the files of a package.
#[derive(Debug)]
pub enum Contents {
    /// A file the client needs is not there.
    Missing(String),
    /// A file is there that belongs to no client.
    Foreign(String),
}

impl Contents {
    fn text(&self) -> String {
        match self {
            Self::Missing(file) => msg::contents_missing(file),
            Self::Foreign(file) => msg::contents_foreign(file),
        }
    }
}

/// What was being done with the disk when it failed.
#[derive(Debug)]
pub enum Work {
    /// Making the folder of the client.
    MakeFolder,
    /// Writing into it.
    OpenFolder,
    /// Writing a file next to its place.
    Write(String),
    /// Giving a file its place.
    Replace(String),
    /// Writing what is installed.
    WriteRecord,
    /// Looking whether the installed client runs.
    ReadClient,
}

impl Work {
    fn text(&self) -> String {
        match self {
            Self::MakeFolder => msg::disk_no_folder().to_owned(),
            Self::OpenFolder => msg::disk_not_writable().to_owned(),
            Self::Write(file) => msg::disk_not_written(file),
            Self::Replace(file) => msg::disk_not_replaced(file),
            Self::WriteRecord => msg::disk_no_record().to_owned(),
            Self::ReadClient => msg::disk_client_unreadable().to_owned(),
        }
    }
}

fn disk(what: Work) -> impl FnOnce(io::Error) -> InstallError {
    move |error| InstallError::Disk { what, error }
}

/// Checks that a package is one of the client: it holds the client and the
/// program that removes it, no other executable, and nothing by a name the
/// installer uses itself.
///
/// # Errors
///
/// [`InstallError::Contents`].
pub fn check_contents(bundle: &Bundle<'_>) -> Result<(), InstallError> {
    for needed in [CLIENT_EXE, UNINSTALL_EXE, ICON_FILE] {
        if !bundle.names().any(|name| name == needed) {
            return Err(InstallError::Contents(Contents::Missing(needed.to_owned())));
        }
    }
    for name in bundle.names() {
        let extension = Path::new(name)
            .extension()
            .and_then(|extension| extension.to_str())
            .unwrap_or_default()
            .to_ascii_lowercase();
        let ours = name == CLIENT_EXE || name == UNINSTALL_EXE;
        let kind_is_good = ours || matches!(extension.as_str(), "txt" | "ico");
        if !kind_is_good || name == RECORD_FILE {
            return Err(InstallError::Contents(Contents::Foreign(name.to_owned())));
        }
    }
    Ok(())
}

/// Installs the package, over whatever version is there.
///
/// Over a newer one only when `allow_older`. `limit` is how long a client that runs is waited for.
///
/// # Errors
///
/// An [`InstallError`]: nothing changed for the user then.
pub fn install(
    system: &System<'_>,
    bundle: &Bundle<'_>,
    allow_older: bool,
    limit: Duration,
) -> Result<Installed, InstallError> {
    let log = system.log;
    check_contents(bundle)?;
    let folder = &system.folders.install;
    fs::create_dir_all(folder).map_err(disk(Work::MakeFolder))?;
    let lock = lock_folder(folder)
        .map_err(disk(Work::OpenFolder))?
        .ok_or(InstallError::Busy)?;
    let before = Record::of(folder);
    check_version(before.as_ref(), bundle, allow_older)?;
    let names: Vec<&str> = bundle.names().collect();
    let placed = prepare(log, folder, bundle, &names)
        .and_then(|()| replace(system, bundle, before.as_ref(), &names, limit));
    if let Err(error) = placed {
        remove_unplaced(folder);
        return Err(error);
    }

    let mut warnings = Vec::new();
    let mut check = |what: &str, done: io::Result<()>| {
        if let Err(error) = done {
            log(&format!("that failed: {error:?}"));
            warnings.push(msg::error_because(what, &error.to_string()));
        }
    };
    let client = folder.join(CLIENT_EXE);
    log("registering the link handler");
    check(msg::warning_links(), register_scheme(system, &client));
    log("writing the entry of the installed apps");
    check(msg::warning_list(), register_uninstall(system, bundle));
    log("making the shortcut");
    let shortcut = fs::create_dir_all(&system.folders.start_menu).and_then(|()| {
        system.shortcuts.create(
            &system.folders.start_menu.join(SHORTCUT_FILE),
            &client,
            &folder.join(ICON_FILE),
        )
    });
    check(msg::warning_shortcut(), shortcut);
    drop(lock);
    log("installed");
    Ok(Installed {
        version: bundle.version.clone(),
        client,
        warnings,
    })
}

fn new_name(folder: &Path, name: &str) -> PathBuf {
    folder.join(format!("{name}{NEW}"))
}

/// Removes a file. One that is not there is no error.
pub(crate) fn remove_file(path: &Path) -> io::Result<()> {
    match fs::remove_file(path) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
        _ => Ok(()),
    }
}

/// Removes the files that wait for a place they will not get: what an
/// installation that failed or was interrupted left.
pub(crate) fn remove_unplaced(folder: &Path) {
    for entry in fs::read_dir(folder).into_iter().flatten().flatten() {
        let waits = entry
            .file_name()
            .to_str()
            .is_some_and(|name| name.ends_with(NEW));
        if waits && entry.file_type().is_ok_and(|kind| kind.is_file()) {
            let _ = fs::remove_file(entry.path());
        }
    }
}

/// Unpacks everything next to its place.
fn prepare(
    log: &dyn Fn(&str),
    folder: &Path,
    bundle: &Bundle<'_>,
    names: &[&str],
) -> Result<(), InstallError> {
    remove_unplaced(folder);
    for name in names {
        log(&format!("unpacking {name}"));
        let bytes = bundle.file(name)?;
        write_whole(&new_name(folder, name), &bytes)
            .map_err(disk(Work::Write((*name).to_owned())))?;
    }
    Ok(())
}

/// Writes a file down to the disk.
fn write_whole(path: &Path, bytes: &[u8]) -> io::Result<()> {
    remove_file(path)?;
    let mut file = File::create_new(path)?;
    file.write_all(bytes)?;
    file.sync_all()
}

fn write_record(folder: &Path, record: &Record) -> Result<(), InstallError> {
    let new = new_name(folder, RECORD_FILE);
    write_whole(&new, record.text().as_bytes())
        .and_then(|()| fs::rename(&new, folder.join(RECORD_FILE)))
        .map_err(disk(Work::WriteRecord))
}

/// Gives the files their places.
fn replace(
    system: &System<'_>,
    bundle: &Bundle<'_>,
    before: Option<&Record>,
    names: &[&str],
    limit: Duration,
) -> Result<(), InstallError> {
    let folder = &system.folders.install;
    system
        .wait_until_free(&folder.join(CLIENT_EXE), limit)
        .map_err(disk(Work::ReadClient))?
        .map_err(InstallError::Running)?;

    let mut files: Vec<String> = names.iter().map(|name| (*name).to_owned()).collect();
    let old: Vec<String> = before
        .iter()
        .flat_map(|before| &before.files)
        .filter(|name| !files.contains(name))
        .cloned()
        .collect();
    (system.log)("recording the old files and the new ones");
    write_record(
        folder,
        &Record {
            version: before
                .map_or(&bundle.version, |before| &before.version)
                .clone(),
            files: [&files[..], &old].concat(),
        },
    )?;
    let client_last = names
        .iter()
        .filter(|name| **name != CLIENT_EXE)
        .chain([&CLIENT_EXE]);
    for name in client_last {
        (system.log)(&format!("placing {name}"));
        fs::rename(new_name(folder, name), folder.join(name))
            .map_err(disk(Work::Replace((*name).to_owned())))?;
    }
    for name in old {
        (system.log)(&format!("removing {name}, which this version has not"));
        if remove_file(&folder.join(&name)).is_err() {
            // Still ours: it goes with the next version or with the client.
            files.push(name);
        }
    }
    (system.log)("recording the new version");
    // The new client is in its place: a record that still names the old
    // version is corrected by the next installation.
    let done = write_record(
        folder,
        &Record {
            version: bundle.version.clone(),
            files,
        },
    );
    if let Err(error) = done {
        (system.log)(&format!("{error:?}"));
    }
    Ok(())
}

fn register_scheme(system: &System<'_>, client: &Path) -> io::Result<()> {
    let registry = system.registry;
    registry.set_text(SCHEME_KEY, "", "URL:Parties")?;
    registry.set_text(SCHEME_KEY, "URL Protocol", "")?;
    registry.set_text(SCHEME_COMMAND_KEY, "", &link_command(client))
}

fn register_uninstall(system: &System<'_>, bundle: &Bundle<'_>) -> io::Result<()> {
    let folder = &system.folders.install;
    let uninstall = folder.join(UNINSTALL_EXE);
    let text = |name: &str, value: &str| system.registry.set_text(UNINSTALL_KEY, name, value);
    let number = |name: &str, value: u32| system.registry.set_number(UNINSTALL_KEY, name, value);
    text("DisplayName", "Parties")?;
    text("DisplayVersion", &bundle.version.to_string())?;
    text("Publisher", "Parties")?;
    text("DisplayIcon", &folder.join(ICON_FILE).to_string_lossy())?;
    text("InstallLocation", &folder.to_string_lossy())?;
    text(
        "UninstallString",
        &format!("\"{}\" --uninstall", uninstall.display()),
    )?;
    text(
        "QuietUninstallString",
        &format!("\"{}\" --uninstall --silent", uninstall.display()),
    )?;
    // In KiB, as Windows shows it.
    number(
        "EstimatedSize",
        u32::try_from(bundle.unpacked_len() / 1024).unwrap_or(u32::MAX),
    )?;
    number("NoModify", 1)?;
    number("NoRepair", 1)
}

#[cfg(test)]
mod tests {
    use parties_update::bundle::pack;

    use super::*;
    use crate::system::Asked;
    use crate::testing::{Machine, client_of, package, package_with};

    const WAIT: Duration = Duration::from_secs(10);

    fn put(machine: &Machine, package: &[u8]) -> Result<Installed, InstallError> {
        install(
            &machine.system(),
            &Bundle::read(package).expect("a package"),
            false,
            WAIT,
        )
    }

    #[test]
    fn a_first_installation_puts_everything_in_its_place() {
        let machine = Machine::new();
        let installed = put(&machine, &package("2.0.0")).expect("installed");
        assert!(installed.warnings.is_empty(), "{:?}", installed.warnings);
        let folder = &machine.folders.install;
        assert_eq!(installed.client, folder.join(CLIENT_EXE));
        assert_eq!(
            machine.installed_files(),
            [
                "LICENSE.txt",
                RECORD_FILE,
                CLIENT_EXE,
                ICON_FILE,
                UNINSTALL_EXE
            ]
        );
        assert!(parties_update::desktop::is_installed(&installed.client));
        let text = |key: &str, name: &str| machine.registry.value(key, name);
        assert_eq!(
            text(SCHEME_COMMAND_KEY, ""),
            Some(link_command(&installed.client))
        );
        assert_eq!(text(SCHEME_KEY, "URL Protocol"), Some(String::new()));
        assert_eq!(text(UNINSTALL_KEY, "DisplayVersion"), Some("2.0.0".into()));
        assert_eq!(
            text(UNINSTALL_KEY, "UninstallString"),
            Some(format!(
                "\"{}\" --uninstall",
                folder.join(UNINSTALL_EXE).display()
            ))
        );
        assert_eq!(
            machine.shortcut(),
            Some(format!(
                "{} {}",
                installed.client.display(),
                folder.join(ICON_FILE).display()
            ))
        );
        // The setting "start with the system" is the client's own.
        assert_eq!(
            text(
                parties_update::desktop::RUN_KEY,
                parties_update::desktop::RUN_VALUE
            ),
            None
        );
    }

    #[test]
    fn an_update_replaces_the_files_and_removes_the_ones_that_are_gone() {
        let machine = Machine::new();
        put(&machine, &package_with("2.0.0", &["OLD.txt"])).expect("installed");
        let strange = machine.folders.install.join("notes.txt");
        fs::write(&strange, b"the user's").expect("written");
        put(&machine, &package_with("2.0.1", &["NEW.txt"])).expect("updated");
        assert_eq!(machine.version(), Some("2.0.1".to_owned()));
        let files = machine.installed_files();
        assert!(files.contains(&"NEW.txt".to_owned()));
        assert!(!files.contains(&"OLD.txt".to_owned()));
        assert!(strange.exists(), "a file nobody installed is left alone");
        // The same version again repairs what is missing.
        fs::remove_file(machine.folders.install.join("LICENSE.txt")).expect("removed");
        put(&machine, &package_with("2.0.1", &["NEW.txt"])).expect("repaired");
        assert_eq!(machine.installed_files(), files);
    }

    #[test]
    fn a_client_that_runs_is_asked_and_waited_for() {
        let machine = Machine::with("2.0.0");
        machine.run_client(Asked::Closing, 3);
        put(&machine, &package("2.0.1")).expect("updated");
        assert_eq!(machine.programs.asked(), 1);
        assert_eq!(machine.version(), Some("2.0.1".to_owned()));
    }

    #[test]
    fn a_client_that_stays_keeps_its_version() {
        for asked in [Asked::InCall, Asked::Nobody, Asked::Closing] {
            let machine = Machine::with("2.0.0");
            let files = machine.installed_files();
            machine.run_client(asked, u32::MAX);
            let refused = put(&machine, &package("2.0.1"));
            assert!(
                matches!(
                    refused,
                    Err(InstallError::Running(StillRuns { in_call })) if in_call == (asked == Asked::InCall)
                ),
                "{refused:?}"
            );
            assert_eq!(machine.version(), Some("2.0.0".to_owned()));
            assert_eq!(machine.installed_files(), files, "nothing is left over");
        }
    }

    #[test]
    fn an_older_version_is_refused() {
        let machine = Machine::with("2.0.1");
        for older in ["2.0.0", "2.0.1-beta.3", "1.9.9"] {
            assert!(matches!(
                put(&machine, &package(older)),
                Err(InstallError::Newer(_))
            ));
        }
        assert_eq!(machine.version(), Some("2.0.1".to_owned()));
        assert_eq!(machine.programs.asked(), 0);
    }

    #[test]
    fn an_interruption_at_any_step_leaves_a_client_that_works() {
        for before in [None, Some("2.0.0")] {
            let old = before.map(client_of);
            let mut step = 0;
            loop {
                let machine = Machine::new();
                if let Some(before) = before {
                    put(&machine, &package_with(before, &["OLD.txt"])).expect("installed");
                }
                let next = package_with("2.0.1", &["NEW.txt"]);
                machine.interrupt_at(step);
                let whole = std::panic::catch_unwind(core::panic::AssertUnwindSafe(|| {
                    put(&machine, &next).expect("installed");
                }))
                .is_ok();
                machine.interrupt_never();

                let client = fs::read(machine.folders.install.join(CLIENT_EXE)).ok();
                let new = client_of("2.0.1");
                assert!(
                    client == old || client.as_ref() == Some(&new),
                    "step {step}: the old client or the new one, whole"
                );
                if before.is_some() {
                    // It can be removed and updated: the record is there
                    // and names every file that is.
                    let record = Record::of(&machine.folders.install).expect("a record");
                    for file in machine.installed_files() {
                        assert!(
                            file == RECORD_FILE
                                || file.ends_with(NEW)
                                || record.files.contains(&file),
                            "step {step}: {file}"
                        );
                    }
                }
                // It can be removed, with all that waits for its place.
                if step % 2 == 1 && Record::of(&machine.folders.install).is_some() {
                    crate::uninstall::uninstall(&machine.system(), false, WAIT).expect("removed");
                    assert!(!machine.folders.install.exists(), "step {step}");
                }
                // Once more, and everything is as if nothing had happened.
                put(&machine, &next).expect("finished");
                assert_eq!(machine.version(), Some("2.0.1".to_owned()));
                assert_eq!(
                    machine.installed_files(),
                    [
                        "LICENSE.txt",
                        "NEW.txt",
                        RECORD_FILE,
                        CLIENT_EXE,
                        ICON_FILE,
                        UNINSTALL_EXE
                    ],
                    "step {step}"
                );
                if whole {
                    break;
                }
                step += 1;
            }
            assert!(step > 12, "the steps were counted: {step}");
        }
    }

    #[test]
    fn a_damaged_package_changes_nothing() {
        let machine = Machine::with("2.0.0");
        let files = machine.installed_files();
        let mut package = package("2.0.1");
        let last = package.len() - 1;
        package[last] ^= 1;
        assert!(matches!(
            put(&machine, &package),
            Err(InstallError::Package(_))
        ));
        assert_eq!(machine.version(), Some("2.0.0".to_owned()));
        assert_eq!(machine.installed_files(), files);
    }

    #[test]
    fn a_package_of_something_else_is_refused() {
        let needed: [(&str, &[u8]); 3] =
            [(CLIENT_EXE, b"c"), (UNINSTALL_EXE, b"u"), (ICON_FILE, b"i")];
        let with = |more: &'static str| {
            let mut files = needed.to_vec();
            files.push((more, b"x"));
            pack(&Version::new(2, 0, 0), "p", &files).expect("packed")
        };
        let machine = Machine::new();
        assert!(put(&machine, &with("README.txt")).is_ok());
        for strange in ["version.dll", "other.exe", RECORD_FILE, "run.cmd"] {
            assert!(
                matches!(
                    put(&machine, &with(strange)),
                    Err(InstallError::Contents(_))
                ),
                "{strange}"
            );
        }
        for missing in 0..needed.len() {
            let mut files = needed.to_vec();
            files.remove(missing);
            let package = pack(&Version::new(2, 0, 0), "p", &files).expect("packed");
            assert!(matches!(
                put(&machine, &package),
                Err(InstallError::Contents(_))
            ));
        }
    }

    #[test]
    fn a_system_that_refuses_its_entries_still_has_a_client() {
        let machine = Machine::new();
        machine.registry.refuse();
        let installed = put(&machine, &package("2.0.0")).expect("installed");
        assert_eq!(installed.warnings.len(), 2, "{:?}", installed.warnings);
        assert_eq!(machine.version(), Some("2.0.0".to_owned()));
    }

    #[cfg(windows)]
    #[test]
    fn two_installers_do_not_work_at_once() {
        let machine = Machine::with("2.0.0");
        let lock = lock_folder(&machine.folders.install).expect("locked");
        assert!(lock.is_some());
        assert!(matches!(
            put(&machine, &package("2.0.1")),
            Err(InstallError::Busy)
        ));
        drop(lock);
        assert!(put(&machine, &package("2.0.1")).is_ok());
    }
}
