//! The data directory (`docs/rust-rewrite/06-server-design.md` section
//! 7.3):
//!
//! ```text
//! <data_dir>/
//!   identity.key          server identity key, owner-only
//!   owner-claim.txt       present only until ownership is claimed
//!   parties.db            plus -wal and -shm
//!   files/                attachments
//!   tmp/                  uploads in progress
//!   backups/              pre-migration backups
//! ```
//!
//! The identity key is the 32-byte Ed25519 seed, nothing else. It is made
//! at the first start and never printed or logged. On Unix the directory
//! is made `0700` and the key file `0600`; on Windows both inherit the
//! access list of the parent directory, which the service installer has
//! to restrict.

use std::fs;
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};

use parties_identity::SigningKey;
use parties_server::{Storage, StorageError};
use thiserror::Error;
use zeroize::Zeroizing;

/// The length of the identity key file.
const SEED_LEN: usize = 32;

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
    /// The key file does not hold a key.
    #[error("{0}: not an identity key file (it must hold exactly 32 bytes)")]
    KeyFile(PathBuf),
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

    /// `owner-claim.txt`.
    #[must_use]
    pub fn claim_file(&self) -> PathBuf {
        self.root.join("owner-claim.txt")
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

    /// Writes the open claim to `owner-claim.txt`, readable by the owner of
    /// the process only.
    ///
    /// # Errors
    ///
    /// [`DataError::Io`].
    pub fn write_claim(&self, text: &str) -> Result<(), DataError> {
        write_private(&self.claim_file(), text.as_bytes(), false)
    }

    /// Removes `owner-claim.txt` if it is there.
    ///
    /// # Errors
    ///
    /// [`DataError::Io`].
    pub fn remove_claim(&self) -> Result<(), DataError> {
        let path = self.claim_file();
        match fs::remove_file(&path) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
            Err(source) => Err(DataError::Io { path, source }),
        }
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
    fs::create_dir_all(path).map_err(io_error(path))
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
    let mut file = options.open(path).map_err(io_error(path))?;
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
    fn a_key_file_of_the_wrong_length_is_an_error() {
        let temp = Temp::new("bad-key");
        let dir = DataDir::new(temp.0.clone());
        dir.prepare().expect("made");
        fs::write(dir.key_file(), b"short").expect("written");
        assert!(matches!(dir.identity(), Err(DataError::KeyFile(_))));
    }

    #[test]
    fn a_new_database_is_migrated_and_the_claim_file_comes_and_goes() {
        let temp = Temp::new("database");
        let dir = DataDir::new(temp.0.clone());
        dir.prepare().expect("made");
        let storage = dir.open_database(1).expect("opened");
        assert!(storage.pending_migrations().expect("readable").is_empty());
        drop(storage);
        // A new database needs no backup.
        assert_eq!(fs::read_dir(dir.backups()).expect("there").count(), 0);
        dir.write_claim("claim").expect("written");
        assert!(dir.claim_file().exists());
        dir.remove_claim().expect("removed");
        dir.remove_claim().expect("nothing to remove");
        assert!(!dir.claim_file().exists());
    }
}
