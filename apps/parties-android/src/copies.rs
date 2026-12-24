//! Copies of the files the user chose.
//!
//! What the user chooses is an address and no path: another application, the
//! provider, reads the file out to us, and may be a cloud that fetches it
//! first. The engine takes paths. So each file is copied into a directory of
//! our cache first, under the name the provider tells, each into a directory
//! of its own so that two files of one name keep it.
//!
//! The provider is not trusted: it may tell any name, write without end, or
//! never answer. The name is cleaned ([`file_name`]), the size is held to what
//! the phone has room for ([`RESERVE`]), and a copy that does not grow is
//! given up ([`MAX_SILENCE`]). A thread that waits for such a provider cannot
//! be stopped; it is left behind, and there may be [`MAX_COPYING`] of them.
//!
//! Only the copies are ours to delete. All of them go when the client starts
//! ([`Copies::empty`]): while it runs, the engine reads an upload whenever its
//! turn comes, and the state does not say which file a row is of.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::time::{Duration, Instant};
use std::{fs, io, thread};

use parties_phone::file_names::file_name;

/// What a copy leaves free of the storage: the system and the database need
/// room to write too. A party's own limit for uploads can be larger than any
/// phone, so it bounds nothing here.
pub const RESERVE: u64 = 256 * 1024 * 1024;

/// How long a copy may stand still before it is given up. A provider that
/// fetches the file from a cloud writes nothing until it has it.
pub const MAX_SILENCE: Duration = Duration::from_secs(120);

/// How many copies there are at once, with those that were given up and still
/// wait for their provider.
pub const MAX_COPYING: usize = 4;

/// How often a copy is looked at while it runs, and whether the client ends.
const LOOK: Duration = Duration::from_millis(100);

/// Why there is no copy.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum NotCopied {
    /// The provider did not give the file.
    #[error("the file could not be read")]
    Unreadable,
    /// The phone has no room for it.
    #[error("there is no room for the file")]
    NoRoom,
    /// The provider said nothing for too long.
    #[error("the file did not come")]
    Silent,
    /// The client ends.
    #[error("the client ends")]
    Ended,
}

/// What reads a chosen file. Each of these may take as long as it likes.
pub trait Provider: Send + Sync {
    /// The name the file has where it is, if that is known.
    fn name_of(&self, address: &str) -> Option<String>;

    /// How many bytes the storage of the copies has free.
    fn free_bytes(&self) -> u64;

    /// Writes the file to `to`, a new file in a directory that is there, and
    /// no more than `most` bytes of it. It gives up when its file is deleted.
    ///
    /// # Errors
    ///
    /// Why there is no whole copy; what was written is left.
    fn copy(&self, address: &str, to: &Path, most: u64) -> Result<(), NotCopied>;
}

/// One of the copies that are being made.
struct Copying(Arc<AtomicUsize>);

impl Copying {
    fn begin(running: &Arc<AtomicUsize>) -> Option<Self> {
        let one_more = |now| (now < MAX_COPYING).then_some(now + 1);
        running
            .fetch_update(Ordering::AcqRel, Ordering::Acquire, one_more)
            .ok()?;
        Some(Self(Arc::clone(running)))
    }
}

impl Drop for Copying {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::AcqRel);
    }
}

/// The directory of the copies.
pub struct Copies {
    directory: PathBuf,
    next: AtomicU32,
    running: Arc<AtomicUsize>,
    silence: Duration,
}

impl Copies {
    /// The copies in `directory`, which is theirs alone. What an earlier run
    /// left in it is deleted.
    #[must_use]
    pub fn empty(directory: PathBuf) -> Self {
        remove(&directory);
        Self {
            directory,
            next: AtomicU32::new(0),
            running: Arc::default(),
            silence: MAX_SILENCE,
        }
    }

    /// Copies the file at `address` and returns the path of the copy. Blocks
    /// until it is there, for as long as it grows and `has_ended` says no.
    ///
    /// # Errors
    ///
    /// Why there is none; nothing of it is left then.
    pub fn take(
        &self,
        provider: &Arc<dyn Provider>,
        address: &str,
        has_ended: impl Fn() -> bool,
    ) -> Result<PathBuf, NotCopied> {
        let copying = Copying::begin(&self.running).ok_or(NotCopied::Silent)?;
        let number = self.next.fetch_add(1, Ordering::Relaxed);
        let directory = self.directory.join(number.to_string());
        // Here and not on the other thread, which may come to it after it was
        // given up.
        fs::create_dir_all(&directory).map_err(|error| no_place(&error))?;
        let copied = self.watched(copying, provider, address, &directory, has_ended);
        if copied.is_err() {
            remove(&directory);
        }
        copied
    }

    /// Copies on a thread of its own, and looks after it.
    fn watched(
        &self,
        copying: Copying,
        provider: &Arc<dyn Provider>,
        address: &str,
        directory: &Path,
        has_ended: impl Fn() -> bool,
    ) -> Result<PathBuf, NotCopied> {
        let (done, comes) = mpsc::channel();
        let work = {
            let (provider, address) = (Arc::clone(provider), address.to_owned());
            let directory = directory.to_owned();
            move || {
                let name = provider.name_of(&address).unwrap_or_default();
                let to = directory.join(file_name(&name));
                let most = provider.free_bytes().saturating_sub(RESERVE);
                let copied = provider.copy(&address, &to, most).map(|()| to);
                // Nobody waits any more for one that was given up.
                let _ = done.send(copied);
                drop(copying);
            }
        };
        thread::Builder::new()
            .name("parties-copy".to_owned())
            .spawn(work)
            .map_err(|error| no_place(&error))?;
        let mut size = 0;
        let mut grew = Instant::now();
        loop {
            match comes.recv_timeout(LOOK) {
                Ok(copied) => return copied,
                // It ended without a word: it panicked.
                Err(RecvTimeoutError::Disconnected) => return Err(NotCopied::Unreadable),
                Err(RecvTimeoutError::Timeout) => {}
            }
            if has_ended() {
                return Err(NotCopied::Ended);
            }
            let now = size_of(directory);
            if now != size {
                (size, grew) = (now, Instant::now());
            } else if grew.elapsed() >= self.silence {
                return Err(NotCopied::Silent);
            }
        }
    }
}

/// The size of the one file in `directory`; 0 before it is there.
fn size_of(directory: &Path) -> u64 {
    let files = fs::read_dir(directory).into_iter().flatten().flatten();
    files
        .filter_map(|file| file.metadata().ok())
        .map(|file| file.len())
        .sum()
}

/// The storage has no place for a directory or the phone none for a thread.
fn no_place(error: &io::Error) -> NotCopied {
    tracing::warn!(kind = ?error.kind(), "a chosen file could not be copied");
    NotCopied::NoRoom
}

/// Deletes a directory with what is in it. A link in it is deleted and not
/// followed.
fn remove(directory: &Path) {
    match fs::remove_dir_all(directory) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => {
            tracing::warn!(kind = ?error.kind(), "copies of chosen files were left");
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests;
