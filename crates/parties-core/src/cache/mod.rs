//! The pictures kept on disk: profile pictures and the attachments that
//! are shown in place, so that a client that starts again, or enters a
//! party again, does not fetch them a second time
//! (`docs/rust-rewrite/08-client-design.md` sections 2 and 6.4).
//!
//! The engine holds pictures in memory ([`crate::pictures`],
//! [`crate::transfer::inline`]); those caches are the first level and keep
//! their bounds. This one is behind them: what memory does not hold is
//! looked for here before a server is asked, and what a server sent is
//! written here after it was checked.
//!
//! - **What is kept.** The bytes a server sent, sealed with a key that
//!   server gives every member at sign-in and the client never writes
//!   down ([`seal`] says how). A file is in the folder of its server and
//!   named by a keyed hash of the SHA-512 of its content: neither the
//!   name nor the bytes tell which picture it is to somebody who does not
//!   have the key. The same picture from two servers is two files.
//! - **Who can read it.** A session that is signed in, and nobody else:
//!   without the key of the server a file is counted and removed, never
//!   read. A client that was started and has not signed in to a party
//!   shows nothing of it from disk.
//! - **Nothing is trusted for its name.** A file opens only with the key
//!   and under the name it was sealed for, and what comes out is hashed
//!   again: it must have the hash it was asked for by. A file that fails
//!   either (changed on disk, cut short, moved to another name, sealed
//!   with another key) is removed and counts as not there
//!   ([`CacheCounters::rejected`]); what it is for (a picture within the
//!   bounds of a picture, an attachment of the length its record states)
//!   is checked by whoever asked, as it is for bytes of a server.
//! - **When a server's files go at once.** When a session ends because
//!   the member was kicked or banned, and when the party leaves the list
//!   of the client database: the folder of that server is removed, and
//!   the keys are given up ([`DiskCache::remove_server`]). And when a
//!   session finds that the folder was filled with another cache key
//!   than the one it was given (the folder holds a mark of its key,
//!   [`seal`]): those files can be neither found nor opened any more.
//! - **Where.** A folder the host names ([`EngineConfig::picture_cache`](crate::EngineConfig::picture_cache));
//!   without one nothing is kept on disk. The layout is that of
//!   [`files`]; nothing is written outside the folder.
//! - **The bound.** The bytes of all files of all servers, as they are on
//!   disk, stay within a limit the client database keeps
//!   (`parties_store::StorageSettings`), and there are at most
//!   [`DISK_CACHE_MAX_FILES`](crate::limits::DISK_CACHE_MAX_FILES)
//!   files. A write that would pass a bound first removes the files that
//!   were used longest ago, whichever server they are of and whether or
//!   not this run has its key. A limit that is lowered removes them at
//!   once ([`Engine::with_store`](crate::Engine::with_store) follows the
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
//!   a read checks what it opens, and each of them keeps the folder
//!   within the bound as far as it knows what is in it, which a start
//!   reads.
//! - **What a start removes.** Files of the layout before the files were
//!   sealed ([`files`]): they are not carried over.
//!
//! Every call that touches the disk blocks; the engine makes them on the
//! blocking pool. [`CacheControl::usage`] never waits.

pub(crate) mod files;
pub(crate) mod index;
pub(crate) mod seal;

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError, Weak};

use parties_identity::PublicKey;
use parties_proto::bytes::Bytes;
use parties_store::settings::PICTURE_CACHE_RANGE_MIB;
use thiserror::Error;
use tokio::sync::watch;

use self::files::{Files, Folder};
pub use self::index::CacheUsage;
use self::index::{Index, Refused};
use self::seal::{
    CHECK_LEN, CacheSecret, Entry, NONCE_LEN, SEAL_OVERHEAD, ServerFolder, ServerKeys,
};
use crate::engine::Shared;
use crate::limits::{
    DISK_CACHE_MAX_FILE_LEN, DISK_CACHE_MAX_FILES, DISK_CACHE_PART_STALE, DISK_CACHE_RECORD_AFTER,
    DISK_CACHE_REST,
};
use crate::pictures::PictureHash;

/// The longest file of the cache as it is on disk: the longest content
/// and what sealing adds.
const MAX_SEALED_LEN: u64 = DISK_CACHE_MAX_FILE_LEN + SEAL_OVERHEAD;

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
// keeps seven times (eight, but for the few bytes sealing adds to each).
const _: () = assert!(
    MIN_CACHE_BYTES >= 2 * crate::limits::INLINE_CACHE_BYTES as u64
        && MIN_CACHE_BYTES >= 7 * MAX_SEALED_LEN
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
    /// The keys of the server were given up: its folder was removed.
    #[error("the files of this server are no longer kept")]
    GivenUp,
    /// The file could not be sealed: the system gave no random numbers.
    #[error("the file could not be sealed")]
    Seal,
    /// The file system refused.
    #[error("the file could not be written: {0}")]
    Io(#[from] std::io::Error),
}

/// What the cache on disk did so far, for diagnostics and tests. Counts
/// only: no name, no hash.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CacheCounters {
    /// Reads that found the file, and opened it to the content that was
    /// asked for.
    pub hits: u64,
    /// Reads that found no file.
    pub misses: u64,
    /// Files written.
    pub stored: u64,
    /// Files removed to stay within a bound.
    pub evicted: u64,
    /// Files removed because they did not open to the content they were
    /// asked for by (changed, cut short, moved, sealed with another key),
    /// were longer than a file of the cache may be, or were in a folder
    /// that another cache key filled.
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

/// The keys that are out, by the folder of their server.
type Entered = BTreeMap<ServerFolder, Vec<Weak<ServerKeys>>>;

/// Where the nonce of a file comes from: the operating system's random
/// numbers, or what a test says.
type Nonces = Box<dyn Fn() -> Option<[u8; NONCE_LEN]> + Send + Sync>;

fn random_nonce() -> Option<[u8; NONCE_LEN]> {
    let mut nonce = [0; NONCE_LEN];
    getrandom::fill(&mut nonce).ok()?;
    Some(nonce)
}

/// The cache on disk. Its methods block, except [`DiskCache::usage`] and
/// [`DiskCache::enter`].
pub(crate) struct DiskCache {
    files: Box<dyn Files>,
    /// Plain data: never held across a call that touches the disk.
    index: Mutex<Index>,
    /// Held by whatever changes the folder (a write, a new limit,
    /// emptying, removing the folder of a server, the reading at the
    /// start), so that these happen one after the other. A read does not
    /// take it.
    changing: Mutex<()>,
    /// The keys the sessions hold, by the folder of their server, so that
    /// removing a folder gives up the keys that would fill it again. At
    /// most one entry for each session the engine has (two sessions may
    /// be to one server); the keys themselves are the sessions'.
    entered: Mutex<Entered>,
    nonces: Nonces,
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
            entered: Mutex::new(BTreeMap::new()),
            nonces: Box::new(random_nonce),
            counts: Counts::default(),
        }
    }

    fn index(&self) -> std::sync::MutexGuard<'_, Index> {
        self.index.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn changing(&self) -> std::sync::MutexGuard<'_, ()> {
        self.changing.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn entered(&self) -> std::sync::MutexGuard<'_, Entered> {
        self.entered.lock().unwrap_or_else(PoisonError::into_inner)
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
    fn delete(&self, gone: &[Entry]) {
        for entry in gone {
            // A file that cannot be deleted is found again by the next
            // start, and goes then.
            let _ = self.files.remove(entry);
        }
        count(&self.counts.evicted, gone.len());
    }

    /// A session signed in to the server with the identity key `server`
    /// and was given its cache key: the keys its files are read and
    /// written with from now on. They are the session's to hold; the
    /// cache remembers only that they are out, so that removing the
    /// folder of the server gives them up. Touches no file.
    ///
    /// `None` only if the keys cannot be derived, which does not happen.
    pub(crate) fn enter(
        &self,
        secret: &CacheSecret,
        server: &PublicKey,
    ) -> Option<Arc<ServerKeys>> {
        let keys = Arc::new(ServerKeys::derive(secret, server)?);
        let mut entered = self.entered();
        // The sessions that are over left entries that lead nowhere.
        entered.retain(|_, held| {
            held.retain(|keys| keys.strong_count() > 0);
            !held.is_empty()
        });
        entered
            .entry(keys.folder())
            .or_default()
            .push(Arc::downgrade(&keys));
        Some(keys)
    }

    /// Removes the folder of a server with everything in it, and gives up
    /// the keys a session holds for it: the member was removed from the
    /// server, or left it. What the session reads or writes afterwards
    /// with those keys is not there and is not kept; a session that signs
    /// in again enters anew.
    pub(crate) fn remove_server(&self, server: &ServerFolder) {
        let _changing = self.changing();
        // Given up while no write runs: none that started before can
        // finish after the folder is gone, and none starts afterwards.
        let held = self.entered().remove(server).unwrap_or_default();
        for keys in held.iter().filter_map(Weak::upgrade) {
            keys.revoke();
        }
        self.index().remove_server(server);
        if let Err(error) = self.files.remove_server(server) {
            tracing::debug!(%error, "the pictures of a server could not be removed");
        }
        self.publish();
    }

    /// Reads what the folder holds, removes what a stopped client left
    /// half written and what is left of the layout before the files were
    /// sealed, and brings the folder within the bounds. Until this ran
    /// the cache answers reads all the same, file by file; it then knows
    /// how much there is.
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
            .partition(|file| file.len <= MAX_SEALED_LEN);
        for file in &too_long {
            let _ = self.files.remove(&file.entry);
        }
        count(&self.counts.rejected, too_long.len());
        let gone = self.index().merge(found);
        self.delete(&gone);
        self.publish();
    }

    /// Looks, once for each set of keys, whether the folder of their
    /// server was filled with them: a folder with the mark of another
    /// cache key, or with none, holds files these keys can neither find
    /// nor open, and is emptied. The caller holds `changing`.
    fn check_folder(&self, keys: &ServerKeys) {
        if keys.checked() {
            return;
        }
        let server = keys.folder();
        let mark = self.files.mark(&server, CHECK_LEN as u64 + 1);
        if !matches!(&mark, Ok(Some(mark)) if mark[..] == keys.check()[..]) {
            let known = self.index().remove_server(&server);
            count(&self.counts.rejected, known);
            // A folder that is not there is removed.
            if let Err(error) = self.files.remove_server(&server) {
                tracing::debug!(%error, "the pictures of another key could not be removed");
            }
            self.publish();
        }
        keys.set_checked();
    }

    /// A file is not what it was asked for by: it goes, and is not there.
    fn reject(&self, entry: &Entry) {
        let _ = self.files.remove(entry);
        self.index().remove(entry);
        count(&self.counts.rejected, 1);
        self.publish();
    }

    /// The bytes with this hash, when the cache holds them for the server
    /// of `keys`. They have the hash: a file that does not open with the
    /// keys, or opens to other bytes, is removed and is not there.
    pub(crate) fn get(&self, keys: &ServerKeys, hash: &PictureHash, now: u64) -> Option<Bytes> {
        if keys.revoked() {
            return None;
        }
        if !keys.checked() {
            let _changing = self.changing();
            self.check_folder(keys);
        }
        let entry = keys.entry(hash);
        let sealed = match self.files.read(&entry, MAX_SEALED_LEN) {
            Ok(sealed) => sealed,
            Err(error) => {
                let unusable = error.kind() == std::io::ErrorKind::InvalidData;
                if unusable {
                    // Longer than anything the cache writes.
                    let _ = self.files.remove(&entry);
                    count(&self.counts.rejected, 1);
                } else {
                    count(&self.counts.misses, 1);
                }
                // Not there, or not to be read: the index does not count
                // on it.
                let forgotten = error.kind() == std::io::ErrorKind::NotFound || unusable;
                if forgotten && self.index().remove(&entry) {
                    self.publish();
                }
                return None;
            }
        };
        let len = sealed.len() as u64;
        // The tag says that these keys sealed the file under this name;
        // the hash says that what they sealed is what is asked for.
        let Some(bytes) = keys
            .open(&entry, sealed)
            .filter(|bytes| PictureHash::of(bytes) == *hash)
        else {
            self.reject(&entry);
            return None;
        };
        let (record, gone) = {
            let mut index = self.index();
            let record = index.touch(entry, len, now, DISK_CACHE_RECORD_AFTER.as_secs());
            (record, index.trim(&entry))
        };
        if record {
            // Once a day at most. A file that cannot record its use is
            // only older than it is when the next start reads the folder.
            let _ = self.files.touch(&entry, now);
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

    /// Keeps bytes under their hash, sealed for the server of `keys`. The
    /// files that were used longest ago make room first.
    ///
    /// # Errors
    ///
    /// A [`CacheError`]; the cache holds what it held before, less what
    /// made room.
    pub(crate) fn put(
        &self,
        keys: &ServerKeys,
        hash: PictureHash,
        bytes: &[u8],
        now: u64,
    ) -> Result<(), CacheError> {
        if bytes.len() as u64 > DISK_CACHE_MAX_FILE_LEN {
            return Err(CacheError::TooLong);
        }
        if PictureHash::of(bytes) != hash {
            return Err(CacheError::HashMismatch);
        }
        let entry = keys.entry(&hash);
        let len = bytes.len() as u64 + SEAL_OVERHEAD;
        let _changing = self.changing();
        // Under the lock: the folder of the server is not removed between
        // this and the write.
        if keys.revoked() {
            return Err(CacheError::GivenUp);
        }
        self.check_folder(keys);
        let gone = {
            let mut index = self.index();
            if index.contains(&entry) {
                // The same bytes: nothing to write. Having them again is
                // a use.
                index.touch(entry, len, now, u64::MAX);
                return Ok(());
            }
            index
                .admit(&entry, len, now)
                .map_err(|refused| match refused {
                    Refused::TooLong => CacheError::TooLong,
                    Refused::Resting => CacheError::Resting,
                })?
        };
        self.delete(&gone);
        let sealed = (self.nonces)()
            .and_then(|nonce| keys.seal(&entry, nonce, bytes))
            .ok_or(CacheError::Seal);
        let written = sealed.and_then(|sealed| {
            debug_assert_eq!(sealed.len() as u64, len);
            // The mark first: a folder with files and no mark is one the
            // next run would empty.
            self.files
                .set_mark(&entry.server, keys.check(), now)
                .and_then(|()| self.files.write(&entry, &sealed, now))
                .map_err(CacheError::Io)
        });
        if let Err(error) = written {
            self.index()
                .rest_until(now.saturating_add(DISK_CACHE_REST.as_secs()));
            count(&self.counts.write_failures, 1);
            self.publish();
            return Err(error);
        }
        self.index().insert(entry, len, now);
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

    /// Removes every file, of every server. The keys the sessions hold
    /// stay good: what they fetch from now on is kept again.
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
