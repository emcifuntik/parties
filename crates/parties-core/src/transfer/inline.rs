//! Attachments held in memory, to be shown in place: the picture of an
//! image in a message.
//!
//! A download goes to a path the user chose. A client that shows an image
//! where its message is needs the bytes without asking anybody for a path,
//! so the engine fetches such an attachment into memory, on the same
//! download stream and with the same checks, and keeps it in a cache of its
//! own.
//!
//! - **Asking.** [`SessionHandle::inline_attachment`](crate::SessionHandle::inline_attachment)
//!   answers at once: the bytes, "not yet", or "not to be had". "Not yet"
//!   has queued a fetch; when it ends the session publishes
//!   [`Change::Inline`](crate::Change::Inline) with the hash, and the next
//!   question is answered with the bytes.
//!   Meanwhile
//!   [`SessionHandle::inline_received`](crate::SessionHandle::inline_received)
//!   says how much has arrived, for whoever shows that. What did not come
//!   is asked for again after a while, or at once when the user says so
//!   ([`SessionHandle::retry_inline_attachment`](crate::SessionHandle::retry_inline_attachment)).
//! - **What is fetched.** Only an attachment of at most
//!   [`MAX_INLINE_LEN`](crate::limits::MAX_INLINE_LEN) bytes: the whole
//!   file is in memory while it arrives. Whether it is worth fetching (it
//!   says it is an image, its message is on show) is the caller's to
//!   decide; the engine fetches nothing by itself.
//! - **Checking.** What a server sends is taken only when it is exactly as
//!   long as the attachment record says and has its SHA-512. The engine
//!   does not look at what the bytes are: decoding them, and deciding what
//!   they are from their content and not from the media type or the name
//!   of the record, is the caller's.
//! - **Once.** An attachment is named by its SHA-512, as a profile picture
//!   is: the same file in two messages, or on two servers, is fetched once,
//!   and one that is being fetched is not asked for again.
//! - **Budget.** The cache holds at most
//!   [`INLINE_CACHE_BYTES`](crate::limits::INLINE_CACHE_BYTES) in at most
//!   [`MAX_CACHED_INLINE`](crate::limits::MAX_CACHED_INLINE) files; what was
//!   asked for longest ago goes first. It is in memory.
//! - **On disk.** Behind it is the cache on disk of the engine
//!   ([`crate::cache`]), when the host gave it a folder: a file memory
//!   does not hold is looked for there before the server is asked, and a
//!   file the server sent is written there. What the disk hands out has
//!   the hash of the record, and is taken only when it is as long as the
//!   record says.
//! - **Cost.** A fetch runs on one of the four file streams of the
//!   connection, at most
//!   [`MAX_ACTIVE_INLINE_FETCHES`](crate::limits::MAX_ACTIVE_INLINE_FETCHES)
//!   at once, and only on a stream no upload or download of the user is
//!   waiting for.
//!
//! A fetch tells the server that this member asked for the file, as a
//! download does. A server already knows that the member receives the
//! messages of the channel; it does not otherwise learn which of them are
//! on show.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use parties_proto::bytes::Bytes;
use tokio::time::Instant;

use crate::pictures::PictureHash;

/// What the engine has of an attachment that is shown in place.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum InlineLookup {
    /// The file: every byte of it, with the SHA-512 of the attachment
    /// record. What the bytes are is not checked.
    Ready(Bytes),
    /// Not yet: it waits to be fetched or is being fetched, and
    /// [`Change::Inline`](crate::Change::Inline) says when to ask again.
    Pending,
    /// Not to be had: the record has no id or no SHA-512, the file is
    /// empty or longer than [`MAX_INLINE_LEN`](crate::limits::MAX_INLINE_LEN),
    /// or the server did not send it lately. One that failed is asked for
    /// again after
    /// [`INLINE_RETRY_AFTER`](crate::limits::INLINE_RETRY_AFTER).
    Unavailable,
}

struct Held {
    bytes: Bytes,
    /// When the file was last asked for, on the cache's own counter.
    used: u64,
}

/// Files by hash, least recently used first out. Pure: a map with two
/// bounds, and the list of what did not come.
pub(crate) struct InlineCache {
    rows: BTreeMap<PictureHash, Held>,
    /// The bytes of all files held.
    bytes: usize,
    clock: u64,
    max_bytes: usize,
    max_rows: usize,
    /// Hashes no file came for, and when to ask again.
    missing: BTreeMap<PictureHash, Instant>,
    max_missing: usize,
    /// The bytes that have arrived of each file that is being fetched: at
    /// most [`MAX_ACTIVE_INLINE_FETCHES`](crate::limits::MAX_ACTIVE_INLINE_FETCHES)
    /// for each session.
    fetching: BTreeMap<PictureHash, Arc<AtomicU64>>,
}

impl InlineCache {
    pub(crate) fn new(max_bytes: usize, max_rows: usize, max_missing: usize) -> Self {
        Self {
            rows: BTreeMap::new(),
            bytes: 0,
            clock: 0,
            max_bytes,
            max_rows: max_rows.max(1),
            missing: BTreeMap::new(),
            max_missing: max_missing.max(1),
            fetching: BTreeMap::new(),
        }
    }

    /// The file with this hash. Asking keeps it in the cache longer.
    pub(crate) fn get(&mut self, hash: &PictureHash) -> Option<Bytes> {
        self.clock += 1;
        let row = self.rows.get_mut(hash)?;
        row.used = self.clock;
        Some(row.bytes.clone())
    }

    /// Whether the cache holds the file, without touching it.
    pub(crate) fn contains(&self, hash: &PictureHash) -> bool {
        self.rows.contains_key(hash)
    }

    /// Adds a file. The files that were asked for longest ago make room,
    /// until the cache is within its bounds again; the file that was just
    /// added stays, whatever its size.
    pub(crate) fn insert(&mut self, hash: PictureHash, bytes: Bytes) {
        self.clock += 1;
        self.missing.remove(&hash);
        let len = bytes.len();
        if let Some(old) = self.rows.insert(
            hash,
            Held {
                bytes,
                used: self.clock,
            },
        ) {
            self.bytes -= old.bytes.len();
        }
        self.bytes += len;
        while self.rows.len() > self.max_rows || self.bytes > self.max_bytes {
            let oldest = self
                .rows
                .iter()
                .filter(|(held, _)| **held != hash)
                .min_by_key(|(_, row)| row.used)
                .map(|(held, _)| *held);
            let Some(oldest) = oldest else {
                break;
            };
            if let Some(row) = self.rows.remove(&oldest) {
                self.bytes -= row.bytes.len();
            }
        }
    }

    /// Remembers that no file came for a hash, until `until`.
    pub(crate) fn set_missing(&mut self, hash: PictureHash, until: Instant) {
        if self.missing.len() >= self.max_missing && !self.missing.contains_key(&hash) {
            // The entry that runs out first makes room.
            let first = self
                .missing
                .iter()
                .min_by_key(|(_, until)| **until)
                .map(|(held, _)| *held);
            if let Some(first) = first {
                self.missing.remove(&first);
            }
        }
        self.missing.insert(hash, until);
    }

    /// Whether a hash is known to have no file right now.
    pub(crate) fn is_missing(&mut self, hash: &PictureHash, now: Instant) -> bool {
        match self.missing.get(hash) {
            Some(until) if *until > now => true,
            Some(_) => {
                self.missing.remove(hash);
                false
            }
            None => false,
        }
    }

    /// Forgets that no file came for a hash.
    pub(crate) fn forget_missing(&mut self, hash: &PictureHash) {
        self.missing.remove(hash);
    }

    /// A fetch of the file began, and counts what arrives in `received`.
    pub(crate) fn fetching(&mut self, hash: PictureHash, received: Arc<AtomicU64>) {
        self.fetching.insert(hash, received);
    }

    /// The fetch of the file ended, however it did.
    pub(crate) fn fetched(&mut self, hash: &PictureHash) {
        self.fetching.remove(hash);
    }

    /// How many bytes of a file have arrived, while it is being fetched.
    pub(crate) fn received(&self, hash: &PictureHash) -> Option<u64> {
        let received = self.fetching.get(hash)?;
        Some(received.load(Ordering::Relaxed))
    }

    /// How many files the cache holds.
    pub(crate) fn len(&self) -> usize {
        self.rows.len()
    }

    /// How many bytes of files the cache holds.
    pub(crate) const fn bytes(&self) -> usize {
        self.bytes
    }

    /// Forgets every file. What did not come is still not asked for again
    /// before its time.
    pub(crate) fn clear(&mut self) {
        self.rows.clear();
        self.bytes = 0;
    }
}

/// The cache of an engine for attachments shown in place, shared by its
/// sessions. The lock guards plain data and is never held across an
/// `await`.
pub(crate) struct InlineStore {
    cache: Mutex<InlineCache>,
}

impl InlineStore {
    pub(crate) fn new() -> Self {
        use crate::limits::{INLINE_CACHE_BYTES, MAX_CACHED_INLINE, MAX_MISSING_INLINE};
        Self {
            cache: Mutex::new(InlineCache::new(
                INLINE_CACHE_BYTES,
                MAX_CACHED_INLINE,
                MAX_MISSING_INLINE,
            )),
        }
    }

    /// Runs `work` on the cache.
    pub(crate) fn with<R>(&self, work: impl FnOnce(&mut InlineCache) -> R) -> R {
        work(&mut self.cache.lock().unwrap_or_else(PoisonError::into_inner))
    }

    /// How many files and how many bytes of them the cache holds.
    pub(crate) fn usage(&self) -> (usize, usize) {
        self.with(|cache| (cache.len(), cache.bytes()))
    }
}

#[cfg(test)]
mod tests {
    use core::time::Duration;

    use super::*;

    fn file(len: usize, mark: u8) -> (PictureHash, Bytes) {
        let bytes = vec![mark; len];
        (PictureHash::of(&bytes), Bytes::from(bytes))
    }

    #[test]
    fn the_cache_drops_what_was_asked_for_longest_ago() {
        let mut cache = InlineCache::new(10_000, 3, 4);
        let (a, bytes_a) = file(1_000, 1);
        let (b, bytes_b) = file(1_001, 2);
        let (c, bytes_c) = file(1_002, 3);
        let (d, bytes_d) = file(1_003, 4);
        cache.insert(a, bytes_a.clone());
        cache.insert(b, bytes_b);
        cache.insert(c, bytes_c);
        assert_eq!((cache.len(), cache.bytes()), (3, 3_003));
        // `a` is asked for, so `b` is the oldest when `d` comes.
        assert_eq!(cache.get(&a), Some(bytes_a));
        cache.insert(d, bytes_d);
        assert_eq!(cache.len(), 3);
        assert!(cache.contains(&a) && !cache.contains(&b) && cache.contains(&c));
        assert_eq!(cache.bytes(), 1_000 + 1_002 + 1_003);
    }

    #[test]
    fn the_byte_budget_holds_and_the_newest_file_stays() {
        let mut cache = InlineCache::new(10_000, 100, 4);
        let (a, bytes_a) = file(4_000, 1);
        let (b, bytes_b) = file(4_000, 2);
        let (c, bytes_c) = file(4_000, 3);
        cache.insert(a, bytes_a);
        cache.insert(b, bytes_b);
        assert_eq!(cache.bytes(), 8_000);
        // The third does not fit beside both: the oldest goes.
        cache.insert(c, bytes_c);
        assert_eq!((cache.len(), cache.bytes()), (2, 8_000));
        assert!(!cache.contains(&a) && cache.contains(&b) && cache.contains(&c));

        // One file over the whole budget pushes the others out and stays:
        // the caller that asked for it is answered once.
        let (large, bytes_large) = file(20_000, 9);
        cache.insert(large, bytes_large);
        assert_eq!((cache.len(), cache.bytes()), (1, 20_000));

        // The same hash again replaces, and counts once.
        let (again, bytes_again) = file(20_000, 9);
        cache.insert(again, bytes_again);
        assert_eq!((cache.len(), cache.bytes()), (1, 20_000));
    }

    #[test]
    fn a_file_that_did_not_come_is_asked_for_again_later() {
        let start = Instant::now();
        let mut cache = InlineCache::new(10_000, 3, 2);
        let (a, bytes_a) = file(100, 1);
        let later = start + Duration::from_secs(60);
        cache.set_missing(a, later);
        assert!(cache.is_missing(&a, start));
        assert!(!cache.is_missing(&a, later));
        // Forgotten once it ran out.
        assert!(!cache.is_missing(&a, start));

        // The list is bounded: the entry that runs out first makes room.
        let (b, _) = file(101, 2);
        let (c, _) = file(102, 3);
        cache.set_missing(a, start + Duration::from_secs(10));
        cache.set_missing(b, start + Duration::from_secs(20));
        cache.set_missing(c, start + Duration::from_secs(30));
        assert!(!cache.is_missing(&a, start));
        assert!(cache.is_missing(&b, start) && cache.is_missing(&c, start));

        // A file that arrives is not missing.
        cache.insert(b, bytes_a);
        assert!(!cache.is_missing(&b, start));
    }
}
