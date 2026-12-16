//! The pictures kept on disk: profile pictures and the attachments that
//! are shown in place, so that a client that starts again, or enters a
//! party again, does not fetch them a second time
//! (`docs/rust-rewrite/08-client-design.md` section 2).
//!
//! The engine holds pictures in memory ([`crate::pictures`],
//! [`crate::transfer::inline`]); those caches are the first level and keep
//! their bounds. This one is behind them: what memory does not hold is
//! looked for here before a server is asked, and what a server sent is
//! written here after it was checked.
//!
//! - **What is kept.** The bytes a server sent, and nothing about them:
//!   not which server, which member or which message. A file is named by
//!   the SHA-512 of its bytes, as a member record and an attachment record
//!   name it, so one file serves every party and every member that has it.
//! - **Nothing is trusted for its name.** The bytes are hashed before they
//!   are written and again every time they are read. A file whose bytes do
//!   not have the hash of its name (changed on disk, cut short) is removed
//!   and counts as not there ([`CacheCounters::rejected`]); what it is for
//!   (a picture within the bounds of a picture, an attachment of the
//!   length its record states) is checked by whoever asked, as it is for
//!   bytes of a server.
//! - **Where.** A folder the host names ([`EngineConfig::picture_cache`](crate::EngineConfig::picture_cache));
//!   without one nothing is kept on disk. The layout is that of
//!   [`files`]; nothing is written outside the folder.
//! - **The bound.** The bytes of all files stay within a limit the client
//!   database keeps (`parties_store::StorageSettings`), and there are at
//!   most [`DISK_CACHE_MAX_FILES`](crate::limits::DISK_CACHE_MAX_FILES)
//!   files. A write that would pass a bound first removes the files that
//!   were used longest ago. A limit that is lowered removes them at once
//!   ([`Engine::with_store`](crate::Engine::with_store) follows the
//!   setting).
//! - **Used** means read or written. The order is kept in memory and is
//!   exact within a run. On disk it is the time of modification of each
//!   file, which the cache sets itself: when the file is written, and on a
//!   read only when what the file records is older than
//!   [`DISK_CACHE_RECORD_AFTER`](crate::limits::DISK_CACHE_RECORD_AFTER),
//!   so a read costs no write but once a day. The time of last access the
//!   file systems keep is not used: Windows and Linux both leave it stale
//!   on purpose.
//! - **What can go wrong, and what happens then.** A client stopped in the
//!   middle of a write leaves a file without a name, which the next start
//!   removes ([`files`]). A write that fails (a full disk, a folder that
//!   cannot be written) is counted, nothing is said to anybody, the
//!   picture is shown from memory, and no write is tried for
//!   [`DISK_CACHE_REST`](crate::limits::DISK_CACHE_REST). A file that
//!   vanished is not there; the index forgets it. Two clients on one
//!   folder do no harm to each other: a name is given to whole files only,
//!   a read checks the hash, and each of them keeps the folder within the
//!   bound as far as it knows what is in it, which a start reads.
//!
//! Every call that touches the disk blocks; the engine makes them on the
//! blocking pool. [`CacheControl::usage`] never waits.

pub(crate) mod files;
pub(crate) mod index;

use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use parties_proto::bytes::Bytes;
use parties_store::settings::PICTURE_CACHE_RANGE_MIB;
use thiserror::Error;
use tokio::sync::watch;

use self::files::{Files, Folder};
pub use self::index::CacheUsage;
use self::index::{Index, Refused};
use crate::engine::Shared;
use crate::limits::{
    DISK_CACHE_MAX_FILE_LEN, DISK_CACHE_MAX_FILES, DISK_CACHE_PART_STALE, DISK_CACHE_RECORD_AFTER,
    DISK_CACHE_REST,
};
use crate::pictures::PictureHash;

/// The fewest bytes the cache on disk may be limited to: the floor of the
/// setting.
pub const MIN_CACHE_BYTES: u64 = mib(*PICTURE_CACHE_RANGE_MIB.start());

/// The most bytes the cache on disk may be limited to: the ceiling of the
/// setting.
pub const MAX_CACHE_BYTES: u64 = mib(*PICTURE_CACHE_RANGE_MIB.end());

/// That many mebibytes in bytes.
#[must_use]
pub const fn mib(mebibytes: u32) -> u64 {
    mebibytes as u64 * 1024 * 1024
}

// What the floor is for: a cache on disk that holds at least twice what
// the engine holds of such files in memory, and the longest file it
// keeps eight times.
const _: () = assert!(
    MIN_CACHE_BYTES >= 2 * crate::limits::INLINE_CACHE_BYTES as u64
        && MIN_CACHE_BYTES >= 8 * DISK_CACHE_MAX_FILE_LEN
);

/// Why a file was not written to the cache on disk. Nobody is told: the
/// picture is shown from memory, and the cache counts the failure.
#[derive(Debug, Error)]
pub(crate) enum CacheError {
    /// The bytes do not have the hash they were to be kept under.
    #[error("the bytes do not have the hash of their name")]
    HashMismatch,
    /// The file is longer than a file of the cache may be.
    #[error("the file is too long to be kept")]
    TooLong,
    /// A write failed lately, and the disk is given a rest.
    #[error("the cache does not write for now")]
    Resting,
    /// The file system refused.
    #[error("the file could not be written: {0}")]
    Io(#[from] std::io::Error),
}

/// What the cache on disk did so far, for diagnostics and tests. Counts
/// only: no name, no hash.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CacheCounters {
    /// Reads that found the file, with the hash of its name.
    pub hits: u64,
    /// Reads that found no file.
    pub misses: u64,
    /// Files written.
    pub stored: u64,
    /// Files removed to stay within a bound.
    pub evicted: u64,
    /// Files removed because their bytes did not have the hash of their
    /// name, or were longer than a file of the cache may be.
    pub rejected: u64,
    /// Writes that failed: a full disk, a folder that cannot be written.
    pub write_failures: u64,
}

#[derive(Debug, Default)]
struct Counts {
    hits: AtomicU64,
    misses: AtomicU64,
    stored: AtomicU64,
    evicted: AtomicU64,
    rejected: AtomicU64,
    write_failures: AtomicU64,
}

fn count(counter: &AtomicU64, by: usize) {
    counter.fetch_add(by as u64, Ordering::Relaxed);
}

/// The cache on disk. Its methods block, except [`DiskCache::usage`].
pub(crate) struct DiskCache {
    files: Box<dyn Files>,
    /// Plain data: never held across a call that touches the disk.
    index: Mutex<Index>,
    /// Held by whatever changes the folder (a write, a new limit,
    /// emptying, the reading at the start), so that these happen one after
    /// the other. A read does not take it.
    changing: Mutex<()>,
    counts: Counts,
    usage: watch::Sender<CacheUsage>,
}

impl core::fmt::Debug for DiskCache {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("DiskCache")
            .field("usage", &self.usage())
            .finish_non_exhaustive()
    }
}

/// Brings a limit to the range of the setting.
fn bounded(limit: u64) -> u64 {
    limit.clamp(MIN_CACHE_BYTES, MAX_CACHE_BYTES)
}

impl DiskCache {
    /// A cache in the folder `dir`, limited to `limit` bytes. Nothing is
    /// read or created: [`DiskCache::open`] reads the folder.
    pub(crate) fn in_folder(dir: PathBuf, limit: u64) -> Self {
        Self::over(Box::new(Folder::new(dir)), bounded(limit))
    }

    /// A cache over any place of files, with the limit as given.
    fn over(files: Box<dyn Files>, limit: u64) -> Self {
        let index = Index::new(limit, DISK_CACHE_MAX_FILES);
        Self {
            usage: watch::Sender::new(index.usage()),
            files,
            index: Mutex::new(index),
            changing: Mutex::new(()),
            counts: Counts::default(),
        }
    }

    fn index(&self) -> std::sync::MutexGuard<'_, Index> {
        self.index.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn changing(&self) -> std::sync::MutexGuard<'_, ()> {
        self.changing.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Tells whoever follows the usage what it is now.
    fn publish(&self) {
        let usage = self.index().usage();
        self.usage.send_if_modified(|held| {
            let changed = *held != usage;
            *held = usage;
            changed
        });
    }

    /// Deletes files the index gave up to stay within a bound.
    fn delete(&self, gone: &[PictureHash]) {
        for hash in gone {
            // A file that cannot be deleted is found again by the next
            // start, and goes then.
            let _ = self.files.remove(hash);
        }
        count(&self.counts.evicted, gone.len());
    }

    /// Reads what the folder holds, removes what a stopped client left
    /// half written, and brings the folder within the bounds. Until this
    /// ran the cache answers reads all the same, file by file; it then
    /// knows how much there is.
    pub(crate) fn open(&self, now: u64) {
        let _changing = self.changing();
        let found = match self.files.scan(
            now,
            DISK_CACHE_PART_STALE.as_secs(),
            // Twice the bound: what is over it goes by its age, not by
            // the order the folder lists it in.
            DISK_CACHE_MAX_FILES * 2,
        ) {
            Ok(found) => found,
            Err(error) => {
                tracing::debug!(%error, "the folder of the picture cache could not be read");
                return;
            }
        };
        // A file longer than any the cache writes is not the cache's
        // work: it goes unread.
        let (found, too_long): (Vec<_>, Vec<_>) = found
            .into_iter()
            .partition(|file| file.len <= DISK_CACHE_MAX_FILE_LEN);
        for file in &too_long {
            let _ = self.files.remove(&file.hash);
        }
        count(&self.counts.rejected, too_long.len());
        let gone = self.index().merge(found);
        self.delete(&gone);
        self.publish();
    }

    /// The bytes with this hash, when the cache holds them. They have the
    /// hash: a file that does not is removed and is not there.
    pub(crate) fn get(&self, hash: &PictureHash, now: u64) -> Option<Bytes> {
        let bytes = match self.files.read(hash, DISK_CACHE_MAX_FILE_LEN) {
            Ok(bytes) => bytes,
            Err(error) => {
                let unusable = error.kind() == std::io::ErrorKind::InvalidData;
                if unusable {
                    // Longer than anything the cache writes.
                    let _ = self.files.remove(hash);
                    count(&self.counts.rejected, 1);
                } else {
                    count(&self.counts.misses, 1);
                }
                // Not there, or not to be read: the index does not count
                // on it.
                let forgotten = error.kind() == std::io::ErrorKind::NotFound || unusable;
                if forgotten && self.index().remove(hash) {
                    self.publish();
                }
                return None;
            }
        };
        if PictureHash::of(&bytes) != *hash {
            let _ = self.files.remove(hash);
            self.index().remove(hash);
            count(&self.counts.rejected, 1);
            self.publish();
            return None;
        }
        let (record, gone) = {
            let mut index = self.index();
            let record = index.touch(
                *hash,
                bytes.len() as u64,
                now,
                DISK_CACHE_RECORD_AFTER.as_secs(),
            );
            (record, index.trim(hash))
        };
        if record {
            // Once a day at most. A file that cannot record its use is
            // only older than it is when the next start reads the folder.
            let _ = self.files.touch(hash, now);
        }
        if !gone.is_empty() {
            // The read found a file the index did not count, and the
            // folder is over its bound with it.
            let _changing = self.changing();
            self.delete(&gone);
        }
        count(&self.counts.hits, 1);
        self.publish();
        Some(Bytes::from(bytes))
    }

    /// Keeps bytes under their hash. The files that were used longest ago
    /// make room first.
    ///
    /// # Errors
    ///
    /// A [`CacheError`]; the cache holds what it held before, less what
    /// made room.
    pub(crate) fn put(&self, hash: PictureHash, bytes: &[u8], now: u64) -> Result<(), CacheError> {
        if bytes.len() as u64 > DISK_CACHE_MAX_FILE_LEN {
            return Err(CacheError::TooLong);
        }
        if PictureHash::of(bytes) != hash {
            return Err(CacheError::HashMismatch);
        }
        let _changing = self.changing();
        let gone = {
            let mut index = self.index();
            if index.contains(&hash) {
                // The same bytes: nothing to write. Having them again is
                // a use.
                index.touch(hash, bytes.len() as u64, now, u64::MAX);
                return Ok(());
            }
            index
                .admit(&hash, bytes.len() as u64, now)
                .map_err(|refused| match refused {
                    Refused::TooLong => CacheError::TooLong,
                    Refused::Resting => CacheError::Resting,
                })?
        };
        self.delete(&gone);
        if let Err(error) = self.files.write(&hash, bytes, now) {
            self.index()
                .rest_until(now.saturating_add(DISK_CACHE_REST.as_secs()));
            count(&self.counts.write_failures, 1);
            self.publish();
            return Err(CacheError::Io(error));
        }
        self.index().insert(hash, bytes.len() as u64, now);
        count(&self.counts.stored, 1);
        self.publish();
        Ok(())
    }

    /// Sets the limit, brought to the range of the setting, and removes at
    /// once what is over it.
    pub(crate) fn set_limit(&self, limit: u64) {
        self.limit_to(bounded(limit));
    }

    /// Sets the limit as given, and removes at once what is over it.
    fn limit_to(&self, limit: u64) {
        let _changing = self.changing();
        let gone = self.index().set_limit(limit);
        self.delete(&gone);
        self.publish();
    }

    /// Removes every file.
    pub(crate) fn clear(&self) {
        let _changing = self.changing();
        self.index().clear();
        if let Err(error) = self.files.clear() {
            tracing::debug!(%error, "the picture cache could not be emptied");
        }
        self.publish();
    }

    /// How much the cache holds, as far as it knows. Never waits for the
    /// disk.
    pub(crate) fn usage(&self) -> CacheUsage {
        self.index().usage()
    }

    /// The usage as it changes.
    pub(crate) fn watch(&self) -> watch::Receiver<CacheUsage> {
        self.usage.subscribe()
    }

    pub(crate) fn counters(&self) -> CacheCounters {
        let read = |counter: &AtomicU64| counter.load(Ordering::Relaxed);
        CacheCounters {
            hits: read(&self.counts.hits),
            misses: read(&self.counts.misses),
            stored: read(&self.counts.stored),
            evicted: read(&self.counts.evicted),
            rejected: read(&self.counts.rejected),
            write_failures: read(&self.counts.write_failures),
        }
    }
}

/// The pictures an engine keeps on disk: how much there is, and the one
/// control that empties it. From [`Engine::picture_cache`](crate::Engine::picture_cache).
///
/// The limit is a setting of the client database
/// (`parties_store::StorageSettings`); the engine reads it when it starts
/// and follows it when it changes
/// ([`Engine::with_store`](crate::Engine::with_store)).
#[derive(Clone)]
pub struct CacheControl {
    shared: Arc<Shared>,
}

impl core::fmt::Debug for CacheControl {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("CacheControl")
            .field("usage", &self.usage())
            .finish_non_exhaustive()
    }
}

impl CacheControl {
    pub(crate) const fn new(shared: Arc<Shared>) -> Self {
        Self { shared }
    }

    fn disk(&self) -> Option<&Arc<DiskCache>> {
        self.shared.pictures.disk.as_ref()
    }

    /// How many files and bytes the cache on disk holds, and its limit.
    /// `None` for an engine that keeps nothing on disk. Never waits.
    ///
    /// Right after the start the folder is still being read, and the
    /// numbers are of what was read or written since; a host that shows
    /// them follows [`CacheControl::watch`].
    #[must_use]
    pub fn usage(&self) -> Option<CacheUsage> {
        self.disk().map(|disk| disk.usage())
    }

    /// The usage as it changes: a receiver that holds the latest.
    #[must_use]
    pub fn watch(&self) -> Option<watch::Receiver<CacheUsage>> {
        self.disk().map(|disk| disk.watch())
    }

    /// What the cache on disk did so far. All zero for an engine that
    /// keeps nothing on disk.
    #[must_use]
    pub fn counters(&self) -> CacheCounters {
        self.disk().map(|disk| disk.counters()).unwrap_or_default()
    }

    /// Empties the cache: every file on disk is removed, and the engine
    /// forgets the pictures and attachments it holds in memory, so that
    /// nothing of what was kept is handed out again. What a caller was
    /// handed before is the caller's. Whatever is asked for afterwards is
    /// fetched from its server again.
    ///
    /// Returns once the files are gone, with what the cache holds then.
    pub async fn clear(&self) -> Option<CacheUsage> {
        self.shared.pictures.forget();
        let disk = Arc::clone(self.disk()?);
        self.shared
            .runtime
            .spawn_blocking(move || {
                disk.clear();
                disk.usage()
            })
            .await
            .ok()
    }
}

#[cfg(test)]
mod tests;
