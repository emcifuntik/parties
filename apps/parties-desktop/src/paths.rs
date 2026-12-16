//! Where the client keeps its files.
//!
//! Everything is under one directory, the *data directory*:
//!
//! | Path | What |
//! |---|---|
//! | `client.sqlite` | The client database (`parties_store::DATABASE_FILE_NAME`) |
//! | `logs/` | The log files |
//! | `keystore/` | Identity keys, only with `--keystore file` |
//! | `cache/pictures/` | The profile pictures and chat images the engine keeps so that it does not fetch them again (`parties_core::cache`), one folder for each party, each file sealed with a key that party gives at sign-in and that is never written here. Made when the first one is kept; safe to delete while the client does not run |
//!
//! By default it is the per-user application data folder of the operating
//! system, named by [`default_root`]. On Windows that is the *local* one
//! (`%LOCALAPPDATA%\Parties`), not the roaming one: the database is per
//! device (device names, shortcuts by key code), and the keystore entry
//! that belongs to it does not roam either.

use std::ffi::OsString;
use std::path::{Path, PathBuf};

/// The name of the client's folder in the application data folder.
pub const APP_DIR_NAME: &str = "Parties";

/// The data directory of one client.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DataDir {
    root: PathBuf,
    /// Whether this is the directory a start without `--data-dir` uses:
    /// only such a client registers itself with the system.
    default: bool,
}

impl DataDir {
    /// The data directory a start without `--data-dir` uses, at `root`.
    #[must_use]
    pub const fn default_at(root: PathBuf) -> Self {
        Self {
            root,
            default: true,
        }
    }

    /// A data directory the user chose with `--data-dir`.
    #[must_use]
    pub const fn custom(root: PathBuf) -> Self {
        Self {
            root,
            default: false,
        }
    }

    /// The directory itself.
    #[must_use]
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Whether it is the per-user default.
    #[must_use]
    pub const fn is_default(&self) -> bool {
        self.default
    }

    /// The client database.
    #[must_use]
    pub fn database(&self) -> PathBuf {
        self.root.join(parties_store::DATABASE_FILE_NAME)
    }

    /// The folder of the log files.
    #[must_use]
    pub fn logs(&self) -> PathBuf {
        self.root.join("logs")
    }

    /// The folder of a file keystore.
    #[must_use]
    pub fn keystore(&self) -> PathBuf {
        self.root.join("keystore")
    }

    /// The folder of the pictures the engine keeps on disk: the profile
    /// pictures of others and the images of chats. A client started with
    /// `--data-dir` keeps its own.
    #[must_use]
    pub fn picture_cache(&self) -> PathBuf {
        self.root.join("cache").join("pictures")
    }

    /// Makes the directory and its log folder.
    ///
    /// # Errors
    ///
    /// What the file system reports.
    pub fn create(&self) -> std::io::Result<()> {
        std::fs::create_dir_all(self.logs())
    }
}

/// The default data directory, from the environment of the process:
///
/// | System | Directory |
/// |---|---|
/// | Windows | `%LOCALAPPDATA%\Parties` |
/// | macOS | `$HOME/Library/Application Support/Parties`, where the C++ client keeps its database |
/// | Others | `$XDG_DATA_HOME/Parties`, or `$HOME/.local/share/Parties` |
///
/// `None` when the environment names no such folder; the client then asks
/// for `--data-dir`.
#[must_use]
pub fn default_root(env: impl Fn(&str) -> Option<OsString>) -> Option<PathBuf> {
    let folder = |name: &str| {
        env(name)
            .filter(|value| !value.is_empty())
            .map(PathBuf::from)
    };
    let base = if cfg!(windows) {
        folder("LOCALAPPDATA")?
    } else if cfg!(target_os = "macos") {
        folder("HOME")?.join("Library").join("Application Support")
    } else {
        folder("XDG_DATA_HOME").or_else(|| Some(folder("HOME")?.join(".local").join("share")))?
    };
    Some(base.join(APP_DIR_NAME))
}

/// Where a 1.x client's database may be: the 1.x client opens it relative
/// to its working directory, which is the folder of its executable when it
/// is started from a shortcut. So: next to this executable, then the
/// working directory. On macOS and elsewhere the 1.x client keeps
/// `parties.db` in the default data directory itself.
#[must_use]
pub fn v1_candidates(
    executable_dir: Option<&Path>,
    working_dir: Option<&Path>,
    default_root: &Path,
) -> Vec<PathBuf> {
    let mut candidates = Vec::new();
    if cfg!(windows) {
        let name = parties_store::v1::WINDOWS_DATABASE_NAME;
        for dir in [executable_dir, working_dir].into_iter().flatten() {
            let path = dir.join(name);
            if !candidates.contains(&path) {
                candidates.push(path);
            }
        }
    } else {
        candidates.push(default_root.join(parties_store::v1::APPLE_DATABASE_NAME));
    }
    candidates
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_layout_hangs_off_the_root() {
        let dir = DataDir::custom(PathBuf::from("trial"));
        assert!(!dir.is_default());
        assert_eq!(dir.database(), Path::new("trial").join("client.sqlite"));
        assert_eq!(dir.logs(), Path::new("trial").join("logs"));
        assert_eq!(dir.keystore(), Path::new("trial").join("keystore"));
        assert_eq!(
            dir.picture_cache(),
            Path::new("trial").join("cache").join("pictures")
        );
        assert!(DataDir::default_at(PathBuf::from("x")).is_default());
    }

    #[test]
    fn the_default_comes_from_the_environment() {
        let env = |name: &str| match name {
            "LOCALAPPDATA" => Some(OsString::from("local")),
            "HOME" => Some(OsString::from("home")),
            _ => None,
        };
        let root = default_root(env).expect("a folder");
        assert!(root.ends_with(APP_DIR_NAME));
        if cfg!(windows) {
            assert_eq!(root, Path::new("local").join("Parties"));
        }
        assert_eq!(default_root(|_| None), None);
        assert_eq!(default_root(|_| Some(OsString::new())), None);
    }

    #[test]
    fn a_1x_database_is_looked_for_where_1x_keeps_it() {
        let candidates = v1_candidates(
            Some(Path::new("exe")),
            Some(Path::new("cwd")),
            Path::new("data"),
        );
        if cfg!(windows) {
            assert_eq!(
                candidates,
                [
                    Path::new("exe").join("parties_client.db"),
                    Path::new("cwd").join("parties_client.db")
                ]
            );
            let once = v1_candidates(
                Some(Path::new("same")),
                Some(Path::new("same")),
                Path::new("data"),
            );
            assert_eq!(once.len(), 1);
        } else {
            assert_eq!(candidates, [Path::new("data").join("parties.db")]);
        }
    }

    #[test]
    fn creating_makes_the_log_folder() {
        let temp = tempfile::tempdir().expect("a directory");
        let dir = DataDir::custom(temp.path().join("deep").join("data"));
        dir.create().expect("created");
        assert!(dir.logs().is_dir());
        // The folder of the picture cache is the engine's to make, when it
        // first keeps something.
        assert!(!dir.picture_cache().exists());
        dir.create().expect("creating twice is fine");
    }
}
