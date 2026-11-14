//! The data directory (`docs/rust-rewrite/06-server-design.md` section
//! 7.3):
//!
//! ```text
//! <data_dir>/
//!   identity.key          server identity key, owner-only
//!   owner-claim.txt       present only until ownership is claimed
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
//! claim files `0600`. On Windows, a directory this program makes and the
//! key and claim files get an access list of their own, without what the
//! parent would pass down: full control for the account the server runs
//! as, `SYSTEM` and `Administrators`, nobody else. It is set with the
//! system's `icacls` (no foreign function call in this program); when that
//! fails the server goes on and logs a warning, and the operator restricts
//! the directory by hand (`icacls <dir> /inheritance:r /grant:r` for the
//! same three accounts, `(OI)(CI)F`). A
//! directory that existed already keeps its access list: whoever made it
//! chose it.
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

    /// Writes the open claim to `owner-claim.txt`, readable by the owner of
    /// the process only.
    ///
    /// # Errors
    ///
    /// [`DataError::Io`].
    pub fn write_claim(&self, text: &str) -> Result<(), DataError> {
        write_private(&self.claim_file(), text.as_bytes(), false)
    }

    /// The text of `owner-claim.txt`, when it is there and readable; at most
    /// a few kilobytes are read.
    #[must_use]
    pub fn read_claim(&self) -> Option<Zeroizing<String>> {
        use std::io::Read as _;
        const MAX_CLAIM_FILE: u64 = 4096;
        let file = fs::File::open(self.claim_file()).ok()?;
        let mut text = Zeroizing::new(String::new());
        file.take(MAX_CLAIM_FILE).read_to_string(&mut text).ok()?;
        Some(text)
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
    if path.is_dir() {
        return Ok(());
    }
    fs::create_dir_all(path).map_err(io_error(path))?;
    restrict(path, true);
    Ok(())
}

/// Gives `path` an access list of its own: full control for the account
/// this process runs as, `SYSTEM` and `Administrators`; nothing inherited.
/// A failure is logged, not returned: the server works either way, and the
/// operator is told to restrict the directory.
#[cfg(windows)]
fn restrict(path: &Path, directory: bool) {
    if let Err(problem) = windows_acl::restrict(path, directory) {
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
pub mod windows_acl {
    use std::os::windows::process::CommandExt as _;
    use std::path::{Path, PathBuf};
    use std::process::{Command, Stdio};

    /// `CREATE_NO_WINDOW`: the tools run without a console window.
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;

    /// The well-known identifiers of `SYSTEM` and `Administrators`.
    const SYSTEM: &str = "S-1-5-18";
    const ADMINISTRATORS: &str = "S-1-5-32-544";

    /// The longest output of a tool read.
    const MAX_OUTPUT: usize = 64 * 1024;

    fn tool(name: &str) -> PathBuf {
        // The system directory by its absolute path, never a search of
        // PATH or of the current directory.
        let root = std::env::var_os("SystemRoot")
            .map_or_else(|| PathBuf::from(r"C:\Windows"), PathBuf::from);
        root.join("System32").join(name)
    }

    fn run(name: &str, args: &[&std::ffi::OsStr]) -> Result<String, String> {
        let output = Command::new(tool(name))
            .args(args)
            .stdin(Stdio::null())
            .creation_flags(CREATE_NO_WINDOW)
            .output()
            .map_err(|error| format!("{name}: {error}"))?;
        if !output.status.success() {
            return Err(format!("{name} failed: {}", output.status));
        }
        let mut text = output.stdout;
        text.truncate(MAX_OUTPUT);
        Ok(String::from_utf8_lossy(&text).into_owned())
    }

    /// The security identifier of the account this process runs as, from
    /// `whoami /user /fo csv /nh` (`"DOMAIN\name","S-1-5-..."`).
    ///
    /// # Errors
    ///
    /// What went wrong, as text.
    pub fn current_sid() -> Result<String, String> {
        let text = run(
            "whoami.exe",
            &[
                "/user".as_ref(),
                "/fo".as_ref(),
                "csv".as_ref(),
                "/nh".as_ref(),
            ],
        )?;
        let sid = text
            .trim()
            .rsplit(',')
            .next()
            .map(|field| field.trim().trim_matches('"'))
            .filter(|sid| {
                sid.starts_with("S-1-")
                    && sid.len() <= 184
                    && sid
                        .chars()
                        .all(|c| c.is_ascii_digit() || c == '-' || c == 'S')
            })
            .ok_or_else(|| "whoami gave no security identifier".to_owned())?;
        Ok(sid.to_owned())
    }

    /// Replaces the access list of `path`, as the module says.
    ///
    /// # Errors
    ///
    /// What went wrong, as text.
    pub fn restrict(path: &Path, directory: bool) -> Result<(), String> {
        let sid = current_sid()?;
        let inherit = if directory { "(OI)(CI)F" } else { "F" };
        let grants: Vec<String> = [sid.as_str(), SYSTEM, ADMINISTRATORS]
            .iter()
            .map(|sid| format!("*{sid}:{inherit}"))
            .collect();
        let mut args: Vec<&std::ffi::OsStr> = vec![
            path.as_os_str(),
            "/inheritance:r".as_ref(),
            "/grant:r".as_ref(),
        ];
        args.extend(grants.iter().map(std::ffi::OsStr::new));
        args.push("/q".as_ref());
        run("icacls.exe", &args).map(drop)
    }

    /// The access list of `path` as `icacls` prints it, for tests and
    /// diagnostics.
    ///
    /// # Errors
    ///
    /// What went wrong, as text.
    pub fn show(path: &Path) -> Result<String, String> {
        run("icacls.exe", &[path.as_os_str()])
    }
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
