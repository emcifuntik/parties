//! The data directory (`docs/rust-rewrite/06-server-design.md` section
//! 7.3):
//!
//! ```text
//! <data_dir>/
//!   identity.key          server identity key, owner-only
//!   first-join-code.txt   present only while the server has no owner: the
//!                         join code that makes one, owner-only
//!   local-token.txt       present only while the server runs: the local
//!                         token of `partiesctl --local`, owner-only
//!   server.lock           held by the process that uses the directory
//!   parties.db            plus -wal and -shm
//!   files/                attachments
//!   tmp/                  uploads in progress
//!   backups/              pre-migration, scheduled and manual backups
//! ```
//!
//! The identity key is the 32-byte Ed25519 seed, nothing else. It is made
//! at the first start and never printed or logged.
//!
//! Who may read it: on Unix the directory is made `0700` and the key and
//! file `0600`. On Windows, a directory this program makes and the key
//! file get an access list of their own, without what the
//! parent would pass down: full control for the account the server runs
//! as, `SYSTEM` and `Administrators`, nobody else. It is set with the
//! system's `icacls` (no foreign function call in this program); when that
//! fails the server goes on and logs a warning, and the operator restricts
//! the directory by hand (`icacls <dir> /inheritance:r /grant:r` for the
//! same three accounts, `(OI)(CI)F`). A
//! directory that existed already keeps its access list: whoever made it
//! chose it. The code is in [`crate::private_file`].
//!
//! The local token and the first join code are held to more: each file is
//! made new, restricted before the secret is written into it, and when it
//! cannot be restricted (on Unix or on Windows) it is not written at all.
//! The server then runs without local access
//! ([`DataDir::write_local_token`]), or prints a first join code it has to
//! make again at its next start ([`DataDir::write_owner_code`]).
//!
//! `server.lock` is locked by the operating system for as long as a server
//! or an offline command (`owner reset`) uses the directory, so the two
//! never run at once; the lock goes with the process, however it ends.

use std::fs;
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};

use parties_identity::SigningKey;
use parties_server::{Storage, StorageError};
use thiserror::Error;
use zeroize::Zeroizing;

/// The length of the identity key file.
const SEED_LEN: usize = 32;

/// The name of the file that holds the join code of a server without an
/// owner.
pub const OWNER_CODE_FILE: &str = "first-join-code.txt";

/// The most that is read of [`OWNER_CODE_FILE`], in bytes: it is a few
/// lines.
const MAX_OWNER_CODE_FILE: u64 = 4096;

/// What went wrong with the data directory.
#[derive(Debug, Error)]
pub enum DataError {
    /// A file or directory could not be read or written.
    #[error("{path}: {source}")]
    Io {
        /// Which.
        path: PathBuf,
        /// Why.
        source: io::Error,
    },
    /// Another process uses the data directory: a server, or an offline
    /// command.
    #[error("{0}: another parties-server process uses this data directory")]
    InUse(PathBuf),
    /// The data directory has no database yet.
    #[error("{0}: there is no database here")]
    NoDatabase(PathBuf),
    /// The key file does not hold a key.
    #[error("{0}: not an identity key file (it must hold exactly 32 bytes)")]
    KeyFile(PathBuf),
    /// A file that must be readable by the server's account only could not
    /// be restricted to it, and was not written.
    #[error(
        "{path}: cannot be restricted to the account the server runs as ({problem}); it was not written"
    )]
    NotPrivate {
        /// Which.
        path: PathBuf,
        /// What the system said.
        problem: String,
    },
    /// The operating system gave no random bytes.
    #[error("the operating system gave no random bytes for a new identity key")]
    NoRandomness,
    /// The database could not be opened, backed up or migrated.
    #[error("{path}: {source}")]
    Database {
        /// The database file.
        path: PathBuf,
        /// Why.
        source: StorageError,
    },
}

fn io_error(path: &Path) -> impl FnOnce(io::Error) -> DataError + '_ {
    move |source| DataError::Io {
        path: path.to_path_buf(),
        source,
    }
}

/// The lock of a data directory: see [`DataDir::lock`]. Dropping it
/// unlocks.
#[derive(Debug)]
pub struct DataLock {
    _file: fs::File,
}

/// The data directory of a server.
#[derive(Clone, Debug)]
pub struct DataDir {
    root: PathBuf,
}

impl DataDir {
    /// The directory at `root`; nothing is touched yet.
    #[must_use]
    pub const fn new(root: PathBuf) -> Self {
        Self { root }
    }

    /// The directory itself.
    #[must_use]
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// `identity.key`.
    #[must_use]
    pub fn key_file(&self) -> PathBuf {
        self.root.join("identity.key")
    }

    /// `first-join-code.txt`: the join code of a server without an owner.
    #[must_use]
    pub fn owner_code_file(&self) -> PathBuf {
        self.root.join(OWNER_CODE_FILE)
    }

    /// `local-token.txt`: the local token of the running server
    /// ([`parties_server::local`]).
    #[must_use]
    pub fn local_token_file(&self) -> PathBuf {
        self.root.join(parties_server::local::LOCAL_TOKEN_FILE)
    }

    /// `parties.db`.
    #[must_use]
    pub fn database(&self) -> PathBuf {
        self.root.join("parties.db")
    }

    /// `files/`.
    #[must_use]
    pub fn files(&self) -> PathBuf {
        self.root.join("files")
    }

    /// `tmp/`.
    #[must_use]
    pub fn uploads(&self) -> PathBuf {
        self.root.join("tmp")
    }

    /// `backups/`.
    #[must_use]
    pub fn backups(&self) -> PathBuf {
        self.root.join("backups")
    }

    /// `server.lock`.
    #[must_use]
    pub fn lock_file(&self) -> PathBuf {
        self.root.join("server.lock")
    }

    /// Takes the directory for this process: [`DataError::InUse`] when
    /// another process holds it. The lock is the operating system's, on
    /// `server.lock`, and lasts as long as the returned value.
    ///
    /// # Errors
    ///
    /// [`DataError::InUse`], or [`DataError::Io`] when the file cannot be
    /// opened.
    pub fn lock(&self) -> Result<DataLock, DataError> {
        let path = self.lock_file();
        let file = fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(&path)
            .map_err(io_error(&path))?;
        match file.try_lock() {
            Ok(()) => Ok(DataLock { _file: file }),
            Err(fs::TryLockError::WouldBlock) => Err(DataError::InUse(self.root.clone())),
            Err(fs::TryLockError::Error(source)) => Err(DataError::Io { path, source }),
        }
    }

    /// Makes the directory and its subdirectories where they are missing.
    ///
    /// # Errors
    ///
    /// [`DataError::Io`] naming the directory.
    pub fn prepare(&self) -> Result<(), DataError> {
        make_private_dir(&self.root)?;
        for dir in [self.files(), self.uploads(), self.backups()] {
            fs::create_dir_all(&dir).map_err(io_error(&dir))?;
        }
        Ok(())
    }

    /// The server's identity key, made now when there is none; and whether
    /// it was made now (the first start).
    ///
    /// # Errors
    ///
    /// A [`DataError`]: the file cannot be read or written, does not hold
    /// a key, or there is no randomness.
    pub fn identity(&self) -> Result<(SigningKey, bool), DataError> {
        let path = self.key_file();
        match fs::read(&path) {
            Ok(bytes) => {
                let bytes = Zeroizing::new(bytes);
                let seed: &[u8; SEED_LEN] = bytes
                    .as_slice()
                    .try_into()
                    .map_err(|_| DataError::KeyFile(path.clone()))?;
                warn_if_readable_by_others(&path);
                Ok((SigningKey::from_seed(seed), false))
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                let mut seed = Zeroizing::new([0_u8; SEED_LEN]);
                getrandom::fill(seed.as_mut_slice()).map_err(|_| DataError::NoRandomness)?;
                write_private(&path, seed.as_slice(), true)?;
                Ok((SigningKey::from_seed(&seed), true))
            }
            Err(source) => Err(DataError::Io { path, source }),
        }
    }

    /// Opens the database, migrating it; an existing database is copied to
    /// `backups/` first.
    ///
    /// # Errors
    ///
    /// [`DataError::Database`], or [`DataError::Io`] for the backup.
    pub fn open_database(&self, now_ms: u64) -> Result<Storage, DataError> {
        let path = self.database();
        let database = |source| DataError::Database {
            path: path.clone(),
            source,
        };
        let storage = Storage::open(&path).map_err(database)?;
        if storage.pending_migrations().map_err(database)?.is_empty() {
            return Ok(storage);
        }
        let version = storage.schema_version().map_err(database)?;
        let mut storage = if version > 0 {
            // Closed, so that the WAL is checkpointed into the file.
            drop(storage);
            self.backup(version, now_ms)?;
            Storage::open(&path).map_err(database)?
        } else {
            storage
        };
        let migrated = storage.migrate().map_err(database)?;
        tracing::info!(from = version, to = migrated, "database migrated");
        Ok(storage)
    }

    fn backup(&self, version: u32, now_ms: u64) -> Result<(), DataError> {
        let name = format!("parties-v{version}-{now_ms}.db");
        let target = self.backups().join(&name);
        fs::copy(self.database(), &target).map_err(io_error(&target))?;
        let wal = self.root.join("parties.db-wal");
        if wal.exists() {
            let target = self.backups().join(format!("{name}-wal"));
            fs::copy(&wal, &target).map_err(io_error(&target))?;
        }
        tracing::info!(backup = %name, "database backed up before its migration");
        Ok(())
    }

    /// Writes the join code of a server without an owner to
    /// `first-join-code.txt`, so that the next start prints the same code
    /// again while nobody has used it. The file is new, and only the
    /// account of the server can read it, made so before a byte of the
    /// code is written; when it cannot be restricted it is not written.
    ///
    /// # Errors
    ///
    /// [`DataError::NotPrivate`] when the file cannot be restricted to the
    /// server's account: no file is left then. [`DataError::Io`] when it
    /// cannot be written.
    pub fn write_owner_code(&self, text: &str) -> Result<(), DataError> {
        let path = self.owner_code_file();
        let unfinished = self.root.join(format!("{OWNER_CODE_FILE}.new"));
        write_restricted(&path, &unfinished, text)
    }

    /// The text of `first-join-code.txt`, when it is there and readable; at
    /// most a few kilobytes are read.
    #[must_use]
    pub fn read_owner_code(&self) -> Option<Zeroizing<String>> {
        use std::io::Read as _;
        let file = fs::File::open(self.owner_code_file()).ok()?;
        let mut text = Zeroizing::new(String::new());
        file.take(MAX_OWNER_CODE_FILE)
            .read_to_string(&mut text)
            .ok()?;
        Some(text)
    }

    /// Removes `first-join-code.txt` if it is there.
    ///
    /// # Errors
    ///
    /// [`DataError::Io`].
    pub fn remove_owner_code(&self) -> Result<(), DataError> {
        remove_if_there(&self.owner_code_file())
    }

    /// Writes the file of the local token (`local-token.txt`): a new file
    /// that only the account of the server can read, made so before a byte
    /// of the token is written. A file an earlier run left behind is
    /// removed first: its token is of no use to anyone.
    ///
    /// Unlike the key, this file is not written when it cannot be
    /// restricted: the key file must exist for the server to run, the
    /// local token need not.
    ///
    /// # Errors
    ///
    /// [`DataError::NotPrivate`] when the file cannot be restricted to the
    /// server's account: no file is left then. [`DataError::Io`] when it
    /// cannot be written.
    pub fn write_local_token(&self, text: &str) -> Result<(), DataError> {
        write_restricted(
            &self.local_token_file(),
            &self.unfinished_local_token_file(),
            text,
        )
    }

    /// Where the file of the local token is written before it is moved
    /// into place.
    fn unfinished_local_token_file(&self) -> PathBuf {
        self.root
            .join(format!("{}.new", parties_server::local::LOCAL_TOKEN_FILE))
    }

    /// Removes the file of the local token if it is there: at a clean
    /// stop, and at a start, for what a run that did not stop cleanly
    /// left.
    ///
    /// # Errors
    ///
    /// [`DataError::Io`].
    pub fn remove_local_token(&self) -> Result<(), DataError> {
        remove_if_there(&self.unfinished_local_token_file())?;
        remove_if_there(&self.local_token_file())
    }
}

/// Removes a file; one that is not there is no error.
fn remove_if_there(path: &Path) -> Result<(), DataError> {
    match fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(source) => Err(DataError::Io {
            path: path.to_path_buf(),
            source,
        }),
    }
}

#[cfg(unix)]
fn make_private_dir(path: &Path) -> Result<(), DataError> {
    use std::os::unix::fs::DirBuilderExt as _;
    if path.is_dir() {
        return Ok(());
    }
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(path)
        .map_err(io_error(path))
}

#[cfg(not(unix))]
fn make_private_dir(path: &Path) -> Result<(), DataError> {
    if path.is_dir() {
        return Ok(());
    }
    fs::create_dir_all(path).map_err(io_error(path))?;
    restrict(path, true);
    Ok(())
}

/// Gives `path` an access list of its own: full control for the account
/// this process runs as, `SYSTEM` and `Administrators`; nothing inherited
/// ([`crate::private_file`]). A failure is logged, not returned: the server
/// works either way, and the operator is told to restrict the directory.
/// The local token is the one file that is not written at all then
/// ([`DataDir::write_local_token`]).
#[cfg(windows)]
fn restrict(path: &Path, directory: bool) {
    if let Err(problem) = crate::private_file::restrict(path, directory) {
        tracing::warn!(
            path = %path.display(),
            %problem,
            "the access list could not be restricted; restrict it by hand"
        );
    }
}

#[cfg(not(any(unix, windows)))]
const fn restrict(_: &Path, _: bool) {}

/// The access lists of Windows, through the system's own tools.
#[cfg(windows)]
pub use crate::private_file::windows_acl;

/// Writes `text` to the new file `path`, which only the account of the
/// server can read, made so before a byte is written. A file of the same
/// name is removed first. When the file cannot be restricted, nothing is
/// written and no file is left.
fn write_restricted(path: &Path, unfinished: &Path, text: &str) -> Result<(), DataError> {
    // Written under another name and moved into place whole, so that
    // whoever finds the file finds all of it. The restriction is the
    // file's own and moves with it.
    remove_if_there(path)?;
    remove_if_there(unfinished)?;
    let mut file = match crate::private_file::create(unfinished) {
        Ok(file) => file,
        Err(crate::private_file::CreateError::Io(source)) => {
            return Err(DataError::Io {
                path: path.to_path_buf(),
                source,
            });
        }
        Err(crate::private_file::CreateError::Restrict(problem)) => {
            return Err(DataError::NotPrivate {
                path: path.to_path_buf(),
                problem,
            });
        }
    };
    let written = file
        .write_all(text.as_bytes())
        .and_then(|()| file.sync_all());
    drop(file);
    let placed = written.and_then(|()| fs::rename(unfinished, path));
    if let Err(source) = placed {
        // Half a secret is of no use to anyone.
        let _ = fs::remove_file(unfinished);
        return Err(DataError::Io {
            path: path.to_path_buf(),
            source,
        });
    }
    Ok(())
}

/// Writes `bytes` to `path`, owner-only on Unix. With `new`, an existing
/// file is an error rather than overwritten.
fn write_private(path: &Path, bytes: &[u8], new: bool) -> Result<(), DataError> {
    let mut options = fs::OpenOptions::new();
    options.write(true);
    if new {
        options.create_new(true);
    } else {
        options.create(true).truncate(true);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.mode(0o600);
    }
    let existed = !new && path.exists();
    let mut file = options.open(path).map_err(io_error(path))?;
    #[cfg(windows)]
    if !existed {
        // Before a byte of the secret is written.
        restrict(path, false);
    }
    #[cfg(not(windows))]
    let _ = existed;
    file.write_all(bytes).map_err(io_error(path))?;
    file.sync_all().map_err(io_error(path))
}

#[cfg(unix)]
fn warn_if_readable_by_others(path: &Path) {
    use std::os::unix::fs::PermissionsExt as _;
    if let Ok(metadata) = fs::metadata(path)
        && metadata.permissions().mode() & 0o077 != 0
    {
        tracing::warn!(file = %path.display(), "the identity key file is readable by other users");
    }
}

#[cfg(not(unix))]
const fn warn_if_readable_by_others(_: &Path) {}

#[cfg(test)]
mod tests {
    use super::*;

    struct Temp(PathBuf);

    impl Temp {
        fn new(name: &str) -> Self {
            let path =
                std::env::temp_dir().join(format!("parties-serverd-{name}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&path);
            Self(path)
        }
    }

    impl Drop for Temp {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn the_layout_is_made_and_the_key_is_kept() {
        let temp = Temp::new("layout");
        let dir = DataDir::new(temp.0.clone());
        dir.prepare().expect("made");
        for sub in ["files", "tmp", "backups"] {
            assert!(temp.0.join(sub).is_dir(), "{sub}");
        }
        let (key, first) = dir.identity().expect("made");
        assert!(first);
        assert_eq!(fs::read(dir.key_file()).expect("written").len(), SEED_LEN);
        let (again, first) = dir.identity().expect("read");
        assert!(!first);
        assert_eq!(again.public_key(), key.public_key());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mode = fs::metadata(dir.key_file())
                .expect("there")
                .permissions()
                .mode();
            assert_eq!(mode & 0o777, 0o600);
        }
    }

    #[test]
    fn the_lock_admits_one_holder_at_a_time() {
        let temp = Temp::new("lock");
        let dir = DataDir::new(temp.0.clone());
        dir.prepare().expect("made");
        let held = dir.lock().expect("free");
        assert!(matches!(dir.lock(), Err(DataError::InUse(_))));
        drop(held);
        let _again = dir.lock().expect("free again");
    }

    #[cfg(windows)]
    #[test]
    fn a_new_directory_and_key_file_inherit_no_access() {
        let temp = Temp::new("acl");
        let dir = DataDir::new(temp.0.clone());
        dir.prepare().expect("made");
        let _ = dir.identity().expect("made");
        for path in [dir.root().to_path_buf(), dir.key_file()] {
            let list = windows_acl::show(&path).expect("icacls runs");
            // "(I)" marks an inherited entry; none is left.
            assert!(!list.contains("(I)"), "{list}");
            for broad in ["Everyone", "BUILTIN\\Users", "Authenticated Users"] {
                assert!(!list.contains(broad), "{broad} in {list}");
            }
        }
    }

    #[test]
    fn the_local_token_file_is_new_private_and_goes_away() {
        let temp = Temp::new("local-token");
        let dir = DataDir::new(temp.0.clone());
        dir.prepare().expect("made");
        let path = dir.local_token_file();
        assert_eq!(path, temp.0.join("local-token.txt"));
        dir.remove_local_token().expect("nothing to remove");

        // What a run that did not stop cleanly left behind, open to all.
        fs::write(&path, "stale").expect("written");
        dir.write_local_token("token = first\n").expect("written");
        assert_eq!(
            fs::read_to_string(&path).expect("readable"),
            "token = first\n"
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mode = fs::metadata(&path).expect("there").permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }
        #[cfg(windows)]
        {
            let list = windows_acl::show(&path).expect("icacls runs");
            assert!(!list.contains("(I)"), "{list}");
            for broad in ["Everyone", "BUILTIN\\Users", "Authenticated Users"] {
                assert!(!list.contains(broad), "{broad} in {list}");
            }
        }

        // The next start: a new file, not the old one written over.
        dir.write_local_token("token = second\n").expect("written");
        assert_eq!(
            fs::read_to_string(&path).expect("readable"),
            "token = second\n"
        );
        dir.remove_local_token().expect("removed");
        assert!(!path.exists());
        dir.remove_local_token().expect("nothing to remove");
    }

    #[test]
    fn a_local_token_that_cannot_be_written_leaves_no_file() {
        let temp = Temp::new("local-token-nowhere");
        // The directory does not exist: nothing can be created in it.
        let dir = DataDir::new(temp.0.join("missing"));
        let error = dir
            .write_local_token("token = never\n")
            .expect_err("refused");
        assert!(matches!(error, DataError::Io { .. }), "{error}");
        assert!(!error.to_string().contains("never"), "{error}");
        assert!(!dir.local_token_file().exists());
        // What is said when the restriction fails: the file, the reason,
        // and that nothing was written; never the token.
        let said = DataError::NotPrivate {
            path: dir.local_token_file(),
            problem: "icacls.exe failed: exit code: 5".to_owned(),
        }
        .to_string();
        assert!(said.contains("local-token.txt"), "{said}");
        assert!(said.contains("was not written"), "{said}");
    }

    #[test]
    fn a_key_file_of_the_wrong_length_is_an_error() {
        let temp = Temp::new("bad-key");
        let dir = DataDir::new(temp.0.clone());
        dir.prepare().expect("made");
        fs::write(dir.key_file(), b"short").expect("written");
        assert!(matches!(dir.identity(), Err(DataError::KeyFile(_))));
    }

    #[test]
    fn a_new_database_is_migrated_and_the_first_join_code_file_comes_and_goes() {
        let temp = Temp::new("database");
        let dir = DataDir::new(temp.0.clone());
        dir.prepare().expect("made");
        let storage = dir.open_database(1).expect("opened");
        assert!(storage.pending_migrations().expect("readable").is_empty());
        drop(storage);
        // A new database needs no backup.
        assert_eq!(fs::read_dir(dir.backups()).expect("there").count(), 0);
        assert_eq!(dir.read_owner_code().as_deref().map(String::as_str), None);
        dir.write_owner_code("a code").expect("written");
        assert!(dir.owner_code_file().exists());
        assert!(dir.owner_code_file().ends_with("first-join-code.txt"));
        // Written again, it is replaced whole.
        dir.write_owner_code("another code").expect("written again");
        assert_eq!(
            dir.read_owner_code().as_deref().map(String::as_str),
            Some("another code")
        );
        // Only the account of the server reads it.
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mode = fs::metadata(dir.owner_code_file())
                .expect("there")
                .permissions()
                .mode();
            assert_eq!(mode & 0o077, 0, "{mode:o}");
        }
        dir.remove_owner_code().expect("removed");
        dir.remove_owner_code().expect("nothing to remove");
        assert!(!dir.owner_code_file().exists());
    }
}
