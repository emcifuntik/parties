//! The data directory (`docs/architecture/06-server-design.md` section
//! 7.3):
//!
//! ```text
//! <data_dir>/
//!   parties.db            the database, plus -wal and -shm, owner-only. It
//!                         holds the server's identity key
//!   first-join-code.txt   present only while the server has no owner: the
//!                         join code that makes one, owner-only
//!   local-token.txt       present only while the server runs: the local
//!                         token of `partiesctl --local`, owner-only
//!   server.lock           held by the process that uses the directory
//!   files/                attachments
//!   tmp/                  uploads in progress
//!   backups/              pre-migration, scheduled and manual backups,
//!                         owner-only: each a database, with the key in it
//!   logs/                 the log, only where the server is a Windows
//!                         service (`crate::log_file`)
//!   crash-reports/        what waits to be sent (`crate::crash_reports`)
//!   server.toml           the configuration, read from here when `--config`
//!                         names no other file. The server never writes it
//! ```
//!
//! The server's identity key is a row of the database, made in the
//! transaction that creates it and read at every start
//! (`parties_server::Storage::identity_key`, decision D-38). The key is the
//! server to its members: their clients hold its public half and take
//! nothing else for this server. Kept in the database, no backup, move or
//! restore can separate the server from its key; and the database is as
//! secret as the key. A data directory without a database is a new server,
//! and only a start makes one ([`DataDir::open_database`]); the offline
//! commands open the database there is and never make one
//! ([`DataDir::open_existing_database`]).
//!
//! Who may read it: on Unix the directory and `backups/` are made `0700`,
//! and the database files `0600`. On Windows, a directory this program
//! makes, `backups/` and the database files get an access list of their
//! own, without what the parent would pass down: full control for the
//! account the server runs as, `SYSTEM` and `Administrators`, nobody else.
//! The database files are made so before SQLite writes a byte to them: each
//! of `parties.db`, `parties.db-wal` and `parties.db-shm` that is missing
//! is created empty and restricted before the database is opened. The
//! restriction is set with the system's `icacls` (no foreign function call
//! in this program); when that fails the server goes on and logs a warning,
//! and the operator restricts the directory by hand (`icacls <dir>
//! /inheritance:r /grant:r` for the same three accounts, `(OI)(CI)F`). A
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
//! Whoever runs an offline command is often not the account of the server:
//! `root` where the server is `parties`, an administrator where it is a
//! Windows service. What such a command makes (a backup, the first join
//! code of `owner reset`, the files SQLite keeps beside the database) must
//! still be the server's, or its next start could not open it. So on Unix a
//! new file gets the owner of the data directory, and on Windows its access
//! list names the account of the service when that of the data directory
//! does ([`crate::service`]).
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

/// The files SQLite keeps of the database: the database and, in WAL mode,
/// its log and its shared memory.
const DATABASE_FILES: [&str; 3] = ["parties.db", "parties.db-wal", "parties.db-shm"];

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
    /// The data directory has no database yet: it is a new server, and only
    /// a start makes one.
    #[error("{0}: there is no database here")]
    NoDatabase(PathBuf),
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
    /// The database could not be opened, backed up or migrated, or does not
    /// hold the server's identity key.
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
        self.adopt(&path);
        match file.try_lock() {
            Ok(()) => Ok(DataLock { _file: file }),
            Err(fs::TryLockError::WouldBlock) => Err(DataError::InUse(self.root.clone())),
            Err(fs::TryLockError::Error(source)) => Err(DataError::Io { path, source }),
        }
    }

    /// Makes the directory and its subdirectories where they are missing.
    /// The directory itself and `backups/` are made owner-only: a backup is
    /// a database, with the server's key in it.
    ///
    /// # Errors
    ///
    /// [`DataError::Io`] naming the directory.
    pub fn prepare(&self) -> Result<(), DataError> {
        make_private_dir(&self.root, None)?;
        for dir in [self.files(), self.uploads()] {
            fs::create_dir_all(&dir).map_err(io_error(&dir))?;
            self.adopt(&dir);
        }
        let backups = self.backups();
        if !backups.is_dir() {
            make_private_dir(&backups, self.service_account())?;
            self.adopt(&backups);
        }
        Ok(())
    }

    /// The account of the Windows service this directory was given to, when
    /// it was: what is made in it is that account's too.
    #[cfg(windows)]
    fn service_account(&self) -> Option<&'static str> {
        let account = crate::service::SERVICE_ACCOUNT;
        windows_acl::names(&self.root, account).then_some(account)
    }

    #[cfg(not(windows))]
    #[expect(clippy::unused_self, reason = "the same signature as on Windows")]
    const fn service_account(&self) -> Option<&'static str> {
        None
    }

    /// Gives `path`, which this process made in the directory, to the owner
    /// of the directory when that is somebody else: `root` can, and nobody
    /// else needs to. When it cannot be done the file stays as it is.
    #[cfg(unix)]
    fn adopt(&self, path: &Path) {
        use std::os::unix::fs::MetadataExt as _;
        let (Ok(dir), Ok(made)) = (fs::metadata(&self.root), fs::symlink_metadata(path)) else {
            return;
        };
        if made.uid() == dir.uid() {
            return;
        }
        // Not through a link: the owner of the directory could have put one
        // in the place of the file.
        if let Err(error) = std::os::unix::fs::lchown(path, Some(dir.uid()), Some(dir.gid())) {
            tracing::debug!(path = %path.display(), %error, "the owner stays as it is");
        }
    }

    #[cfg(not(unix))]
    #[expect(clippy::unused_self, reason = "the same signature as on Unix")]
    const fn adopt(&self, _: &Path) {}

    /// Creates the new, empty file `path`, owner-only: by the mode of its
    /// creation on Unix, by its access list right after on Windows (a
    /// failure there is logged, as for a directory). An existing file is
    /// [`io::ErrorKind::AlreadyExists`] and is not touched.
    fn create_private_file(&self, path: &Path) -> io::Result<()> {
        let mut options = fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt as _;
            options.mode(0o600);
        }
        let file = options.open(path)?;
        drop(file);
        #[cfg(not(unix))]
        restrict(path, false, self.service_account());
        self.adopt(path);
        Ok(())
    }

    /// Copies `source` to the new file `target`, which is owner-only before
    /// a byte is written to it.
    fn copy_private(&self, source: &Path, target: &Path) -> Result<(), DataError> {
        self.create_private(target)?;
        let copied = fs::File::open(source).and_then(|mut from| {
            let mut to = fs::OpenOptions::new().write(true).open(target)?;
            io::copy(&mut from, &mut to)?;
            to.sync_all()
        });
        copied.map_err(|source| {
            let _ = fs::remove_file(target);
            DataError::Io {
                path: target.to_path_buf(),
                source,
            }
        })
    }

    /// Creates the new, empty file `path` for a secret: private, or not
    /// there at all.
    fn create_for_secret(&self, path: &Path) -> Result<fs::File, crate::private_file::CreateError> {
        #[cfg(windows)]
        let file = {
            let account = self.service_account();
            crate::private_file::create_with(path, |path| {
                windows_acl::restrict_and_share(path, false, account)
            })
        }?;
        #[cfg(not(windows))]
        let file = crate::private_file::create(path)?;
        self.adopt(path);
        Ok(file)
    }

    /// Writes `text` to the new file `path`, which only the account of the
    /// server can read, made so before a byte is written. A file of the
    /// same name is removed first. When the file cannot be restricted,
    /// nothing is written and no file is left.
    fn write_restricted(
        &self,
        path: &Path,
        unfinished: &Path,
        text: &str,
    ) -> Result<(), DataError> {
        // Written under another name and moved into place whole, so that
        // whoever finds the file finds all of it. The restriction is the
        // file's own and moves with it.
        remove_if_there(path)?;
        remove_if_there(unfinished)?;
        let mut file = match self.create_for_secret(unfinished) {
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

    /// Creates each file of the database that is missing, empty and
    /// owner-only, so that SQLite never writes a byte to a file others can
    /// read. One that is there is left as it is; on Unix a warning says
    /// when others can read it.
    ///
    /// # Errors
    ///
    /// [`DataError::Io`] when a file cannot be created.
    pub fn protect_database(&self) -> Result<(), DataError> {
        for name in DATABASE_FILES {
            let path = self.root.join(name);
            match self.create_private_file(&path) {
                Ok(()) => {}
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
                    warn_if_readable_by_others(&path);
                }
                Err(source) => return Err(DataError::Io { path, source }),
            }
        }
        Ok(())
    }

    /// Creates the new, empty file `path` (a copy of the database to come),
    /// owner-only as the database files are.
    ///
    /// # Errors
    ///
    /// [`DataError::Io`] when it cannot be created or exists already.
    pub fn create_private(&self, path: &Path) -> Result<(), DataError> {
        self.create_private_file(path).map_err(io_error(path))
    }

    /// Opens the database for a start of the server, creating it where
    /// there is none: a new database gets the server's identity key in the
    /// transaction that creates it. An existing database is copied to
    /// `backups/` before a migration.
    ///
    /// # Errors
    ///
    /// [`DataError::Database`], or [`DataError::Io`] for the files and the
    /// backup.
    pub fn open_database(&self, now_ms: u64) -> Result<Database, DataError> {
        self.protect_database()?;
        self.open(now_ms)
    }

    /// Opens the database there is, for an offline command: a directory
    /// without one, or with an empty file where it would be, is a new
    /// server, and this makes none (so it never makes a key). Whether there
    /// is one is read over a read-only connection first.
    ///
    /// # Errors
    ///
    /// [`DataError::NoDatabase`] when there is no database, otherwise as
    /// [`DataDir::open_database`].
    pub fn open_existing_database(&self, now_ms: u64) -> Result<Database, DataError> {
        let path = self.database();
        let version = Storage::schema_version_of(&path).map_err(|source| DataError::Database {
            path: path.clone(),
            source,
        })?;
        if version.unwrap_or(0) == 0 {
            return Err(DataError::NoDatabase(self.root.clone()));
        }
        self.protect_database()?;
        self.open(now_ms)
    }

    fn open(&self, now_ms: u64) -> Result<Database, DataError> {
        let path = self.database();
        let database = |source| DataError::Database {
            path: path.clone(),
            source,
        };
        let storage = Storage::open(&path).map_err(database)?;
        let version = storage.schema_version().map_err(database)?;
        let storage = if storage.pending_migrations().map_err(database)?.is_empty() {
            storage
        } else {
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
            storage
        };
        let key = storage.identity_key().map_err(database)?;
        Ok(Database {
            storage,
            key,
            created: version == 0,
        })
    }

    fn backup(&self, version: u32, now_ms: u64) -> Result<(), DataError> {
        let name = format!("parties-v{version}-{now_ms}.db");
        let target = self.backups().join(&name);
        self.copy_private(&self.database(), &target)?;
        let wal = self.root.join("parties.db-wal");
        if fs::metadata(&wal).is_ok_and(|metadata| metadata.len() > 0) {
            self.copy_private(&wal, &self.backups().join(format!("{name}-wal")))?;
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
        self.write_restricted(&path, &unfinished, text)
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
    /// Unlike the database, this file is not written when it cannot be
    /// restricted: the database must exist for the server to run, the
    /// local token need not.
    ///
    /// # Errors
    ///
    /// [`DataError::NotPrivate`] when the file cannot be restricted to the
    /// server's account: no file is left then. [`DataError::Io`] when it
    /// cannot be written.
    pub fn write_local_token(&self, text: &str) -> Result<(), DataError> {
        self.write_restricted(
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

/// The database of a server, open, with what it holds of the server.
pub struct Database {
    /// The database, migrated.
    pub storage: Storage,
    /// The server's identity key, from the database.
    pub key: SigningKey,
    /// The database was made now, and with it the key: the first start.
    pub created: bool,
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
fn make_private_dir(path: &Path, _: Option<&str>) -> Result<(), DataError> {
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
fn make_private_dir(path: &Path, account: Option<&str>) -> Result<(), DataError> {
    if path.is_dir() {
        return Ok(());
    }
    fs::create_dir_all(path).map_err(io_error(path))?;
    restrict(path, true, account);
    Ok(())
}

/// Gives `path` an access list of its own: full control for the account
/// this process runs as, `account`, `SYSTEM` and `Administrators`; nothing inherited
/// ([`crate::private_file`]). A failure is logged, not returned: the server
/// works either way, and the operator is told to restrict the directory.
/// The local token and the first join code are not written at all then
/// ([`DataDir::write_local_token`], [`DataDir::write_owner_code`]).
#[cfg(windows)]
fn restrict(path: &Path, directory: bool, account: Option<&str>) {
    if let Err(problem) = windows_acl::restrict_and_share(path, directory, account) {
        tracing::warn!(
            path = %path.display(),
            %problem,
            "the access list could not be restricted; restrict it by hand"
        );
    }
}

#[cfg(not(any(unix, windows)))]
const fn restrict(_: &Path, _: bool, _: Option<&str>) {}

/// The access lists of Windows, through the system's own tools.
#[cfg(windows)]
pub use crate::private_file::windows_acl;

#[cfg(unix)]
fn warn_if_readable_by_others(path: &Path) {
    use std::os::unix::fs::PermissionsExt as _;
    if let Ok(metadata) = fs::metadata(path)
        && metadata.permissions().mode() & 0o077 != 0
    {
        tracing::warn!(
            file = %path.display(),
            "a file of the database, which holds the server's key, is readable by other users"
        );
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
    fn the_layout_is_made_and_the_key_is_kept_in_the_database() {
        let temp = Temp::new("layout");
        let dir = DataDir::new(temp.0.clone());
        dir.prepare().expect("made");
        for sub in ["files", "tmp", "backups"] {
            assert!(temp.0.join(sub).is_dir(), "{sub}");
        }
        let first = dir.open_database(1).expect("made");
        assert!(first.created);
        let key = first.key.public_key();
        drop(first);
        assert!(!temp.0.join("identity.key").exists(), "no key file");
        let again = dir.open_database(2).expect("read");
        assert!(!again.created);
        assert_eq!(again.key.public_key(), key);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mode = |path: &Path| fs::metadata(path).expect("there").permissions().mode();
            assert_eq!(mode(&dir.database()) & 0o777, 0o600);
            assert_eq!(mode(&dir.backups()) & 0o777, 0o700);
        }
    }

    /// The offline commands find a server or none; they never make one, and
    /// so never a key.
    #[test]
    fn an_offline_open_makes_no_database() {
        let temp = Temp::new("offline");
        let dir = DataDir::new(temp.0.clone());
        dir.prepare().expect("made");
        assert!(matches!(
            dir.open_existing_database(1),
            Err(DataError::NoDatabase(_))
        ));
        assert!(!dir.database().exists(), "nothing was created");
        // An empty file where the database would be is no server either.
        fs::write(dir.database(), b"").expect("written");
        assert!(matches!(
            dir.open_existing_database(1),
            Err(DataError::NoDatabase(_))
        ));
        assert_eq!(fs::metadata(dir.database()).expect("there").len(), 0);
        fs::remove_file(dir.database()).expect("removed");

        let key = dir.open_database(1).expect("a start").key.public_key();
        let opened = dir.open_existing_database(2).expect("there is one");
        assert!(!opened.created);
        assert_eq!(opened.key.public_key(), key);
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
    fn a_new_directory_and_the_database_files_inherit_no_access() {
        let temp = Temp::new("acl");
        let dir = DataDir::new(temp.0.clone());
        dir.prepare().expect("made");
        drop(dir.open_database(1).expect("made"));
        let mut paths = vec![dir.root().to_path_buf(), dir.backups()];
        paths.extend(DATABASE_FILES.iter().map(|name| dir.root().join(name)));
        for path in paths {
            if !path.exists() {
                // SQLite removed its log at the close; the next open makes
                // it again, restricted.
                continue;
            }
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
    fn a_new_database_is_migrated_and_the_first_join_code_file_comes_and_goes() {
        let temp = Temp::new("database");
        let dir = DataDir::new(temp.0.clone());
        dir.prepare().expect("made");
        let database = dir.open_database(1).expect("opened");
        assert!(
            database
                .storage
                .pending_migrations()
                .expect("readable")
                .is_empty()
        );
        drop(database);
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
