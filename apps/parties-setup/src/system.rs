//! What the installer reaches of the system: the registry, other programs,
//! shortcuts, and where the folders of the user are. As traits and plain
//! paths, so that the tests put their own in their place and nothing of
//! the machine they run on is read or changed.

use std::fs::{File, OpenOptions};
use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

pub use parties_update::desktop::Asked;

/// The folders of the user.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Folders {
    /// Where the client goes: `%LOCALAPPDATA%\Programs\Parties`.
    pub install: PathBuf,
    /// Where the start menu looks for shortcuts.
    pub start_menu: PathBuf,
    /// The data directory of the client: `%LOCALAPPDATA%\Parties`.
    pub data: PathBuf,
    /// The folder of temporary files.
    pub temp: PathBuf,
}

/// The registry of the current user (`HKEY_CURRENT_USER`).
pub trait Registry {
    /// A text, if it is there. The empty name is the default value of the
    /// key.
    fn text(&self, key: &str, name: &str) -> Option<String>;

    /// Writes a text, making the key.
    ///
    /// # Errors
    ///
    /// What the system says.
    fn set_text(&self, key: &str, name: &str, value: &str) -> io::Result<()>;

    /// Writes a number, making the key.
    ///
    /// # Errors
    ///
    /// What the system says.
    fn set_number(&self, key: &str, name: &str, value: u32) -> io::Result<()>;

    /// Removes a value. One that is not there is no error.
    ///
    /// # Errors
    ///
    /// What the system says.
    fn remove_value(&self, key: &str, name: &str) -> io::Result<()>;

    /// Removes a key with all below it. One that is not there is no error.
    ///
    /// # Errors
    ///
    /// What the system says.
    fn remove_key(&self, key: &str) -> io::Result<()>;
}

/// Other programs: in truth only the client.
pub trait Programs {
    /// Asks the client that runs on the data directory to close.
    fn ask_to_close(&self) -> Asked;

    /// Starts a program and does not wait for it.
    ///
    /// # Errors
    ///
    /// What the system says.
    fn start(&self, executable: &Path, args: &[&str]) -> io::Result<()>;

    /// Runs a program to its end. Says whether it reported success.
    ///
    /// # Errors
    ///
    /// What the system says.
    fn run(&self, executable: &Path, args: &[&str]) -> io::Result<bool>;

    /// Lets some time pass.
    fn pause(&self, time: Duration);
}

/// The start menu.
pub trait Shortcuts {
    /// Writes a shortcut to `target` with the picture `icon` at `at`,
    /// replacing one that is there.
    ///
    /// # Errors
    ///
    /// What the system says.
    fn create(&self, at: &Path, target: &Path, icon: &Path) -> io::Result<()>;
}

/// All of it.
#[derive(Clone, Copy)]
pub struct System<'a> {
    /// Where the folders are.
    pub folders: &'a Folders,
    /// The registry.
    pub registry: &'a dyn Registry,
    /// Other programs.
    pub programs: &'a dyn Programs,
    /// Shortcuts.
    pub shortcuts: &'a dyn Shortcuts,
    /// Told every step before it is done.
    pub log: &'a dyn Fn(&str),
}

/// How often the installer looks whether the client is gone.
const LOOK_EVERY: Duration = Duration::from_millis(250);

/// The client still runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StillRuns {
    /// It says that its user is in a call.
    pub in_call: bool,
}

impl System<'_> {
    /// Waits until `executable` can be replaced: asks the client to close
    /// when it runs, then looks again and again for `limit`. A client on
    /// another data directory hears no question; it is waited for as well.
    ///
    /// # Errors
    ///
    /// The system's, when the file cannot be looked at.
    pub fn wait_until_free(
        &self,
        executable: &Path,
        limit: Duration,
    ) -> io::Result<Result<(), StillRuns>> {
        if is_free(executable)? {
            return Ok(Ok(()));
        }
        (self.log)("the client runs: asking it to close");
        let asked = self.programs.ask_to_close();
        (self.log)(match asked {
            Asked::Closing => "it closes",
            Asked::InCall => "its user is in a call",
            Asked::Nobody => "no answer",
        });
        let mut waited = Duration::ZERO;
        while waited < limit {
            self.programs.pause(LOOK_EVERY);
            waited += LOOK_EVERY;
            if is_free(executable)? {
                return Ok(Ok(()));
            }
        }
        Ok(Err(StillRuns {
            in_call: asked == Asked::InCall,
        }))
    }
}

/// Whether a file can be replaced: it is not there, or nobody has it open,
/// which Windows also counts a running program as.
///
/// # Errors
///
/// The system's, when that cannot be found out.
pub fn is_free(file: &Path) -> io::Result<bool> {
    /// `ERROR_SHARING_VIOLATION`.
    const IN_USE: i32 = 32;
    match OpenOptions::new().write(true).open(file) {
        Ok(_) => Ok(true),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(true),
        Err(error)
            if error.kind() == io::ErrorKind::ExecutableFileBusy
                || (cfg!(windows) && error.raw_os_error() == Some(IN_USE)) =>
        {
            Ok(false)
        }
        Err(error) => Err(error),
    }
}

/// The file that says that an installer is at work in a folder.
const LOCK_FILE: &str = "setup.lock";

/// Takes the folder for this installer: a second one, started by a second
/// click, gets `None`. The lock is the open file: it ends with the
/// process, however that ends.
///
/// # Errors
///
/// The system's, when the file cannot be made.
pub fn lock_folder(folder: &Path) -> io::Result<Option<File>> {
    let mut options = OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt as _;
        /// `FILE_FLAG_DELETE_ON_CLOSE`: the file goes with the lock.
        const DELETE_ON_CLOSE: u32 = 0x0400_0000;
        options.share_mode(0).custom_flags(DELETE_ON_CLOSE);
    }
    match options.open(folder.join(LOCK_FILE)) {
        Ok(file) => Ok(Some(file)),
        // Sharing violation, or "is about to be deleted" as access denied.
        Err(error) if cfg!(windows) && matches!(error.raw_os_error(), Some(32 | 5)) => Ok(None),
        Err(error) => Err(error),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_program_that_runs_is_not_free() {
        // The one program this test knows to run: itself.
        let own = std::env::current_exe().expect("known");
        if cfg!(any(windows, target_os = "linux")) {
            assert!(!is_free(&own).expect("looked at"));
        }
        let temp = tempfile::tempdir().expect("a directory");
        let file = temp.path().join("file");
        assert!(is_free(&file).expect("looked at"), "there is none");
        std::fs::write(&file, b"x").expect("written");
        assert!(is_free(&file).expect("looked at"));
        assert_eq!(std::fs::read(&file).expect("read"), b"x", "left as it is");
    }

    #[cfg(windows)]
    #[test]
    fn a_folder_has_one_installer_at_a_time() {
        let temp = tempfile::tempdir().expect("a directory");
        let first = lock_folder(temp.path()).expect("made");
        assert!(first.is_some());
        assert!(lock_folder(temp.path()).expect("answered").is_none());
        drop(first);
        assert_eq!(std::fs::read_dir(temp.path()).expect("read").count(), 0);
        assert!(lock_folder(temp.path()).expect("made").is_some());
    }
}
