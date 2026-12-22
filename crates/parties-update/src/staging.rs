//! The private directory a download is verified in.
//!
//! It is a folder of the client's data directory, which Windows keeps from
//! other accounts. Inside it every version has a folder of its own:
//!
//! ```text
//! updates/
//!   rollout-id                      the place of this installation in rollouts
//!   newest-stable                   when the newest manifest of that channel was signed
//!   setup.log                       what the last installation wrote
//!   2.0.1/Parties-...-setup.exe     a verified package
//! ```
//!
//! A package that is being received is called `<name>.part`; it gets its
//! name once its size and its hash are the ones of the manifest. That is
//! not yet a reason to run it: what is started is opened again so that
//! nobody can change it, and hashed through that handle
//! ([`Staged::lock`]).

use std::fs::{self, File};
use std::io::{self, Read, Seek as _, Write as _};
use std::path::{Path, PathBuf};

use semver::Version;
use sha2::{Digest as _, Sha256};

use crate::choice::{Channel, RolloutId};
use crate::hex;
use crate::manifest::{MAX_PACKAGE_LEN, Package};
use crate::signed_at::SignedAt;

/// The file of the random number of this installation.
const ROLLOUT_FILE: &str = "rollout-id";
/// The start of the name of the file that remembers a channel.
const NEWEST: &str = "newest-";
/// The end of the name of a package that is being received.
const PART: &str = ".part";
/// How much is read at a time.
const CHUNK: usize = 64 * 1024;

/// Why a package was not staged, or not opened for its installation.
#[derive(Debug, thiserror::Error)]
pub enum StageError {
    /// The disk.
    #[error("the update could not be stored: {0}")]
    Disk(#[source] io::Error),
    /// The connection broke.
    #[error("the download broke off: {0}")]
    Broken(#[source] io::Error),
    /// It is not as large as the manifest says.
    #[error("the package is not as large as its manifest says")]
    Size,
    /// It is not the file the manifest names.
    #[error("the package is not the one its manifest names")]
    Hash,
    /// Whoever asked for it no longer wants it.
    #[error("the download was stopped")]
    Stopped,
}

/// The directory of the downloads.
#[derive(Clone, Debug)]
pub struct Staging {
    root: PathBuf,
}

impl Staging {
    /// The downloads in `root`. Nothing is made yet.
    #[must_use]
    pub const fn new(root: PathBuf) -> Self {
        Self { root }
    }

    /// The directory itself.
    #[must_use]
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// The random number of this installation: read, or made and kept. One
    /// that cannot be kept is still a number, for this run.
    ///
    /// # Errors
    ///
    /// Only when the system gives no random numbers.
    pub fn rollout_id(&self) -> Result<RolloutId, getrandom::Error> {
        let path = self.root.join(ROLLOUT_FILE);
        if let Some(id) = hex::decode(read_line(&path).trim_end()) {
            return Ok(RolloutId(id));
        }
        let mut id = [0_u8; 16];
        getrandom::fill(&mut id)?;
        let _ = fs::create_dir_all(&self.root)
            .and_then(|()| fs::write(&path, format!("{}\n", hex::encode(&id))));
        Ok(RolloutId(id))
    }

    /// When the newest manifest of `channel` that this installation took
    /// was signed. A file that says something else says nothing: it is
    /// written anew with the next manifest.
    #[must_use]
    pub fn newest(&self, channel: Channel) -> Option<SignedAt> {
        SignedAt::parse(read_line(&self.newest_path(channel)).trim_end())
    }

    fn newest_path(&self, channel: Channel) -> PathBuf {
        self.root.join(format!("{NEWEST}{}", channel.slug()))
    }

    /// Takes a manifest of `channel` that was signed at `signed`, and
    /// remembers it. Refused with the newest one that was taken when that
    /// one was signed later. How old a manifest is does not matter: the
    /// release key is offline, and nobody signs one again only to say that
    /// there is nothing new.
    ///
    /// # Errors
    ///
    /// The disk: what cannot be remembered is not taken.
    pub fn accept(&self, channel: Channel, signed: SignedAt) -> io::Result<Result<(), SignedAt>> {
        match self.newest(channel) {
            Some(newest) if newest > signed => return Ok(Err(newest)),
            Some(newest) if newest == signed => return Ok(Ok(())),
            _ => {}
        }
        fs::create_dir_all(&self.root)?;
        fs::write(self.newest_path(channel), format!("{signed}\n"))?;
        Ok(Ok(()))
    }

    /// Where the package of a version is. Both parts are plain names: a
    /// version holds letters, digits, dots and hyphens only
    /// ([`crate::parse_version`]), and the name of a package was checked
    /// with its manifest.
    fn path_of(&self, version: &Version, package: &Package) -> PathBuf {
        self.root.join(version.to_string()).join(&package.name)
    }

    /// The package of `version`, when it was received before and is still
    /// whole.
    #[must_use]
    pub fn find(&self, version: &Version, package: &Package) -> Option<Staged> {
        let staged = Staged {
            version: version.clone(),
            package: package.clone(),
            path: self.path_of(version, package),
        };
        staged.lock().ok()?;
        Some(staged)
    }

    /// Receives the package of `version` from `source`. `wanted` is asked
    /// between two reads; `false` stops.
    ///
    /// # Errors
    ///
    /// A [`StageError`]; nothing of the package is left on the disk then.
    pub fn receive(
        &self,
        version: &Version,
        package: &Package,
        source: &mut dyn Read,
        wanted: &dyn Fn() -> bool,
    ) -> Result<Staged, StageError> {
        let path = self.path_of(version, package);
        let mut part = path.clone().into_os_string();
        part.push(PART);
        let part = PathBuf::from(part);
        if let Some(folder) = path.parent() {
            fs::create_dir_all(folder).map_err(StageError::Disk)?;
        }
        let received = receive_into(&part, package, source, wanted).and_then(|()| {
            fs::rename(&part, &path).map_err(StageError::Disk)?;
            Ok(Staged {
                version: version.clone(),
                package: package.clone(),
                path,
            })
        });
        if received.is_err() {
            let _ = fs::remove_file(&part);
        }
        received
    }

    /// Removes every version but `keep`: what was installed, and what the
    /// feed no longer offers. A file that is in use (the installer that
    /// started this client may still run) stays until the next time.
    pub fn keep_only(&self, keep: Option<&Version>) {
        let Ok(entries) = fs::read_dir(&self.root) else {
            return;
        };
        for entry in entries.flatten() {
            // Only folders this module names; a link to a folder is not
            // followed (`is_dir` of the entry itself).
            let ours = entry.file_type().is_ok_and(|kind| kind.is_dir());
            let version = entry.file_name().to_str().and_then(crate::parse_version);
            if ours
                && let Some(version) = version
                && Some(&version) != keep
            {
                let _ = fs::remove_dir_all(entry.path());
            }
        }
    }
}

/// The text of a small file of this directory, empty when there is none.
/// Bounded: another program may have put anything there.
fn read_line(path: &Path) -> String {
    let mut text = String::new();
    if let Ok(file) = File::open(path) {
        let _ = file.take(64).read_to_string(&mut text);
    }
    text
}

fn receive_into(
    part: &Path,
    package: &Package,
    source: &mut dyn Read,
    wanted: &dyn Fn() -> bool,
) -> Result<(), StageError> {
    // What an earlier try left. `create_new` then makes a file of this
    // run, never one that somebody else holds open.
    match fs::remove_file(part) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => {
            return Err(StageError::Disk(error));
        }
        _ => {}
    }
    let mut file = File::create_new(part).map_err(StageError::Disk)?;
    let mut hash = Sha256::new();
    let mut chunk = vec![0_u8; CHUNK];
    let mut arrived = 0_u64;
    loop {
        if !wanted() {
            return Err(StageError::Stopped);
        }
        let count = match source.read(&mut chunk) {
            Ok(0) => break,
            Ok(count) => count,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(StageError::Broken(error)),
        };
        arrived += count as u64;
        // The manifest is signed and bounds the size; the server is asked
        // for nothing it says.
        if arrived > package.size || arrived > MAX_PACKAGE_LEN {
            return Err(StageError::Size);
        }
        hash.update(&chunk[..count]);
        file.write_all(&chunk[..count]).map_err(StageError::Disk)?;
    }
    if arrived != package.size {
        return Err(StageError::Size);
    }
    if <[u8; 32]>::from(hash.finalize()) != package.sha256 {
        return Err(StageError::Hash);
    }
    file.sync_all().map_err(StageError::Disk)
}

/// A package that was received and verified.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Staged {
    /// The version it installs.
    pub version: Version,
    /// What its manifest says of it.
    pub package: Package,
    path: PathBuf,
}

impl Staged {
    /// Where it is.
    #[must_use]
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Opens the package so that nobody can write, rename or remove it
    /// while the result lives, and verifies it through that handle. What
    /// is started while it lives is what was verified.
    ///
    /// # Errors
    ///
    /// [`StageError::Disk`] when it is gone or somebody has it open for
    /// writing, [`StageError::Size`] and [`StageError::Hash`] when it is
    /// not the package any more.
    pub fn lock(&self) -> Result<LockedPackage, StageError> {
        let mut file = open_locked(&self.path).map_err(StageError::Disk)?;
        let size = file.metadata().map_err(StageError::Disk)?.len();
        if size != self.package.size {
            return Err(StageError::Size);
        }
        let mut hash = Sha256::new();
        let mut chunk = vec![0_u8; CHUNK];
        loop {
            match file.read(&mut chunk) {
                Ok(0) => break,
                Ok(count) => hash.update(&chunk[..count]),
                Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                Err(error) => return Err(StageError::Disk(error)),
            }
        }
        if <[u8; 32]>::from(hash.finalize()) != self.package.sha256 {
            return Err(StageError::Hash);
        }
        file.rewind().map_err(StageError::Disk)?;
        Ok(LockedPackage {
            file,
            path: self.path.clone(),
        })
    }
}

/// A verified package that cannot change while this lives.
#[derive(Debug)]
pub struct LockedPackage {
    file: File,
    path: PathBuf,
}

impl LockedPackage {
    /// Where it is.
    #[must_use]
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// The handle that holds it: a further check (the publisher) reads
    /// through it.
    #[must_use]
    pub const fn file(&self) -> &File {
        &self.file
    }
}

/// Opens a file for reading and lets others only read it (and run it)
/// meanwhile.
#[cfg(windows)]
fn open_locked(path: &Path) -> io::Result<File> {
    use std::os::windows::fs::OpenOptionsExt as _;

    /// `FILE_SHARE_READ`: neither writing nor removing nor renaming.
    const SHARE_READ: u32 = 1;
    fs::OpenOptions::new()
        .read(true)
        .share_mode(SHARE_READ)
        .open(path)
}

/// Other systems have no such lock; no build for them installs updates
/// this way.
#[cfg(not(windows))]
fn open_locked(path: &Path) -> io::Result<File> {
    File::open(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn package(bytes: &[u8]) -> Package {
        Package {
            platform: "windows-x86_64".to_owned(),
            size: bytes.len() as u64,
            sha256: Sha256::digest(bytes).into(),
            name: "setup.exe".to_owned(),
        }
    }

    fn version() -> Version {
        Version::new(2, 0, 1)
    }

    fn staging() -> (tempfile::TempDir, Staging) {
        let temp = tempfile::tempdir().expect("a directory");
        let staging = Staging::new(temp.path().join("updates"));
        (temp, staging)
    }

    /// Every file under the staging directory.
    fn files(staging: &Staging) -> Vec<PathBuf> {
        let mut found = Vec::new();
        let mut folders = vec![staging.root().to_owned()];
        while let Some(folder) = folders.pop() {
            for entry in fs::read_dir(folder).into_iter().flatten().flatten() {
                if entry.path().is_dir() {
                    folders.push(entry.path());
                } else {
                    found.push(entry.path());
                }
            }
        }
        found
    }

    #[test]
    fn a_package_arrives_whole_and_is_found_again() {
        let (_temp, staging) = staging();
        let bytes = vec![5_u8; 3 * CHUNK + 17];
        let package = package(&bytes);
        assert_eq!(staging.find(&version(), &package), None);
        let staged = staging
            .receive(&version(), &package, &mut &bytes[..], &|| true)
            .expect("received");
        assert_eq!(fs::read(staged.path()).expect("there"), bytes);
        assert_eq!(files(&staging).len(), 1, "no part file is left");
        assert_eq!(staging.find(&version(), &package), Some(staged.clone()));
        // Received again over itself.
        assert!(
            staging
                .receive(&version(), &package, &mut &bytes[..], &|| true)
                .is_ok()
        );
        // A file that changed since is not found: it is fetched anew.
        fs::write(staged.path(), b"something else").expect("written");
        assert_eq!(staging.find(&version(), &package), None);
    }

    #[test]
    fn what_is_not_the_package_leaves_nothing_behind() {
        let bytes = b"the package".to_vec();
        let package = package(&bytes);
        let mut other = bytes.clone();
        other[3] ^= 1;
        let mut longer = bytes.clone();
        longer.push(0);
        let (_temp, staging) = staging();
        let receive =
            |mut source: &[u8]| staging.receive(&version(), &package, &mut source, &|| true);
        assert!(matches!(receive(&other), Err(StageError::Hash)));
        assert!(matches!(receive(&longer), Err(StageError::Size)));
        assert!(matches!(
            receive(&bytes[..bytes.len() - 1]),
            Err(StageError::Size)
        ));
        assert!(matches!(receive(&[]), Err(StageError::Size)));
        assert!(files(&staging).is_empty());
    }

    /// A source that never ends and counts what was taken of it.
    struct Endless(u64);

    impl Read for Endless {
        fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
            buffer.fill(1);
            self.0 += buffer.len() as u64;
            Ok(buffer.len())
        }
    }

    #[test]
    fn a_source_without_an_end_is_stopped_at_the_size_of_the_manifest() {
        let (_temp, staging) = staging();
        let mut package = package(b"");
        package.size = 100_000;
        let mut source = Endless(0);
        assert!(matches!(
            staging.receive(&version(), &package, &mut source, &|| true),
            Err(StageError::Size)
        ));
        assert!(source.0 <= package.size + CHUNK as u64, "{}", source.0);
        assert!(files(&staging).is_empty());
    }

    #[test]
    fn a_download_that_breaks_or_is_stopped_leaves_nothing_behind() {
        struct Breaks(bool);
        impl Read for Breaks {
            fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
                if core::mem::replace(&mut self.0, true) {
                    return Err(io::ErrorKind::ConnectionReset.into());
                }
                buffer[0] = 1;
                Ok(1)
            }
        }
        let (_temp, staging) = staging();
        let package = package(b"four");
        assert!(matches!(
            staging.receive(&version(), &package, &mut Breaks(false), &|| true),
            Err(StageError::Broken(_))
        ));
        assert!(matches!(
            staging.receive(&version(), &package, &mut &b"four"[..], &|| false),
            Err(StageError::Stopped)
        ));
        assert!(files(&staging).is_empty());
    }

    #[cfg(windows)]
    #[test]
    fn a_locked_package_cannot_be_swapped() {
        let (_temp, staging) = staging();
        let package = package(b"four");
        let staged = staging
            .receive(&version(), &package, &mut &b"four"[..], &|| true)
            .expect("received");
        let locked = staged.lock().expect("locked");
        assert!(fs::write(locked.path(), b"evil").is_err());
        assert!(fs::remove_file(locked.path()).is_err());
        assert!(fs::rename(locked.path(), staging.root().join("x")).is_err());
        let folder = locked.path().parent().expect("a folder").to_owned();
        assert!(fs::rename(&folder, staging.root().join("y")).is_err());
        assert_eq!(fs::read(locked.path()).expect("read"), b"four");
        // Somebody who may write to it already keeps it from being locked.
        drop(locked);
        let writer = fs::OpenOptions::new()
            .write(true)
            .open(staged.path())
            .expect("opened");
        assert!(matches!(staged.lock(), Err(StageError::Disk(_))));
        drop(writer);
        assert!(staged.lock().is_ok());
    }

    #[test]
    fn a_package_changed_after_its_download_is_not_run() {
        let (_temp, staging) = staging();
        let package = package(b"four");
        let staged = staging
            .receive(&version(), &package, &mut &b"four"[..], &|| true)
            .expect("received");
        fs::write(staged.path(), b"evil").expect("written");
        assert!(matches!(staged.lock(), Err(StageError::Hash)));
        fs::write(staged.path(), b"evil and longer").expect("written");
        assert!(matches!(staged.lock(), Err(StageError::Size)));
        fs::remove_file(staged.path()).expect("removed");
        assert!(matches!(staged.lock(), Err(StageError::Disk(_))));
    }

    #[test]
    fn old_versions_are_removed_and_nothing_else() {
        let (_temp, staging) = staging();
        let id = staging.rollout_id().expect("a number");
        let signed = SignedAt::parse("2026-12-22T10:20:30Z").expect("a moment");
        assert!(matches!(
            staging.accept(Channel::Stable, signed),
            Ok(Ok(()))
        ));
        for name in ["2.0.0", "2.0.1", "notes"] {
            fs::create_dir_all(staging.root().join(name)).expect("made");
            fs::write(staging.root().join(name).join("x"), b"x").expect("written");
        }
        staging.keep_only(Some(&version()));
        let left = |name: &str| staging.root().join(name).exists();
        assert!(!left("2.0.0"));
        assert!(left("2.0.1") && left("notes") && left(ROLLOUT_FILE));
        staging.keep_only(None);
        assert!(!left("2.0.1") && left("notes"));
        assert_eq!(staging.rollout_id(), Ok(id), "the number stays");
        assert_eq!(staging.newest(Channel::Stable), Some(signed));
    }

    #[test]
    fn the_number_of_an_installation_is_made_once() {
        let (_temp, staging) = staging();
        let id = staging.rollout_id().expect("a number");
        assert_eq!(staging.rollout_id(), Ok(id));
        fs::write(staging.root().join(ROLLOUT_FILE), "not a number").expect("written");
        let other = staging.rollout_id().expect("a number");
        assert_ne!(other, id);
        assert_eq!(staging.rollout_id(), Ok(other));
    }
}
