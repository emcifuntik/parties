//! The files of the cache on disk: the one place of the cache that
//! touches the file system.
//!
//! [`Files`] is what the cache needs of a folder; [`Folder`] is the folder
//! itself. The cache is written against the trait, so its rules are tested
//! with a folder that fails where a test says so.
//!
//! # The layout
//!
//! ```text
//! <root>/
//!   3f/                    one folder for each first byte of a hash
//!     3f9a...c2            a file: the bytes whose SHA-512 is its name,
//!                          128 lowercase hexadecimal digits, nothing else
//!   new/
//!     1234-7.part          a file while it is written
//! ```
//!
//! A file gets its name only when it is whole: it is written under `new/`,
//! flushed, and renamed. A client that is stopped in the middle leaves a
//! `.part` file, which the next start removes once it is old enough not to
//! be the write of a client that still runs. The time of modification of a
//! file is the time the cache last recorded a use of it.
//!
//! Nothing is created before the first write, and nothing is ever written
//! outside the root.

use std::fs::{self, File, FileTimes, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use parties_proto::limits::PICTURE_HASH_LEN;

use super::index::Found;
use crate::pictures::PictureHash;

/// The folder of the files that are being written.
const NEW_DIR: &str = "new";

/// The ending of a file that is being written.
const PART_ENDING: &str = "part";

/// What the cache needs of the place its files are in. Every call may
/// block: the cache makes them on the blocking pool.
pub(crate) trait Files: Send + Sync + 'static {
    /// Every file of the cache the folder holds, at most `max` of them:
    /// files beyond that are removed where they are found. Files that
    /// were being written longer than `stale_after` seconds before `now`
    /// are removed as well. A folder that does not exist holds nothing.
    fn scan(&self, now: u64, stale_after: u64, max: usize) -> io::Result<Vec<Found>>;

    /// The bytes of the file with this name. A file longer than `max_len`
    /// is not read: [`io::ErrorKind::InvalidData`].
    fn read(&self, hash: &PictureHash, max_len: u64) -> io::Result<Vec<u8>>;

    /// Writes the file with this name, whole or not at all, and records
    /// `now` as its last use.
    fn write(&self, hash: &PictureHash, bytes: &[u8], now: u64) -> io::Result<()>;

    /// Removes the file with this name. One that is not there is removed.
    fn remove(&self, hash: &PictureHash) -> io::Result<()>;

    /// Records `now` as the last use of the file with this name.
    fn touch(&self, hash: &PictureHash, now: u64) -> io::Result<()>;

    /// Removes every file of the cache, and every file that was being
    /// written.
    fn clear(&self) -> io::Result<()>;
}

/// The name of the file of a hash: 128 lowercase hexadecimal digits.
pub(crate) fn file_name(hash: &PictureHash) -> String {
    use core::fmt::Write as _;
    let mut name = String::with_capacity(PICTURE_HASH_LEN * 2);
    for byte in hash.as_bytes() {
        // Writing to a string does not fail.
        let _ = write!(name, "{byte:02x}");
    }
    name
}

/// The hash a file name states: `None` for anything but 128 lowercase
/// hexadecimal digits.
pub(crate) fn hash_of_name(name: &str) -> Option<PictureHash> {
    if name.len() != PICTURE_HASH_LEN * 2 {
        return None;
    }
    let mut bytes = [0_u8; PICTURE_HASH_LEN];
    for (byte, pair) in bytes.iter_mut().zip(name.as_bytes().chunks_exact(2)) {
        let digit = |character: u8| match character {
            b'0'..=b'9' => Some(character - b'0'),
            b'a'..=b'f' => Some(character - b'a' + 10),
            _ => None,
        };
        *byte = digit(pair[0])? << 4 | digit(pair[1])?;
    }
    PictureHash::from_slice(&bytes)
}

fn from_unix(seconds: u64) -> SystemTime {
    UNIX_EPOCH + Duration::from_secs(seconds)
}

fn to_unix(time: SystemTime) -> u64 {
    time.duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_secs())
}

/// Whether `name` is the name of one of the 256 folders of files.
fn is_fan(name: &str) -> bool {
    name.len() == 2
        && name
            .bytes()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
}

fn absent(error: &io::Error) -> bool {
    error.kind() == io::ErrorKind::NotFound
}

/// Removes a file; one that is not there is removed.
fn remove_file(path: &Path) -> io::Result<()> {
    match fs::remove_file(path) {
        Err(error) if !absent(&error) => Err(error),
        _ => Ok(()),
    }
}

/// The entries of a folder; one that does not exist has none.
fn entries(dir: &Path) -> io::Result<Vec<fs::DirEntry>> {
    match fs::read_dir(dir) {
        Ok(read) => Ok(read.filter_map(Result::ok).collect()),
        Err(error) if absent(&error) => Ok(Vec::new()),
        Err(error) => Err(error),
    }
}

/// Makes a folder of the cache, and the folders above it that are missing.
/// Where the system has modes, they are for the user alone: what is kept
/// is what the user saw.
#[cfg(unix)]
fn create_private(dir: &Path) -> io::Result<()> {
    use std::os::unix::fs::DirBuilderExt as _;
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir)
}

/// Makes a folder of the cache, and the folders above it that are missing.
/// The folder of the client's data is the user's alone already.
#[cfg(not(unix))]
fn create_private(dir: &Path) -> io::Result<()> {
    fs::create_dir_all(dir)
}

/// A folder on disk as the place of the cache.
#[derive(Debug)]
pub(crate) struct Folder {
    root: PathBuf,
    /// Numbers the files this process writes, so that two writes at once
    /// never share a `.part` file.
    next_part: AtomicU64,
}

impl Folder {
    pub(crate) fn new(root: PathBuf) -> Self {
        Self {
            root,
            next_part: AtomicU64::new(0),
        }
    }

    /// Where the file of a hash is.
    pub(crate) fn path(&self, hash: &PictureHash) -> PathBuf {
        let name = file_name(hash);
        self.root.join(&name[..2]).join(name)
    }

    /// The path of a file that is about to be written, not used by any
    /// other write of this process or of another one.
    fn part(&self) -> PathBuf {
        let number = self.next_part.fetch_add(1, Ordering::Relaxed);
        self.root
            .join(NEW_DIR)
            .join(format!("{}-{number}.{PART_ENDING}", std::process::id()))
    }

    fn write_part(part: &Path, bytes: &[u8], now: u64) -> io::Result<()> {
        let mut file = File::create(part)?;
        file.write_all(bytes)?;
        file.set_times(FileTimes::new().set_modified(from_unix(now)))?;
        // On the disk before it has its name: a file with a name is whole
        // even when the power goes right after the rename.
        file.sync_all()
    }
}

impl Files for Folder {
    fn scan(&self, now: u64, stale_after: u64, max: usize) -> io::Result<Vec<Found>> {
        // What a stopped client left half written.
        for entry in entries(&self.root.join(NEW_DIR))? {
            let path = entry.path();
            let is_part = path.extension().is_some_and(|ending| ending == PART_ENDING);
            let written = entry
                .metadata()
                .and_then(|metadata| metadata.modified())
                .map(to_unix);
            // A file whose time cannot be read is not one of a client
            // that runs.
            let stale = !written.is_ok_and(|at| now.saturating_sub(at) < stale_after);
            if is_part && stale {
                let _ = remove_file(&path);
            }
        }

        let mut found = Vec::new();
        for fan in entries(&self.root)? {
            let fan_name = fan.file_name();
            let Some(fan_name) = fan_name.to_str().filter(|name| is_fan(name)) else {
                continue;
            };
            for entry in entries(&fan.path())? {
                let name = entry.file_name();
                let Some(hash) = name
                    .to_str()
                    .filter(|name| name.starts_with(fan_name))
                    .and_then(hash_of_name)
                else {
                    // Not a file of the cache: it is left alone.
                    continue;
                };
                let Ok(metadata) = entry.metadata() else {
                    continue;
                };
                if !metadata.is_file() {
                    continue;
                }
                if found.len() >= max {
                    let _ = remove_file(&entry.path());
                    continue;
                }
                found.push(Found {
                    hash,
                    len: metadata.len(),
                    // A time in the future is no later than now.
                    recorded: metadata.modified().map_or(0, to_unix).min(now),
                });
            }
        }
        Ok(found)
    }

    fn read(&self, hash: &PictureHash, max_len: u64) -> io::Result<Vec<u8>> {
        let file = File::open(self.path(hash))?;
        let len = file.metadata()?.len();
        if len > max_len {
            return Err(io::ErrorKind::InvalidData.into());
        }
        let mut bytes = Vec::with_capacity(usize::try_from(len).unwrap_or(0));
        // A file that grows while it is read is not read past the bound.
        file.take(max_len.saturating_add(1))
            .read_to_end(&mut bytes)?;
        if bytes.len() as u64 > max_len {
            return Err(io::ErrorKind::InvalidData.into());
        }
        Ok(bytes)
    }

    fn write(&self, hash: &PictureHash, bytes: &[u8], now: u64) -> io::Result<()> {
        let path = self.path(hash);
        let part = self.part();
        for dir in [path.parent(), part.parent()].into_iter().flatten() {
            create_private(dir)?;
        }
        let written = Self::write_part(&part, bytes, now).and_then(|()| fs::rename(&part, &path));
        if written.is_err() {
            // Nothing half written stays behind.
            let _ = remove_file(&part);
        }
        written
    }

    fn remove(&self, hash: &PictureHash) -> io::Result<()> {
        remove_file(&self.path(hash))
    }

    fn touch(&self, hash: &PictureHash, now: u64) -> io::Result<()> {
        // Opened for writing: the system lets only such a handle set the
        // times of a file. Nothing is written into it.
        OpenOptions::new()
            .write(true)
            .open(self.path(hash))?
            .set_times(FileTimes::new().set_modified(from_unix(now)))
    }

    fn clear(&self) -> io::Result<()> {
        let mut first_error = None;
        let mut remove = |path: &Path| {
            if let Err(error) = remove_file(path) {
                first_error.get_or_insert(error);
            }
        };
        for entry in entries(&self.root.join(NEW_DIR))? {
            let path = entry.path();
            if path.extension().is_some_and(|ending| ending == PART_ENDING) {
                remove(&path);
            }
        }
        for fan in entries(&self.root)? {
            let fan_name = fan.file_name();
            if !fan_name.to_str().is_some_and(is_fan) {
                continue;
            }
            for entry in entries(&fan.path())? {
                let name = entry.file_name();
                if name.to_str().and_then(hash_of_name).is_some() {
                    remove(&entry.path());
                }
            }
        }
        first_error.map_or(Ok(()), Err)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_is_the_hash_in_hexadecimal_and_nothing_else_is_a_name() {
        let hash = PictureHash::of(b"a picture");
        let name = file_name(&hash);
        assert_eq!(name.len(), 128);
        assert!(
            name.bytes()
                .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
        );
        assert_eq!(hash_of_name(&name), Some(hash));
        // Upper case, another length, another character, a path.
        assert_eq!(hash_of_name(&name.to_uppercase()), None);
        assert_eq!(hash_of_name(&name[..126]), None);
        assert_eq!(hash_of_name(&format!("{}zz", &name[..126])), None);
        assert_eq!(hash_of_name(&format!("../{}", &name[..125])), None);
        assert_eq!(hash_of_name(""), None);
    }

    #[test]
    fn a_file_lives_in_the_folder_of_its_first_byte() {
        let folder = Folder::new(PathBuf::from("root"));
        let hash = PictureHash::of(b"a picture");
        let name = file_name(&hash);
        assert_eq!(
            folder.path(&hash),
            Path::new("root").join(&name[..2]).join(&name)
        );
        assert!(is_fan("0f") && is_fan("a9"));
        assert!(!is_fan("new") && !is_fan("0F") && !is_fan("0") && !is_fan(".."));
        // Two writes never share a file.
        assert_ne!(folder.part(), folder.part());
        assert!(folder.part().starts_with(Path::new("root").join(NEW_DIR)));
    }
}
