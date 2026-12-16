//! The files of the cache on disk: the one place of the cache that
//! touches the file system.
//!
//! [`Files`] is what the cache needs of a folder; [`Folder`] is the folder
//! itself. The cache is written against the trait, so its rules are tested
//! with a folder that fails where a test says so.
//!
//! What a file holds is the cache's business ([`super::seal`]): here a
//! file is bytes under a name.
//!
//! # The layout
//!
//! ```text
//! <root>/
//!   5d0c...9e/               one folder for each server: 32 lowercase
//!                            hexadecimal digits, from its identity key
//!     3f/                    one folder for each first byte of a name
//!       3f9a...c2            a file: 64 lowercase hexadecimal digits
//!     new/
//!       1234-7.part          a file while it is written
//!     key-check              the mark of the key the folder was filled
//!                            with: 32 bytes, not a secret
//! ```
//!
//! A file gets its name only when it is whole: it is written under the
//! `new/` of its server, flushed, and renamed. A client that is stopped in
//! the middle leaves a `.part` file, which the next start removes once it
//! is old enough not to be the write of a client that still runs. The
//! time of modification of a file is the time the cache last recorded a
//! use of it.
//!
//! Everything of a server is in its folder, so removing the folder
//! removes everything of the server.
//!
//! Nothing is created before the first write, and nothing is ever written
//! outside the root.
//!
//! # The layout before the files were sealed
//!
//! Development builds up to 2026-12-16 kept the bytes of a picture as they
//! are, in `<root>/<2 digits>/<128 digits>`, with `<root>/new/` for what
//! was being written. Such files are removed where a start or an emptying
//! finds them; nothing reads them.

use std::fs::{self, File, FileTimes, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use parties_proto::limits::PICTURE_HASH_LEN;

use super::index::Found;
use super::seal::{Entry, FileName, ServerFolder};

/// The folder of the files that are being written.
const NEW_DIR: &str = "new";

/// The file of a server's folder that holds its mark.
const MARK_FILE: &str = "key-check";

/// The ending of a file that is being written.
const PART_ENDING: &str = "part";

/// What the cache needs of the place its files are in. Every call may
/// block: the cache makes them on the blocking pool.
pub(crate) trait Files: Send + Sync + 'static {
    /// Every file of the cache the folder holds, of every server, at most
    /// `max` of them: files beyond that are removed where they are found.
    /// Files that were being written longer than `stale_after` seconds
    /// before `now` are removed as well, and so is whatever is left of
    /// the layout before the files were sealed. A folder that does not
    /// exist holds nothing.
    fn scan(&self, now: u64, stale_after: u64, max: usize) -> io::Result<Vec<Found>>;

    /// The bytes of a file. A file longer than `max_len` is not read:
    /// [`io::ErrorKind::InvalidData`].
    fn read(&self, entry: &Entry, max_len: u64) -> io::Result<Vec<u8>>;

    /// Writes a file, whole or not at all, and records `now` as its last
    /// use.
    fn write(&self, entry: &Entry, bytes: &[u8], now: u64) -> io::Result<()>;

    /// Removes a file. One that is not there is removed.
    fn remove(&self, entry: &Entry) -> io::Result<()>;

    /// Records `now` as the last use of a file.
    fn touch(&self, entry: &Entry, now: u64) -> io::Result<()>;

    /// The mark of a server's folder, when it has one: at most `max_len`
    /// bytes of it.
    fn mark(&self, server: &ServerFolder, max_len: u64) -> io::Result<Option<Vec<u8>>>;

    /// Gives the folder of a server its mark, unless it has one.
    fn set_mark(&self, server: &ServerFolder, mark: &[u8], now: u64) -> io::Result<()>;

    /// Removes the folder of a server with everything in it. One that is
    /// not there is removed.
    fn remove_server(&self, server: &ServerFolder) -> io::Result<()>;

    /// Removes the folders of all servers, and whatever is left of the
    /// layout before the files were sealed.
    fn clear(&self) -> io::Result<()>;
}

fn from_unix(seconds: u64) -> SystemTime {
    UNIX_EPOCH + Duration::from_secs(seconds)
}

fn to_unix(time: SystemTime) -> u64 {
    time.duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_secs())
}

fn is_lower_hex(name: &str, len: usize) -> bool {
    name.len() == len
        && name
            .bytes()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
}

/// Whether `name` is the name of one of the 256 folders of files.
fn is_fan(name: &str) -> bool {
    is_lower_hex(name, 2)
}

/// Whether `name` is the name of a file of the layout before the files
/// were sealed: the SHA-512 of its bytes.
fn is_unsealed(name: &str) -> bool {
    is_lower_hex(name, PICTURE_HASH_LEN * 2)
}

fn is_part(path: &Path) -> bool {
    path.extension().is_some_and(|ending| ending == PART_ENDING)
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

/// Removes a folder with everything in it; one that is not there is
/// removed.
fn remove_tree(path: &Path) -> io::Result<()> {
    match fs::remove_dir_all(path) {
        Err(error) if !absent(&error) => Err(error),
        _ => Ok(()),
    }
}

/// The entries of a folder; one that does not exist, and a file that is
/// in the way of one, have none.
fn entries(dir: &Path) -> io::Result<Vec<fs::DirEntry>> {
    match fs::read_dir(dir) {
        Ok(read) => Ok(read.filter_map(Result::ok).collect()),
        Err(error) if absent(&error) || dir.is_file() => Ok(Vec::new()),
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

    /// Where the folder of a server is.
    pub(crate) fn server(&self, server: &ServerFolder) -> PathBuf {
        self.root.join(server.name())
    }

    /// Where a file is.
    pub(crate) fn path(&self, entry: &Entry) -> PathBuf {
        let name = entry.name.name();
        self.server(&entry.server).join(&name[..2]).join(name)
    }

    /// The path of a file that is about to be written for a server, not
    /// used by any other write of this process or of another one.
    fn part(&self, server: &ServerFolder) -> PathBuf {
        let number = self.next_part.fetch_add(1, Ordering::Relaxed);
        self.server(server)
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

    /// The folders of servers under the root.
    fn servers(&self) -> io::Result<Vec<(ServerFolder, PathBuf)>> {
        Ok(entries(&self.root)?
            .into_iter()
            .filter_map(|entry| {
                let server = entry
                    .file_name()
                    .to_str()
                    .and_then(ServerFolder::from_name)?;
                Some((server, entry.path()))
            })
            .collect())
    }

    /// Removes whatever is left of the layout before the files were
    /// sealed: the files named by a hash, what was being written, and the
    /// folders of both once they are empty. Anything else is left alone.
    fn remove_unsealed(&self) -> io::Result<()> {
        let mut first_error = None;
        let mut remove = |path: &Path| {
            if let Err(error) = remove_file(path) {
                first_error.get_or_insert(error);
            }
        };
        for entry in entries(&self.root)? {
            let name = entry.file_name();
            let Some(name) = name.to_str() else {
                continue;
            };
            let dir = entry.path();
            if name == NEW_DIR {
                for part in entries(&dir)? {
                    if is_part(&part.path()) {
                        remove(&part.path());
                    }
                }
            } else if is_fan(name) {
                for file in entries(&dir)? {
                    if file.file_name().to_str().is_some_and(is_unsealed) {
                        remove(&file.path());
                    }
                }
            } else {
                continue;
            }
            // Only an empty folder goes: one that holds something that is
            // not the cache's stays, with it.
            let _ = fs::remove_dir(&dir);
        }
        first_error.map_or(Ok(()), Err)
    }
}

impl Files for Folder {
    fn scan(&self, now: u64, stale_after: u64, max: usize) -> io::Result<Vec<Found>> {
        // Not worth failing a start for: what cannot be removed now is
        // found again by the next start.
        let _ = self.remove_unsealed();

        let mut found = Vec::new();
        for (server, dir) in self.servers()? {
            // What a stopped client left half written.
            for entry in entries(&dir.join(NEW_DIR))? {
                let path = entry.path();
                let written = entry
                    .metadata()
                    .and_then(|metadata| metadata.modified())
                    .map(to_unix);
                // A file whose time cannot be read is not one of a client
                // that runs.
                let stale = !written.is_ok_and(|at| now.saturating_sub(at) < stale_after);
                if is_part(&path) && stale {
                    let _ = remove_file(&path);
                }
            }
            for fan in entries(&dir)? {
                let fan_name = fan.file_name();
                let Some(fan_name) = fan_name.to_str().filter(|name| is_fan(name)) else {
                    continue;
                };
                for entry in entries(&fan.path())? {
                    let name = entry.file_name();
                    let Some(name) = name
                        .to_str()
                        .filter(|name| name.starts_with(fan_name))
                        .and_then(FileName::from_name)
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
                        entry: Entry { server, name },
                        len: metadata.len(),
                        // A time in the future is no later than now.
                        recorded: metadata.modified().map_or(0, to_unix).min(now),
                    });
                }
            }
        }
        Ok(found)
    }

    fn read(&self, entry: &Entry, max_len: u64) -> io::Result<Vec<u8>> {
        let file = File::open(self.path(entry))?;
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

    fn write(&self, entry: &Entry, bytes: &[u8], now: u64) -> io::Result<()> {
        let path = self.path(entry);
        let part = self.part(&entry.server);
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

    fn remove(&self, entry: &Entry) -> io::Result<()> {
        remove_file(&self.path(entry))
    }

    fn touch(&self, entry: &Entry, now: u64) -> io::Result<()> {
        // Opened for writing: the system lets only such a handle set the
        // times of a file. Nothing is written into it.
        OpenOptions::new()
            .write(true)
            .open(self.path(entry))?
            .set_times(FileTimes::new().set_modified(from_unix(now)))
    }

    fn mark(&self, server: &ServerFolder, max_len: u64) -> io::Result<Option<Vec<u8>>> {
        let file = match File::open(self.server(server).join(MARK_FILE)) {
            Ok(file) => file,
            Err(error) if absent(&error) => return Ok(None),
            Err(error) => return Err(error),
        };
        let mut mark = Vec::new();
        file.take(max_len).read_to_end(&mut mark)?;
        Ok(Some(mark))
    }

    fn set_mark(&self, server: &ServerFolder, mark: &[u8], now: u64) -> io::Result<()> {
        let path = self.server(server).join(MARK_FILE);
        if path.is_file() {
            return Ok(());
        }
        // Whole or not there, like every file of the cache.
        let part = self.part(server);
        if let Some(dir) = part.parent() {
            create_private(dir)?;
        }
        let written = Self::write_part(&part, mark, now).and_then(|()| fs::rename(&part, &path));
        if written.is_err() {
            let _ = remove_file(&part);
        }
        written
    }

    fn remove_server(&self, server: &ServerFolder) -> io::Result<()> {
        remove_tree(&self.server(server))
    }

    fn clear(&self) -> io::Result<()> {
        let mut first_error = self.remove_unsealed().err();
        for (_, dir) in self.servers()? {
            if let Err(error) = remove_tree(&dir) {
                first_error.get_or_insert(error);
            }
        }
        first_error.map_or(Ok(()), Err)
    }
}

#[cfg(test)]
mod tests {
    use super::super::seal::tests::keys;
    use super::*;
    use crate::pictures::PictureHash;

    #[test]
    fn a_file_lives_in_the_folder_of_its_server_and_of_its_first_byte() {
        let folder = Folder::new(PathBuf::from("root"));
        let entry = keys(3).entry(&PictureHash::of(b"a picture"));
        let server = entry.server.name();
        let name = entry.name.name();
        assert_eq!((server.len(), name.len()), (32, 64));
        assert_eq!(
            folder.path(&entry),
            Path::new("root").join(&server).join(&name[..2]).join(&name)
        );
        assert_eq!(
            folder.server(&entry.server),
            Path::new("root").join(&server)
        );
        assert!(is_fan("0f") && is_fan("a9"));
        assert!(!is_fan("new") && !is_fan("0F") && !is_fan("0") && !is_fan(".."));
        // Two writes never share a file, and a file that is being written
        // is in the folder of its server.
        assert_ne!(folder.part(&entry.server), folder.part(&entry.server));
        assert!(
            folder
                .part(&entry.server)
                .starts_with(Path::new("root").join(&server).join(NEW_DIR))
        );
    }

    #[test]
    fn the_names_of_the_layout_before_the_files_were_sealed_are_told_apart() {
        let hash = PictureHash::of(b"a picture");
        let old = super::super::seal::hex(hash.as_bytes());
        assert!(is_unsealed(&old));
        assert!(!is_unsealed(&old[..64]));
        assert!(!is_unsealed(&old.to_uppercase()));
        // A name of today is no name of then, and the other way round.
        let entry = keys(3).entry(&hash);
        assert!(!is_unsealed(&entry.name.name()));
        assert_eq!(FileName::from_name(&old), None);
        assert_eq!(ServerFolder::from_name(&old[..2]), None);
        assert!(!is_fan(&entry.server.name()));
    }
}
