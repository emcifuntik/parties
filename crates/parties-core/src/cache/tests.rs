//! The cache on disk: first over a folder in memory that fails where a
//! test says so, then over a real folder.

use std::collections::BTreeMap;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use super::files::{Files, Folder};
use super::index::Found;
use super::seal::tests::{secret, server};
use super::seal::{TAG_LEN, hex};
use super::*;

const DAY: u64 = 86_400;

/// A time of day long after the epoch, so that "a day earlier" exists.
const NOON: u64 = 1_800_000_000;

/// What sealing adds to a file, as a length.
const SEAL: usize = NONCE_LEN + TAG_LEN;

/// Content that differs by `mark` and takes `len` bytes of a folder once
/// it is sealed, and its hash. No two of its bytes in a row are equal, so
/// a run of it is told from anything else.
fn file(mark: u8, len: usize) -> (PictureHash, Vec<u8>) {
    let bytes: Vec<u8> = (0..len.saturating_sub(SEAL).max(1))
        .map(|at| {
            mark.wrapping_mul(31)
                .wrapping_add(u8::try_from(at % 251).unwrap_or(0))
        })
        .collect();
    (PictureHash::of(&bytes), bytes)
}

/// Whether `file` holds any `run` bytes in a row of `content`.
fn holds_a_run_of(file: &[u8], content: &[u8], run: usize) -> bool {
    content
        .windows(run)
        .any(|wanted| file.windows(run).any(|found| found == wanted))
}

/// The keys a session of the server `mark` gets from `cache`.
fn enter(cache: &DiskCache, mark: u8) -> Arc<ServerKeys> {
    cache.enter(&secret(mark), &server(mark)).expect("the keys")
}

// ---------------------------------------------------------------------
// A folder in memory
// ---------------------------------------------------------------------

#[derive(Default)]
struct Memory {
    files: Mutex<BTreeMap<Entry, (Vec<u8>, u64)>>,
    marks: Mutex<BTreeMap<ServerFolder, Vec<u8>>>,
    /// Every write fails while this is set, as on a disk that is full.
    full: AtomicBool,
    writes: AtomicU64,
    touches: AtomicU64,
}

impl Memory {
    fn files(&self) -> std::sync::MutexGuard<'_, BTreeMap<Entry, (Vec<u8>, u64)>> {
        self.files.lock().expect("the lock")
    }

    fn marks(&self) -> std::sync::MutexGuard<'_, BTreeMap<ServerFolder, Vec<u8>>> {
        self.marks.lock().expect("the lock")
    }

    fn holds(&self, entry: &Entry) -> bool {
        self.files().contains_key(entry)
    }

    fn sealed(&self, entry: &Entry) -> Vec<u8> {
        self.files().get(entry).expect("the file").0.clone()
    }

    fn recorded(&self, entry: &Entry) -> u64 {
        self.files().get(entry).expect("the file").1
    }

    /// How many files the folder of a server holds.
    fn of_server(&self, server: &ServerFolder) -> usize {
        self.files()
            .keys()
            .filter(|entry| entry.server == *server)
            .count()
    }

    /// A file of an earlier run: sealed with `keys`, in a folder that has
    /// their mark.
    fn plant(&self, keys: &ServerKeys, hash: &PictureHash, bytes: &[u8], recorded: u64) -> Entry {
        let entry = keys.entry(hash);
        let sealed = keys.seal(&entry, [0x5A; NONCE_LEN], bytes).expect("sealed");
        self.files().insert(entry, (sealed, recorded));
        self.marks().insert(keys.folder(), keys.check().to_vec());
        entry
    }
}

/// The folder a cache is given, and the same folder for the test to look
/// into and to break.
struct MemoryFolder(Arc<Memory>);

impl Files for MemoryFolder {
    fn scan(&self, _now: u64, _stale_after: u64, max: usize) -> io::Result<Vec<Found>> {
        Ok(self
            .0
            .files()
            .iter()
            .take(max)
            .map(|(entry, (bytes, recorded))| Found {
                entry: *entry,
                len: bytes.len() as u64,
                recorded: *recorded,
            })
            .collect())
    }

    fn read(&self, entry: &Entry, max_len: u64) -> io::Result<Vec<u8>> {
        match self.0.files().get(entry) {
            Some((bytes, _)) if bytes.len() as u64 > max_len => {
                Err(io::ErrorKind::InvalidData.into())
            }
            Some((bytes, _)) => Ok(bytes.clone()),
            None => Err(io::ErrorKind::NotFound.into()),
        }
    }

    fn write(&self, entry: &Entry, bytes: &[u8], now: u64) -> io::Result<()> {
        if self.0.full.load(Ordering::Relaxed) {
            return Err(io::ErrorKind::StorageFull.into());
        }
        self.0.writes.fetch_add(1, Ordering::Relaxed);
        self.0.files().insert(*entry, (bytes.to_vec(), now));
        Ok(())
    }

    fn remove(&self, entry: &Entry) -> io::Result<()> {
        self.0.files().remove(entry);
        Ok(())
    }

    fn touch(&self, entry: &Entry, now: u64) -> io::Result<()> {
        self.0.touches.fetch_add(1, Ordering::Relaxed);
        match self.0.files().get_mut(entry) {
            Some(file) => {
                file.1 = now;
                Ok(())
            }
            None => Err(io::ErrorKind::NotFound.into()),
        }
    }

    fn mark(&self, server: &ServerFolder, _max_len: u64) -> io::Result<Option<Vec<u8>>> {
        Ok(self.0.marks().get(server).cloned())
    }

    fn set_mark(&self, server: &ServerFolder, mark: &[u8], _now: u64) -> io::Result<()> {
        if self.0.full.load(Ordering::Relaxed) {
            return Err(io::ErrorKind::StorageFull.into());
        }
        self.0
            .marks()
            .entry(*server)
            .or_insert_with(|| mark.to_vec());
        Ok(())
    }

    fn remove_server(&self, server: &ServerFolder) -> io::Result<()> {
        self.0.files().retain(|entry, _| entry.server != *server);
        self.0.marks().remove(server);
        Ok(())
    }

    fn clear(&self) -> io::Result<()> {
        self.0.files().clear();
        self.0.marks().clear();
        Ok(())
    }
}

/// A cache of `limit` bytes over a folder in memory.
fn in_memory(limit: u64) -> (DiskCache, Arc<Memory>) {
    let memory = Arc::new(Memory::default());
    let cache = DiskCache::over(Box::new(MemoryFolder(Arc::clone(&memory))), limit);
    (cache, memory)
}

fn usage(files: usize, bytes: u64, limit: u64) -> CacheUsage {
    CacheUsage {
        files,
        bytes,
        limit,
    }
}

#[test]
fn what_is_kept_is_read_back_and_counted() {
    let (cache, memory) = in_memory(1_000);
    let keys = enter(&cache, 1);
    let (a, bytes_a) = file(1, 100);
    assert_eq!(cache.get(&keys, &a, NOON), None);
    cache.put(&keys, a, &bytes_a, NOON).expect("kept");
    let entry = keys.entry(&a);
    assert!(memory.holds(&entry));
    assert_eq!(cache.get(&keys, &a, NOON).as_deref(), Some(&bytes_a[..]));
    // What is counted is what the folder holds: the content and what
    // sealing adds.
    assert_eq!(bytes_a.len(), 72);
    assert_eq!(cache.usage(), usage(1, 100, 1_000));
    assert_eq!(
        cache.counters(),
        CacheCounters {
            hits: 1,
            misses: 1,
            stored: 1,
            ..CacheCounters::default()
        }
    );
    // The same bytes again are not written again.
    cache.put(&keys, a, &bytes_a, NOON).expect("kept already");
    assert_eq!(memory.writes.load(Ordering::Relaxed), 1);
    assert_eq!(cache.usage().bytes, 100);
}

#[test]
fn what_the_folder_holds_tells_nothing_of_the_picture() {
    let (cache, memory) = in_memory(10_000);
    let keys = enter(&cache, 1);
    let (a, bytes_a) = file(1, 1_000);
    cache.put(&keys, a, &bytes_a, NOON).expect("kept");
    let entry = keys.entry(&a);
    let sealed = memory.sealed(&entry);
    // Not the bytes, and no run of them.
    assert_eq!(sealed.len(), bytes_a.len() + SEAL);
    assert!(!holds_a_run_of(&sealed, &bytes_a, 8));
    // Not the hash: the name of the layout before was the hash itself.
    let old_name = hex(a.as_bytes());
    let name = entry.name.name();
    assert_ne!(name, old_name);
    assert!(!old_name.contains(&name) && !name.contains(&old_name[..16]));
    assert!(!holds_a_run_of(&entry.name.0, a.as_bytes(), 4));
    // Nor does the mark of the folder hold anything of the cache key.
    let mark = memory.marks().get(&keys.folder()).cloned().expect("a mark");
    assert_eq!(mark, keys.check());
    assert!(!holds_a_run_of(&mark, &[1; 32], 4));
}

#[test]
fn the_same_content_is_sealed_anew_each_time() {
    let (cache, memory) = in_memory(10_000);
    let keys = enter(&cache, 1);
    let (a, bytes_a) = file(1, 200);
    let entry = keys.entry(&a);
    cache.put(&keys, a, &bytes_a, NOON).expect("kept");
    let first = memory.sealed(&entry);
    cache.clear();
    cache.put(&keys, a, &bytes_a, NOON).expect("kept again");
    let second = memory.sealed(&entry);
    // Another nonce, and with it other bytes throughout.
    assert_ne!(first[..NONCE_LEN], second[..NONCE_LEN]);
    assert!(!holds_a_run_of(&second, &first[NONCE_LEN..], 8));
    assert_eq!(cache.get(&keys, &a, NOON).as_deref(), Some(&bytes_a[..]));
}

#[test]
fn without_random_numbers_nothing_is_written() {
    let (mut cache, memory) = in_memory(1_000);
    cache.nonces = Box::new(|| None);
    let keys = enter(&cache, 1);
    let (a, bytes_a) = file(1, 100);
    assert!(matches!(
        cache.put(&keys, a, &bytes_a, NOON),
        Err(CacheError::Seal)
    ));
    assert!(memory.files().is_empty());
    assert_eq!(cache.usage(), usage(0, 0, 1_000));
    assert_eq!(cache.counters().write_failures, 1);
}

#[test]
fn a_write_that_would_pass_the_bound_removes_what_was_used_longest_ago() {
    let (cache, memory) = in_memory(300);
    let keys = enter(&cache, 1);
    let (a, bytes_a) = file(1, 100);
    let (b, bytes_b) = file(2, 100);
    let (c, bytes_c) = file(3, 100);
    let (d, bytes_d) = file(4, 100);
    cache.put(&keys, a, &bytes_a, NOON).expect("kept");
    cache.put(&keys, b, &bytes_b, NOON).expect("kept");
    cache.put(&keys, c, &bytes_c, NOON).expect("kept");
    // A read is a use: `b` is the oldest now.
    assert!(cache.get(&keys, &a, NOON).is_some());
    cache.put(&keys, d, &bytes_d, NOON).expect("kept");
    let held = |hash: &PictureHash| memory.holds(&keys.entry(hash));
    assert!(held(&a) && !held(&b) && held(&c) && held(&d));
    assert_eq!(cache.usage(), usage(3, 300, 300));
    assert_eq!(cache.counters().evicted, 1);
    // What went is not there any more.
    assert_eq!(cache.get(&keys, &b, NOON), None);
}

#[test]
fn bytes_that_do_not_have_their_hash_are_not_written() {
    let (cache, memory) = in_memory(1_000);
    let keys = enter(&cache, 1);
    let (a, _) = file(1, 100);
    let (_, other) = file(2, 100);
    assert!(matches!(
        cache.put(&keys, a, &other, NOON),
        Err(CacheError::HashMismatch)
    ));
    assert!(!memory.holds(&keys.entry(&a)));
    assert_eq!(cache.usage().files, 0);
    // Nor a file longer than any the cache holds.
    let long = vec![7; usize::try_from(DISK_CACHE_MAX_FILE_LEN).expect("a length") + 1];
    assert!(matches!(
        cache.put(&keys, PictureHash::of(&long), &long, NOON),
        Err(CacheError::TooLong)
    ));
    // Nor one that is longer than the whole cache once it is sealed.
    let (b, bytes_b) = file(3, 1_001);
    assert_eq!(bytes_b.len(), 973);
    assert!(matches!(
        cache.put(&keys, b, &bytes_b, NOON),
        Err(CacheError::TooLong)
    ));
    assert_eq!(memory.writes.load(Ordering::Relaxed), 0);
}

#[test]
fn a_file_that_was_changed_on_disk_is_not_handed_out_and_is_removed() {
    let (cache, memory) = in_memory(1_000);
    let keys = enter(&cache, 1);
    let (a, bytes_a) = file(1, 100);
    let entry = keys.entry(&a);
    // A bit of the nonce, of the sealed content, of the tag.
    for (round, at) in [3, 50, 99].into_iter().enumerate() {
        cache.put(&keys, a, &bytes_a, NOON).expect("kept");
        memory.files().get_mut(&entry).expect("the file").0[at] ^= 1;
        assert_eq!(cache.get(&keys, &a, NOON), None, "byte {at}");
        assert!(!memory.holds(&entry));
        assert_eq!(cache.usage(), usage(0, 0, 1_000));
        assert_eq!(cache.counters().rejected, round as u64 + 1);
    }
    assert_eq!(cache.counters().hits, 0);
    // It can be kept anew.
    cache.put(&keys, a, &bytes_a, NOON).expect("kept again");
    assert_eq!(cache.get(&keys, &a, NOON).as_deref(), Some(&bytes_a[..]));
}

#[test]
fn a_torn_file_is_not_handed_out_and_is_removed() {
    let (cache, memory) = in_memory(1_000);
    let keys = enter(&cache, 1);
    let (a, bytes_a) = file(1, 100);
    let entry = keys.entry(&a);
    // Its end is missing, as after a write that was cut off; one byte is
    // missing; less than a nonce and a tag is left; nothing is.
    for (round, left) in [60, 99, SEAL - 1, 0].into_iter().enumerate() {
        cache.put(&keys, a, &bytes_a, NOON).expect("kept");
        memory
            .files()
            .get_mut(&entry)
            .expect("the file")
            .0
            .truncate(left);
        assert_eq!(cache.get(&keys, &a, NOON), None, "{left} bytes left");
        assert!(!memory.holds(&entry));
        assert_eq!(cache.counters().rejected, round as u64 + 1);
    }
    assert_eq!(cache.usage().bytes, 0);
}

#[test]
fn a_file_under_the_name_of_another_is_not_handed_out_and_is_removed() {
    let (cache, memory) = in_memory(10_000);
    let keys = enter(&cache, 1);
    let other = enter(&cache, 2);
    let (a, bytes_a) = file(1, 100);
    let (b, bytes_b) = file(2, 100);
    cache.put(&keys, a, &bytes_a, NOON).expect("kept");
    cache.put(&keys, b, &bytes_b, NOON).expect("kept");
    cache.put(&other, a, &bytes_a, NOON).expect("kept");
    let entry = keys.entry(&a);

    // The file of `b`, which the same keys sealed, under the name of `a`.
    let moved = memory.sealed(&keys.entry(&b));
    memory.files().insert(entry, (moved, NOON));
    assert_eq!(cache.get(&keys, &a, NOON), None);
    assert!(!memory.holds(&entry));

    // The file of the same picture from the folder of another server.
    let foreign = memory.sealed(&other.entry(&a));
    memory.files().insert(entry, (foreign, NOON));
    assert_eq!(cache.get(&keys, &a, NOON), None);
    assert!(!memory.holds(&entry));
    assert_eq!(cache.counters().rejected, 2);

    // The files that were copied are where they were, and open.
    assert_eq!(cache.get(&keys, &b, NOON).as_deref(), Some(&bytes_b[..]));
    assert_eq!(cache.get(&other, &a, NOON).as_deref(), Some(&bytes_a[..]));
}

#[test]
fn a_file_too_long_to_be_one_of_the_cache_is_removed_unread() {
    let (cache, memory) = in_memory(1_000);
    let keys = enter(&cache, 1);
    let (a, _) = file(1, 100);
    let entry = keys.entry(&a);
    let long = vec![7; usize::try_from(MAX_SEALED_LEN).expect("a length") + 1];
    memory.files().insert(entry, (long, NOON));
    memory.marks().insert(keys.folder(), keys.check().to_vec());
    assert_eq!(cache.get(&keys, &a, NOON), None);
    assert!(!memory.holds(&entry));
    assert_eq!(cache.counters().rejected, 1);
}

#[test]
fn a_file_that_vanished_is_not_there_and_no_longer_counted() {
    let (cache, memory) = in_memory(1_000);
    let keys = enter(&cache, 1);
    let (a, bytes_a) = file(1, 100);
    let (b, bytes_b) = file(2, 100);
    cache.put(&keys, a, &bytes_a, NOON).expect("kept");
    cache.put(&keys, b, &bytes_b, NOON).expect("kept");
    memory.files().remove(&keys.entry(&a));
    assert_eq!(cache.get(&keys, &a, NOON), None);
    assert_eq!(cache.usage(), usage(1, 100, 1_000));
    // The other is untouched.
    assert!(cache.get(&keys, &b, NOON).is_some());
}

#[test]
fn a_full_disk_costs_one_failed_write_and_then_none_for_a_while() {
    let (cache, memory) = in_memory(1_000);
    let keys = enter(&cache, 1);
    let (a, bytes_a) = file(1, 100);
    let (b, bytes_b) = file(2, 100);
    let (c, bytes_c) = file(3, 100);
    cache.put(&keys, a, &bytes_a, NOON).expect("kept");

    memory.full.store(true, Ordering::Relaxed);
    assert!(matches!(
        cache.put(&keys, b, &bytes_b, NOON),
        Err(CacheError::Io(_))
    ));
    assert_eq!(cache.counters().write_failures, 1);
    // Nothing of the file that was not written is counted, and what was
    // kept before is still there.
    assert_eq!(cache.usage(), usage(1, 100, 1_000));
    assert!(cache.get(&keys, &a, NOON).is_some());
    assert_eq!(cache.get(&keys, &b, NOON), None);

    // For a minute the disk is not tried again, whether or not it has
    // room meanwhile.
    memory.full.store(false, Ordering::Relaxed);
    let rest = DISK_CACHE_REST.as_secs();
    assert!(matches!(
        cache.put(&keys, c, &bytes_c, NOON + rest - 1),
        Err(CacheError::Resting)
    ));
    assert_eq!(cache.counters().write_failures, 1);
    assert_eq!(memory.writes.load(Ordering::Relaxed), 1);
    // Then it is.
    cache.put(&keys, c, &bytes_c, NOON + rest).expect("kept");
    assert_eq!(cache.usage().files, 2);
}

#[test]
fn a_lowered_limit_shrinks_the_folder_at_once() {
    let (cache, memory) = in_memory(1_000);
    let keys = enter(&cache, 1);
    let mut hashes = Vec::new();
    for mark in 1..=6 {
        let (hash, bytes) = file(mark, 100);
        cache.put(&keys, hash, &bytes, NOON).expect("kept");
        hashes.push(hash);
    }
    assert_eq!(cache.usage(), usage(6, 600, 1_000));
    cache.limit_to(250);
    assert_eq!(cache.usage(), usage(2, 200, 250));
    // The newest two stayed.
    for (at, hash) in hashes.iter().enumerate() {
        assert_eq!(memory.holds(&keys.entry(hash)), at >= 4, "file {at}");
    }
    // Raised again: nothing comes back by itself.
    cache.limit_to(1_000);
    assert_eq!(cache.usage(), usage(2, 200, 1_000));
}

#[test]
fn the_limit_of_the_setting_has_a_floor_and_a_ceiling() {
    let (cache, _) = in_memory(MIN_CACHE_BYTES);
    cache.set_limit(0);
    assert_eq!(cache.usage().limit, MIN_CACHE_BYTES);
    cache.set_limit(u64::MAX);
    assert_eq!(cache.usage().limit, MAX_CACHE_BYTES);
    cache.set_limit(mib(512));
    assert_eq!(cache.usage().limit, 512 * 1024 * 1024);
    assert_eq!((MIN_CACHE_BYTES, MAX_CACHE_BYTES), (mib(64), mib(4096)));
}

#[test]
fn emptying_removes_every_file_of_every_server() {
    let (cache, memory) = in_memory(1_000);
    let keys = enter(&cache, 1);
    let other = enter(&cache, 2);
    for mark in 1..=3 {
        let (hash, bytes) = file(mark, 100);
        cache.put(&keys, hash, &bytes, NOON).expect("kept");
        cache.put(&other, hash, &bytes, NOON).expect("kept");
    }
    // And the files of a server nobody is signed in to in this run.
    let absent = super::seal::tests::keys(9);
    let (old, old_bytes) = file(9, 100);
    memory.plant(&absent, &old, &old_bytes, NOON - DAY);
    let mut watched = cache.watch();
    watched.borrow_and_update();
    cache.clear();
    assert!(memory.files().is_empty() && memory.marks().is_empty());
    assert_eq!(cache.usage(), usage(0, 0, 1_000));
    // Whoever follows the usage is told.
    assert!(watched.has_changed().expect("the cache lives"));
    assert_eq!(*watched.borrow(), usage(0, 0, 1_000));
    // The keys are good as before: what comes from now on is kept, in a
    // folder that has its mark again.
    let (a, bytes_a) = file(1, 100);
    assert_eq!(cache.get(&keys, &a, NOON), None);
    cache
        .put(&keys, a, &bytes_a, NOON)
        .expect("kept after emptying");
    assert_eq!(cache.get(&keys, &a, NOON).as_deref(), Some(&bytes_a[..]));
    assert_eq!(
        memory.marks().get(&keys.folder()).map(Vec::as_slice),
        Some(&keys.check()[..])
    );
}

#[test]
fn a_start_reads_the_folder_and_orders_it_by_what_the_files_record() {
    let memory = Arc::new(Memory::default());
    let earlier = super::seal::tests::keys(1);
    let mut hashes = Vec::new();
    // Five files of an earlier run; the third was used last, the fifth
    // first.
    for (mark, recorded) in [(1, 300), (2, 200), (3, 900), (4, 400), (5, 100)] {
        let (hash, bytes) = file(mark, 100);
        memory.plant(&earlier, &hash, &bytes, NOON - DAY + recorded);
        hashes.push(hash);
    }
    let cache = DiskCache::over(Box::new(MemoryFolder(Arc::clone(&memory))), 350);
    // Nobody signed in: nothing can be read, and nothing is.
    assert_eq!(cache.usage(), usage(0, 0, 350));
    let keys = enter(&cache, 1);
    // Before the folder is read a file is found all the same.
    assert!(cache.get(&keys, &hashes[4], NOON).is_some());
    assert_eq!(cache.usage(), usage(1, 100, 350));

    cache.open(NOON);
    // Three fit: the one that was just read, and the two that record the
    // latest use.
    assert_eq!(cache.usage(), usage(3, 300, 350));
    let held: Vec<bool> = hashes
        .iter()
        .map(|hash| memory.holds(&keys.entry(hash)))
        .collect();
    assert_eq!(held, [false, false, true, true, true]);
    assert_eq!(cache.counters().evicted, 2);
}

#[test]
fn a_read_records_its_use_on_disk_once_a_day_and_not_more() {
    let memory = Arc::new(Memory::default());
    let (a, bytes_a) = file(1, 100);
    let entry = memory.plant(&super::seal::tests::keys(1), &a, &bytes_a, NOON - 3 * DAY);
    let cache = DiskCache::over(Box::new(MemoryFolder(Arc::clone(&memory))), 1_000);
    cache.open(NOON);
    let keys = enter(&cache, 1);

    // The first read after days records the use; a hundred more do not.
    for second in 0..100 {
        assert!(cache.get(&keys, &a, NOON + second).is_some());
    }
    assert_eq!(memory.touches.load(Ordering::Relaxed), 1);
    assert_eq!(memory.recorded(&entry), NOON);
    // A day later, once more.
    assert!(cache.get(&keys, &a, NOON + DAY).is_some());
    assert!(cache.get(&keys, &a, NOON + DAY + 1).is_some());
    assert_eq!(memory.touches.load(Ordering::Relaxed), 2);

    // A file that was written today records nothing when it is read.
    let (b, bytes_b) = file(2, 100);
    cache.put(&keys, b, &bytes_b, NOON).expect("kept");
    assert!(cache.get(&keys, &b, NOON + 60).is_some());
    assert_eq!(memory.touches.load(Ordering::Relaxed), 2);
}

#[test]
fn a_file_somebody_else_wrote_is_found_and_counts_against_the_bound() {
    let (cache, memory) = in_memory(250);
    let keys = enter(&cache, 1);
    let (a, bytes_a) = file(1, 100);
    let (b, bytes_b) = file(2, 100);
    cache.put(&keys, a, &bytes_a, NOON).expect("kept");
    cache.put(&keys, b, &bytes_b, NOON).expect("kept");
    // A second client on the same folder, signed in to the same server,
    // wrote a third.
    let (c, bytes_c) = file(3, 100);
    memory.plant(&keys, &c, &bytes_c, NOON);
    assert_eq!(cache.get(&keys, &c, NOON).as_deref(), Some(&bytes_c[..]));
    // It is counted from now on, and the oldest went for it.
    assert_eq!(cache.usage(), usage(2, 200, 250));
    let held = |hash: &PictureHash| memory.holds(&keys.entry(hash));
    assert!(!held(&a) && held(&b) && held(&c));
}

// ---------------------------------------------------------------------
// Several servers, and their keys
// ---------------------------------------------------------------------

#[test]
fn the_same_picture_of_two_servers_is_two_files_under_one_bound() {
    let (cache, memory) = in_memory(300);
    let first = enter(&cache, 1);
    let second = enter(&cache, 2);
    let (a, bytes_a) = file(1, 100);
    let (b, bytes_b) = file(2, 100);
    let (c, bytes_c) = file(3, 100);

    cache.put(&first, a, &bytes_a, NOON).expect("kept");
    cache.put(&second, a, &bytes_a, NOON + 1).expect("kept");
    // Two files: other folders, other names, other bytes.
    let (in_first, in_second) = (first.entry(&a), second.entry(&a));
    assert_ne!(in_first.server, in_second.server);
    assert_ne!(in_first.name, in_second.name);
    assert_eq!(memory.files().len(), 2);
    assert!(!holds_a_run_of(
        &memory.sealed(&in_first),
        &memory.sealed(&in_second),
        8
    ));
    assert_eq!(cache.usage(), usage(2, 200, 300));
    // Neither server's keys find the other's file.
    assert!(cache.get(&first, &a, NOON + 2).is_some());
    assert!(cache.get(&second, &a, NOON + 3).is_some());

    // One bound for both: the third file fits, the fourth makes the one
    // that was used longest ago go, which is the first server's, though
    // it is the second server that writes.
    cache.put(&second, b, &bytes_b, NOON + 4).expect("kept");
    assert_eq!(cache.usage(), usage(3, 300, 300));
    cache.put(&second, c, &bytes_c, NOON + 5).expect("kept");
    assert_eq!(cache.usage(), usage(3, 300, 300));
    assert!(!memory.holds(&in_first) && memory.holds(&in_second));
    // And then the second server's own, when the first server writes.
    cache.put(&first, c, &bytes_c, NOON + 6).expect("kept");
    assert!(!memory.holds(&in_second));
    assert!(memory.holds(&second.entry(&b)) && memory.holds(&second.entry(&c)));
    assert_eq!(cache.counters().evicted, 2);
}

#[test]
fn the_files_of_a_server_without_its_key_are_counted_and_go_by_their_age() {
    let memory = Arc::new(Memory::default());
    // An earlier run left three files: two of a server this run does not
    // sign in to, the oldest and the newest, and between them one of a
    // server it does.
    let absent = super::seal::tests::keys(9);
    let (old, old_bytes) = file(8, 100);
    let (new, new_bytes) = file(9, 100);
    let (mine, mine_bytes) = file(7, 100);
    let old_entry = memory.plant(&absent, &old, &old_bytes, NOON - 5 * DAY);
    let mine_entry = memory.plant(
        &super::seal::tests::keys(1),
        &mine,
        &mine_bytes,
        NOON - 3 * DAY,
    );
    let new_entry = memory.plant(&absent, &new, &new_bytes, NOON - DAY);
    let before = memory.sealed(&new_entry);

    let cache = DiskCache::over(Box::new(MemoryFolder(Arc::clone(&memory))), 300);
    cache.open(NOON);
    // Counted, by name and length alone.
    assert_eq!(cache.usage(), usage(3, 300, 300));

    let keys = enter(&cache, 1);
    let held = |entry: &Entry| memory.holds(entry);
    // Each write is over the bound, and the file that was used longest
    // ago goes for it: the absent server's, then the one of the server
    // that is here, then the absent server's again.
    let (a, bytes_a) = file(1, 100);
    cache.put(&keys, a, &bytes_a, NOON + 10).expect("kept");
    assert!(!held(&old_entry) && held(&mine_entry) && held(&new_entry));
    let (b, bytes_b) = file(2, 100);
    cache.put(&keys, b, &bytes_b, NOON + 20).expect("kept");
    assert!(!held(&mine_entry) && held(&new_entry));
    // The file of the absent server was never opened or changed.
    assert_eq!(memory.sealed(&new_entry), before);
    let (c, bytes_c) = file(3, 100);
    cache.put(&keys, c, &bytes_c, NOON + 30).expect("kept");
    assert!(!held(&new_entry));
    assert!(held(&keys.entry(&a)) && held(&keys.entry(&b)) && held(&keys.entry(&c)));
    assert_eq!(cache.usage(), usage(3, 300, 300));
    assert_eq!(cache.counters().hits, 0);
    assert_eq!(cache.counters().evicted, 3);

    // What is left of the absent server (its mark) goes by the name of
    // its folder, without its key; so would its files.
    let (late, late_bytes) = file(6, 100);
    let late_entry = memory.plant(&absent, &late, &late_bytes, NOON);
    cache.remove_server(&absent.folder());
    assert!(!held(&late_entry));
    assert!(!memory.marks().contains_key(&absent.folder()));
    assert_eq!(cache.usage(), usage(3, 300, 300));
}

#[test]
fn removing_a_server_removes_its_folder_and_gives_up_its_keys() {
    let (cache, memory) = in_memory(10_000);
    let gone = enter(&cache, 1);
    let twin = enter(&cache, 1);
    let stays = enter(&cache, 2);
    let (a, bytes_a) = file(1, 100);
    let (b, bytes_b) = file(2, 100);
    cache.put(&gone, a, &bytes_a, NOON).expect("kept");
    cache.put(&gone, b, &bytes_b, NOON).expect("kept");
    cache.put(&stays, a, &bytes_a, NOON).expect("kept");
    let mut watched = cache.watch();
    watched.borrow_and_update();

    cache.remove_server(&gone.folder());
    assert_eq!(memory.of_server(&gone.folder()), 0);
    assert!(!memory.marks().contains_key(&gone.folder()));
    assert_eq!(cache.usage(), usage(1, 100, 10_000));
    assert!(watched.has_changed().expect("the cache lives"));
    // The other server's folder is as it was.
    assert_eq!(memory.of_server(&stays.folder()), 1);
    assert_eq!(cache.get(&stays, &a, NOON).as_deref(), Some(&bytes_a[..]));

    // The keys of every session of that server are given up: nothing is
    // read with them, and nothing is written with them into a new folder.
    for keys in [&gone, &twin] {
        assert!(keys.revoked());
        assert_eq!(cache.get(keys, &a, NOON), None);
        assert!(matches!(
            cache.put(keys, a, &bytes_a, NOON),
            Err(CacheError::GivenUp)
        ));
    }
    assert_eq!(memory.of_server(&gone.folder()), 0);
    assert!(!stays.revoked());

    // A session that signs in again keeps again.
    let again = enter(&cache, 1);
    assert_eq!(cache.get(&again, &a, NOON), None);
    cache.put(&again, a, &bytes_a, NOON).expect("kept");
    assert_eq!(cache.get(&again, &a, NOON).as_deref(), Some(&bytes_a[..]));
    assert!(gone.revoked());
}

#[test]
fn a_session_with_another_key_opens_nothing_and_the_folder_is_emptied() {
    let (cache, memory) = in_memory(10_000);
    let keys = enter(&cache, 1);
    let neighbour = enter(&cache, 2);
    let (a, bytes_a) = file(1, 100);
    let (b, bytes_b) = file(2, 100);
    cache.put(&keys, a, &bytes_a, NOON).expect("kept");
    cache.put(&keys, b, &bytes_b, NOON).expect("kept");
    cache.put(&neighbour, a, &bytes_a, NOON).expect("kept");
    let before = memory.sealed(&keys.entry(&a));

    // The same server, another cache key: what a server that was set up
    // anew would give.
    let other = cache.enter(&secret(7), &server(1)).expect("the keys");
    assert_eq!(other.folder(), keys.folder());
    // The file of the picture is neither found under the name these keys
    // give it nor opened by them where it is.
    assert_ne!(other.entry(&a), keys.entry(&a));
    assert_eq!(other.open(&keys.entry(&a), before), None);

    assert_eq!(cache.get(&other, &a, NOON), None);
    assert_eq!(cache.get(&other, &b, NOON), None);
    // The folder is empty, and the files are counted as refused.
    assert_eq!(memory.of_server(&keys.folder()), 0);
    assert_eq!(cache.usage(), usage(1, 100, 10_000));
    assert_eq!(cache.counters().rejected, 2);
    assert_eq!(cache.counters().hits, 0);
    // The folder of another server is not touched.
    assert_eq!(
        cache.get(&neighbour, &a, NOON).as_deref(),
        Some(&bytes_a[..])
    );

    // What is fetched now is kept under the new key, and found by it.
    cache.put(&other, a, &bytes_a, NOON).expect("kept");
    assert_eq!(cache.get(&other, &a, NOON).as_deref(), Some(&bytes_a[..]));
    assert_eq!(
        memory.marks().get(&other.folder()).map(Vec::as_slice),
        Some(&other.check()[..])
    );
}

#[test]
fn a_folder_without_its_mark_is_emptied() {
    let memory = Arc::new(Memory::default());
    let earlier = super::seal::tests::keys(1);
    let (a, bytes_a) = file(1, 100);
    let entry = memory.plant(&earlier, &a, &bytes_a, NOON - DAY);
    memory.marks().clear();
    let cache = DiskCache::over(Box::new(MemoryFolder(Arc::clone(&memory))), 1_000);
    cache.open(NOON);
    assert_eq!(cache.usage(), usage(1, 100, 1_000));
    let keys = enter(&cache, 1);
    // The keys would open it; a folder that does not say whose it is is
    // not read all the same.
    assert_eq!(cache.get(&keys, &a, NOON), None);
    assert!(!memory.holds(&entry));
    assert_eq!(cache.usage(), usage(0, 0, 1_000));
}

// ---------------------------------------------------------------------
// A real folder
// ---------------------------------------------------------------------

/// A directory of its own under the build's directory for test files,
/// removed when dropped.
struct TempDir(PathBuf);

impl TempDir {
    fn new(name: &str) -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        // The tests run from `<build directory>/<profile>/deps`; Cargo's
        // own directory for test files is `<build directory>/tmp`.
        let exe = std::env::current_exe().expect("the path of the test");
        let build = exe
            .ancestors()
            .nth(3)
            .expect("the build directory")
            .join("tmp");
        let path = build.join(format!(
            "core-cache-{name}-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).expect("a temporary directory");
        Self(path)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Every file under `dir`, relative to it, with forward slashes.
fn listing(dir: &Path) -> Vec<String> {
    fn walk(dir: &Path, root: &Path, found: &mut Vec<String>) {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                walk(&path, root, found);
            } else {
                let relative = path.strip_prefix(root).expect("under the root");
                found.push(relative.to_string_lossy().replace('\\', "/"));
            }
        }
    }
    let mut found = Vec::new();
    walk(dir, dir, &mut found);
    found.sort();
    found
}

/// The pictures among [`listing`]: everything but the marks of the
/// folders.
fn pictures(dir: &Path) -> Vec<String> {
    listing(dir)
        .into_iter()
        .filter(|file| !file.ends_with("/key-check"))
        .collect()
}

/// Where a file is in the layout of today, relative to the root.
fn place(entry: &Entry) -> String {
    let name = entry.name.name();
    format!("{}/{}/{name}", entry.server.name(), &name[..2])
}

fn on_disk(dir: &Path, limit: u64) -> DiskCache {
    DiskCache::over(Box::new(Folder::new(dir.to_owned())), limit)
}

/// The time a file records, in seconds since the Unix epoch.
fn modified(path: &Path) -> u64 {
    std::fs::metadata(path)
        .expect("the file")
        .modified()
        .expect("a time")
        .duration_since(std::time::UNIX_EPOCH)
        .expect("after the epoch")
        .as_secs()
}

fn set_modified(path: &Path, at: u64) {
    std::fs::File::options()
        .write(true)
        .open(path)
        .expect("the file")
        .set_modified(std::time::UNIX_EPOCH + core::time::Duration::from_secs(at))
        .expect("a time");
}

#[test]
fn nothing_is_created_before_the_first_write_and_a_file_tells_nothing_of_its_picture() {
    let temp = TempDir::new("layout");
    let root = temp.path().join("cache").join("pictures");
    let cache = on_disk(&root, 10_000);
    cache.open(NOON);
    let keys = enter(&cache, 1);
    let (a, bytes_a) = file(1, 1_000);
    assert_eq!(cache.get(&keys, &a, NOON), None);
    assert!(!root.exists(), "reading creates nothing");

    cache.put(&keys, a, &bytes_a, NOON).expect("kept");
    let entry = keys.entry(&a);
    let server = entry.server.name();
    let name = entry.name.name();
    // One file, in the folder of its server and of its first byte, the
    // mark of the folder, and nothing left of the write under `new`.
    assert_eq!(
        listing(&root),
        [
            format!("{server}/{}/{name}", &name[..2]),
            format!("{server}/key-check")
        ]
    );
    assert_eq!((server.len(), name.len()), (32, 64));
    assert_eq!(pictures(&root), [place(&entry)]);

    // The layout before named a file by the hash of its content, and
    // held the content as it is. Neither is so now.
    let old_name = hex(a.as_bytes());
    assert_eq!(old_name.len(), 128);
    for file in listing(&root) {
        for part in file.split('/') {
            assert_ne!(part, old_name);
            assert!(!old_name.contains(part) || part.len() <= 2, "{part}");
            assert!(!part.contains(&old_name[..16]) && !part.contains(&old_name[112..]));
        }
        let held = std::fs::read(root.join(&file)).expect("the file");
        assert_ne!(held, bytes_a);
        assert!(!holds_a_run_of(&held, &bytes_a, 8), "{file}");
        // Nothing of the cache key either.
        assert!(!holds_a_run_of(&held, &[1; 32], 4), "{file}");
    }
    let path = root.join(place(&entry));
    assert_eq!(
        std::fs::metadata(&path).expect("the file").len(),
        bytes_a.len() as u64 + SEAL_OVERHEAD
    );
    // It records the time of the write, not the time of the machine.
    assert_eq!(modified(&path), NOON);
    // Nothing is outside the folder.
    assert_eq!(
        listing(temp.path())
            .iter()
            .filter(|file| !file.starts_with("cache/pictures/"))
            .count(),
        0
    );
    // With the key it is the picture again.
    assert_eq!(cache.get(&keys, &a, NOON).as_deref(), Some(&bytes_a[..]));
}

#[test]
fn a_second_start_finds_what_the_first_kept_once_a_session_has_the_key() {
    let temp = TempDir::new("restart");
    let (a, bytes_a) = file(1, 100);
    let (b, bytes_b) = file(2, 200);
    {
        let cache = on_disk(temp.path(), 1_000);
        cache.open(NOON);
        let keys = enter(&cache, 1);
        cache.put(&keys, a, &bytes_a, NOON).expect("kept");
        cache.put(&keys, b, &bytes_b, NOON + 5).expect("kept");
    }
    let cache = on_disk(temp.path(), 1_000);
    let keys = enter(&cache, 1);
    // Read before the folder is: found, file by file.
    assert_eq!(
        cache.get(&keys, &a, NOON + 10).as_deref(),
        Some(&bytes_a[..])
    );
    cache.open(NOON + 10);
    assert_eq!(cache.usage(), usage(2, 300, 1_000));
    assert_eq!(
        cache.get(&keys, &b, NOON + 10).as_deref(),
        Some(&bytes_b[..])
    );
    assert_eq!(cache.counters().hits, 2);
    assert_eq!(cache.counters().rejected, 0);
}

#[test]
fn a_start_orders_the_folder_by_the_times_the_files_record() {
    let temp = TempDir::new("order");
    let files: Vec<(PictureHash, Vec<u8>)> = (1..=4).map(|mark| file(mark, 100)).collect();
    {
        let cache = on_disk(temp.path(), 1_000);
        let keys = enter(&cache, 1);
        // Written out of order: the second is the oldest.
        for (at, recorded) in [(0, 300), (1, 100), (2, 400), (3, 200)] {
            let (hash, bytes) = &files[at];
            cache
                .put(&keys, *hash, bytes, NOON + recorded)
                .expect("kept");
        }
    }
    // The next run has room for two.
    let cache = on_disk(temp.path(), 250);
    cache.open(NOON + DAY);
    assert_eq!(cache.usage(), usage(2, 200, 250));
    let keys = enter(&cache, 1);
    let held: Vec<bool> = files
        .iter()
        .map(|(hash, _)| cache.get(&keys, hash, NOON + DAY).is_some())
        .collect();
    assert_eq!(held, [true, false, true, false]);
    assert_eq!(pictures(temp.path()).len(), 2);
}

#[test]
fn a_file_changed_cut_short_or_moved_is_removed_when_it_is_read() {
    let temp = TempDir::new("tamper");
    let cache = on_disk(temp.path(), 10_000);
    let keys = enter(&cache, 1);
    let files: Vec<(PictureHash, Vec<u8>)> = (1..=4).map(|mark| file(mark, 1_000)).collect();
    for (hash, bytes) in &files {
        cache.put(&keys, *hash, bytes, NOON).expect("kept");
    }
    let folder = Folder::new(temp.path().to_owned());
    let path = |at: usize| folder.path(&keys.entry(&files[at].0));

    // One byte of the first changes.
    let mut changed = std::fs::read(path(0)).expect("the file");
    changed[500] ^= 0x80;
    std::fs::write(path(0), &changed).expect("written over");
    // The second loses its end.
    let whole = std::fs::read(path(1)).expect("the file");
    std::fs::write(path(1), &whole[..400]).expect("cut short");
    // The fourth is put where the third was: a file the same keys
    // sealed, under a name that is not its own.
    std::fs::copy(path(3), path(2)).expect("copied over");

    for (hash, _) in &files[..3] {
        assert_eq!(cache.get(&keys, hash, NOON), None);
    }
    assert_eq!(
        cache.get(&keys, &files[3].0, NOON).as_deref(),
        Some(&files[3].1[..])
    );
    assert_eq!(
        pictures(temp.path()),
        [place(&keys.entry(&files[3].0))],
        "the three are gone"
    );
    assert_eq!(cache.usage(), usage(1, 1_000, 10_000));
    assert_eq!(cache.counters().rejected, 3);
}

#[test]
fn what_a_stopped_client_left_half_written_goes_with_the_next_start() {
    let temp = TempDir::new("crash");
    let cache = on_disk(temp.path(), 10_000);
    let keys = enter(&cache, 1);
    let (a, bytes_a) = file(1, 100);
    cache.put(&keys, a, &bytes_a, NOON).expect("kept");

    // A client that was stopped in the middle of a write left this, long
    // ago; a client that still runs is writing that.
    let new = temp.path().join(keys.folder().name()).join("new");
    let old = new.join("77-0.part");
    let fresh = new.join("78-0.part");
    for (path, written) in [(&old, NOON - DAY), (&fresh, NOON - 1)] {
        std::fs::write(path, b"half a pic").expect("a part file");
        set_modified(path, written);
    }
    // And somebody put a file of their own there, which is not ours to
    // remove.
    let foreign = temp.path().join("notes.txt");
    std::fs::write(&foreign, b"not a picture").expect("a file");

    let cache_again = on_disk(temp.path(), 10_000);
    cache_again.open(NOON);
    assert!(!old.exists(), "the old part file is removed");
    assert!(fresh.exists(), "the part file of a running client stays");
    assert!(foreign.exists());
    // The whole file is whole.
    assert_eq!(cache_again.usage(), usage(1, 100, 10_000));
    let keys_again = enter(&cache_again, 1);
    assert_eq!(
        cache_again.get(&keys_again, &a, NOON).as_deref(),
        Some(&bytes_a[..])
    );

    // Emptying takes the files of the cache and what was being written,
    // and leaves what is not the cache's.
    cache_again.clear();
    assert_eq!(listing(temp.path()), ["notes.txt"]);
}

#[test]
fn what_is_left_of_the_layout_before_the_files_were_sealed_goes_with_a_start() {
    let temp = TempDir::new("unsealed");
    let root = temp.path();
    // What a build before this one kept: the bytes of a picture as they
    // are, named by their hash, and a write that was not finished.
    let (a, bytes_a) = file(1, 1_000);
    let (b, bytes_b) = file(2, 1_000);
    let mut raw = Vec::new();
    for (hash, bytes) in [(&a, &bytes_a), (&b, &bytes_b)] {
        let name = hex(hash.as_bytes());
        let dir = root.join(&name[..2]);
        std::fs::create_dir_all(&dir).expect("a folder");
        std::fs::write(dir.join(&name), bytes).expect("a raw file");
        raw.push(dir.join(&name));
    }
    std::fs::create_dir_all(root.join("new")).expect("a folder");
    std::fs::write(root.join("new").join("9-0.part"), b"half").expect("a part file");
    // And what is not the cache's, in the same folders and next to them.
    let name_a = hex(a.as_bytes());
    let foreign = [
        root.join(&name_a[..2]).join("readme.txt"),
        root.join("notes.txt"),
    ];
    for path in &foreign {
        std::fs::write(path, b"not a picture").expect("a file");
    }

    let cache = on_disk(root, 100_000);
    let keys = enter(&cache, 1);
    // Nothing is read from such a file, before the start reads the folder
    // or after.
    assert_eq!(cache.get(&keys, &a, NOON), None);
    cache.open(NOON);
    assert_eq!(cache.get(&keys, &a, NOON), None);
    assert_eq!(cache.get(&keys, &b, NOON), None);
    assert_eq!(cache.counters().hits, 0);
    // The raw files are gone, with the folder that held nothing else;
    // they were never counted.
    for path in &raw {
        assert!(!path.exists(), "{}", path.display());
    }
    assert!(!root.join("new").exists());
    assert!(!root.join(&hex(b.as_bytes())[..2]).exists());
    assert_eq!(cache.usage(), usage(0, 0, 100_000));
    for path in &foreign {
        assert!(path.exists(), "{}", path.display());
    }

    // Emptying removes them as well, when no start did.
    std::fs::write(&raw[0], &bytes_a).expect("a raw file again");
    cache.clear();
    assert!(!raw[0].exists());
    for path in &foreign {
        assert!(path.exists(), "{}", path.display());
    }
}

#[test]
fn a_folder_that_cannot_be_written_keeps_nothing_and_says_nothing() {
    let temp = TempDir::new("blocked");
    // Where the folder of the cache is to be, there is a file.
    let root = temp.path().join("cache");
    std::fs::write(&root, b"in the way").expect("a file");
    let cache = on_disk(&root, 10_000);
    cache.open(NOON);
    let keys = enter(&cache, 1);
    let (a, bytes_a) = file(1, 100);
    assert!(matches!(
        cache.put(&keys, a, &bytes_a, NOON),
        Err(CacheError::Io(_))
    ));
    assert_eq!(cache.get(&keys, &a, NOON), None);
    assert_eq!(cache.usage(), usage(0, 0, 10_000));
    assert_eq!(cache.counters().write_failures, 1);
    cache.remove_server(&keys.folder());
    cache.clear();
    assert_eq!(std::fs::read(&root).expect("the file"), b"in the way");
}

#[test]
fn a_read_records_its_use_in_the_file_when_the_record_is_old() {
    let temp = TempDir::new("touch");
    let (a, bytes_a) = file(1, 100);
    let path = {
        let cache = on_disk(temp.path(), 1_000);
        let keys = enter(&cache, 1);
        cache.put(&keys, a, &bytes_a, NOON - 2 * DAY).expect("kept");
        Folder::new(temp.path().to_owned()).path(&keys.entry(&a))
    };
    assert_eq!(modified(&path), NOON - 2 * DAY);
    let sealed = std::fs::read(&path).expect("the file");

    let cache = on_disk(temp.path(), 1_000);
    cache.open(NOON);
    let keys = enter(&cache, 1);
    assert!(cache.get(&keys, &a, NOON).is_some());
    assert_eq!(modified(&path), NOON);
    // Read again an hour later: the file is not written to.
    assert!(cache.get(&keys, &a, NOON + 3_600).is_some());
    assert_eq!(modified(&path), NOON);
    assert_eq!(std::fs::read(&path).expect("the file"), sealed);
}

#[test]
fn two_caches_on_one_folder_do_not_break_each_other() {
    let temp = TempDir::new("two");
    let first = on_disk(temp.path(), 250);
    let second = on_disk(temp.path(), 250);
    first.open(NOON);
    second.open(NOON);
    // Both are signed in to the same server.
    let first_keys = enter(&first, 1);
    let second_keys = enter(&second, 1);
    let files: Vec<(PictureHash, Vec<u8>)> = (1..=4).map(|mark| file(mark, 100)).collect();
    // Each writes two, and both write the same one.
    first
        .put(&first_keys, files[0].0, &files[0].1, NOON)
        .expect("kept");
    second
        .put(&second_keys, files[0].0, &files[0].1, NOON)
        .expect("kept");
    first
        .put(&first_keys, files[1].0, &files[1].1, NOON)
        .expect("kept");
    second
        .put(&second_keys, files[2].0, &files[2].1, NOON)
        .expect("kept");
    // What one wrote the other reads, with its hash.
    assert_eq!(
        second.get(&second_keys, &files[1].0, NOON).as_deref(),
        Some(&files[1].1[..])
    );
    // The second is over its bound with it and with a fourth, and removes
    // files the first still counts: the first finds one gone and forgets
    // it.
    second
        .put(&second_keys, files[3].0, &files[3].1, NOON)
        .expect("kept");
    assert_eq!(first.get(&first_keys, &files[0].0, NOON), None);
    assert!(!first.index().contains(&first_keys.entry(&files[0].0)));
    // Whatever either hands out is what was kept.
    for (hash, bytes) in &files {
        for (cache, keys) in [(&first, &first_keys), (&second, &second_keys)] {
            if let Some(found) = cache.get(keys, hash, NOON) {
                assert_eq!(&found[..], &bytes[..]);
            }
        }
    }
}

#[test]
fn each_server_has_a_folder_and_one_goes_without_the_other() {
    let temp = TempDir::new("servers");
    let (a, bytes_a) = file(1, 100);
    let (b, bytes_b) = file(2, 100);
    let (left, stays) = {
        let cache = on_disk(temp.path(), 10_000);
        let left = enter(&cache, 1);
        let stays = enter(&cache, 2);
        // The same picture from both, and one more from each.
        cache.put(&left, a, &bytes_a, NOON).expect("kept");
        cache.put(&stays, a, &bytes_a, NOON).expect("kept");
        cache.put(&left, b, &bytes_b, NOON).expect("kept");
        cache.put(&stays, b, &bytes_b, NOON).expect("kept");
        assert_eq!(pictures(temp.path()).len(), 4, "two files for each picture");
        assert_ne!(left.folder(), stays.folder());
        (left.folder(), stays.folder())
    };
    let folders = |root: &Path| {
        let mut names: Vec<String> = std::fs::read_dir(root)
            .expect("the root")
            .flatten()
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    };
    let mut both = vec![left.name(), stays.name()];
    both.sort();
    assert_eq!(folders(temp.path()), both);

    // The next run signs in to neither, and the member left the first:
    // its folder goes by its name, and nothing of the other does.
    let cache = on_disk(temp.path(), 10_000);
    cache.open(NOON);
    assert_eq!(cache.usage(), usage(4, 400, 10_000));
    cache.remove_server(&left);
    assert_eq!(folders(temp.path()), [stays.name()]);
    assert_eq!(cache.usage(), usage(2, 200, 10_000));
    let keys = enter(&cache, 2);
    assert_eq!(cache.get(&keys, &a, NOON).as_deref(), Some(&bytes_a[..]));
    assert_eq!(cache.get(&keys, &b, NOON).as_deref(), Some(&bytes_b[..]));
    // Removing what is not there is nothing.
    cache.remove_server(&left);
    assert_eq!(folders(temp.path()), [stays.name()]);
}

#[test]
fn a_folder_of_another_key_is_emptied_on_disk_and_filled_anew() {
    let temp = TempDir::new("rekeyed");
    let (a, bytes_a) = file(1, 100);
    let earlier = {
        let cache = on_disk(temp.path(), 10_000);
        let keys = enter(&cache, 1);
        cache.put(&keys, a, &bytes_a, NOON).expect("kept");
        place(&keys.entry(&a))
    };
    assert_eq!(pictures(temp.path()), [earlier.as_str()]);

    let cache = on_disk(temp.path(), 10_000);
    cache.open(NOON);
    let keys = cache.enter(&secret(7), &server(1)).expect("the keys");
    assert_eq!(cache.get(&keys, &a, NOON), None);
    assert!(listing(temp.path()).is_empty(), "the folder is gone");
    assert_eq!(cache.usage(), usage(0, 0, 10_000));
    cache.put(&keys, a, &bytes_a, NOON).expect("kept");
    let now = place(&keys.entry(&a));
    assert_ne!(now, earlier);
    assert_eq!(pictures(temp.path()), [now]);
    assert_eq!(cache.get(&keys, &a, NOON).as_deref(), Some(&bytes_a[..]));
}
