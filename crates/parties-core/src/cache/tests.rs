//! The cache on disk: first over a folder in memory that fails where a
//! test says so, then over a real folder.

use std::collections::BTreeMap;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use super::files::{Files, Folder, file_name};
use super::index::Found;
use super::*;

const DAY: u64 = 86_400;

/// A time of day long after the epoch, so that "a day earlier" exists.
const NOON: u64 = 1_800_000_000;

/// Bytes that differ by `mark`, `len` of them, and their hash.
fn file(mark: u8, len: usize) -> (PictureHash, Vec<u8>) {
    let mut bytes = vec![mark; len.max(1)];
    bytes[0] = mark.wrapping_add(1);
    (PictureHash::of(&bytes), bytes)
}

// ---------------------------------------------------------------------
// A folder in memory
// ---------------------------------------------------------------------

#[derive(Default)]
struct Memory {
    files: Mutex<BTreeMap<PictureHash, (Vec<u8>, u64)>>,
    /// Every write fails while this is set, as on a disk that is full.
    full: AtomicBool,
    writes: AtomicU64,
    touches: AtomicU64,
}

impl Memory {
    fn files(&self) -> std::sync::MutexGuard<'_, BTreeMap<PictureHash, (Vec<u8>, u64)>> {
        self.files.lock().expect("the lock")
    }

    fn holds(&self, hash: &PictureHash) -> bool {
        self.files().contains_key(hash)
    }

    fn recorded(&self, hash: &PictureHash) -> u64 {
        self.files().get(hash).expect("the file").1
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
            .map(|(hash, (bytes, recorded))| Found {
                hash: *hash,
                len: bytes.len() as u64,
                recorded: *recorded,
            })
            .collect())
    }

    fn read(&self, hash: &PictureHash, max_len: u64) -> io::Result<Vec<u8>> {
        match self.0.files().get(hash) {
            Some((bytes, _)) if bytes.len() as u64 > max_len => {
                Err(io::ErrorKind::InvalidData.into())
            }
            Some((bytes, _)) => Ok(bytes.clone()),
            None => Err(io::ErrorKind::NotFound.into()),
        }
    }

    fn write(&self, hash: &PictureHash, bytes: &[u8], now: u64) -> io::Result<()> {
        if self.0.full.load(Ordering::Relaxed) {
            return Err(io::ErrorKind::StorageFull.into());
        }
        self.0.writes.fetch_add(1, Ordering::Relaxed);
        self.0.files().insert(*hash, (bytes.to_vec(), now));
        Ok(())
    }

    fn remove(&self, hash: &PictureHash) -> io::Result<()> {
        self.0.files().remove(hash);
        Ok(())
    }

    fn touch(&self, hash: &PictureHash, now: u64) -> io::Result<()> {
        self.0.touches.fetch_add(1, Ordering::Relaxed);
        match self.0.files().get_mut(hash) {
            Some(entry) => {
                entry.1 = now;
                Ok(())
            }
            None => Err(io::ErrorKind::NotFound.into()),
        }
    }

    fn clear(&self) -> io::Result<()> {
        self.0.files().clear();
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
    let (a, bytes_a) = file(1, 100);
    assert_eq!(cache.get(&a, NOON), None);
    cache.put(a, &bytes_a, NOON).expect("kept");
    assert!(memory.holds(&a));
    assert_eq!(cache.get(&a, NOON).as_deref(), Some(&bytes_a[..]));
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
    cache.put(a, &bytes_a, NOON).expect("kept already");
    assert_eq!(memory.writes.load(Ordering::Relaxed), 1);
    assert_eq!(cache.usage().bytes, 100);
}

#[test]
fn a_write_that_would_pass_the_bound_removes_what_was_used_longest_ago() {
    let (cache, memory) = in_memory(300);
    let (a, bytes_a) = file(1, 100);
    let (b, bytes_b) = file(2, 100);
    let (c, bytes_c) = file(3, 100);
    let (d, bytes_d) = file(4, 100);
    cache.put(a, &bytes_a, NOON).expect("kept");
    cache.put(b, &bytes_b, NOON).expect("kept");
    cache.put(c, &bytes_c, NOON).expect("kept");
    // A read is a use: `b` is the oldest now.
    assert!(cache.get(&a, NOON).is_some());
    cache.put(d, &bytes_d, NOON).expect("kept");
    assert!(memory.holds(&a) && !memory.holds(&b) && memory.holds(&c) && memory.holds(&d));
    assert_eq!(cache.usage(), usage(3, 300, 300));
    assert_eq!(cache.counters().evicted, 1);
    // What went is not there any more.
    assert_eq!(cache.get(&b, NOON), None);
}

#[test]
fn bytes_that_do_not_have_their_hash_are_not_written() {
    let (cache, memory) = in_memory(1_000);
    let (a, _) = file(1, 100);
    let (_, other) = file(2, 100);
    assert!(matches!(
        cache.put(a, &other, NOON),
        Err(CacheError::HashMismatch)
    ));
    assert!(!memory.holds(&a));
    assert_eq!(cache.usage().files, 0);
    // Nor a file longer than any the cache holds.
    let long = vec![7; usize::try_from(DISK_CACHE_MAX_FILE_LEN).expect("a length") + 1];
    assert!(matches!(
        cache.put(PictureHash::of(&long), &long, NOON),
        Err(CacheError::TooLong)
    ));
    // Nor one longer than the whole cache.
    let (b, bytes_b) = file(3, 1_001);
    assert!(matches!(
        cache.put(b, &bytes_b, NOON),
        Err(CacheError::TooLong)
    ));
    assert_eq!(memory.writes.load(Ordering::Relaxed), 0);
}

#[test]
fn a_file_that_was_changed_on_disk_is_not_handed_out_and_is_removed() {
    let (cache, memory) = in_memory(1_000);
    let (a, bytes_a) = file(1, 100);
    cache.put(a, &bytes_a, NOON).expect("kept");
    // One bit of it flips.
    memory.files().get_mut(&a).expect("the file").0[50] ^= 1;
    assert_eq!(cache.get(&a, NOON), None);
    assert!(!memory.holds(&a));
    assert_eq!(cache.usage(), usage(0, 0, 1_000));
    assert_eq!(cache.counters().rejected, 1);
    assert_eq!(cache.counters().hits, 0);
    // It can be kept anew.
    cache.put(a, &bytes_a, NOON).expect("kept again");
    assert_eq!(cache.get(&a, NOON).as_deref(), Some(&bytes_a[..]));
}

#[test]
fn a_torn_file_is_not_handed_out_and_is_removed() {
    let (cache, memory) = in_memory(1_000);
    let (a, bytes_a) = file(1, 100);
    cache.put(a, &bytes_a, NOON).expect("kept");
    // Its end is missing, as after a write that was cut off.
    memory.files().get_mut(&a).expect("the file").0.truncate(60);
    assert_eq!(cache.get(&a, NOON), None);
    assert!(!memory.holds(&a));
    // Empty is torn as well.
    cache.put(a, &bytes_a, NOON).expect("kept");
    memory.files().get_mut(&a).expect("the file").0.clear();
    assert_eq!(cache.get(&a, NOON), None);
    assert_eq!(cache.counters().rejected, 2);
    assert_eq!(cache.usage().bytes, 0);
}

#[test]
fn a_file_too_long_to_be_one_of_the_cache_is_removed_unread() {
    let (cache, memory) = in_memory(1_000);
    let (a, _) = file(1, 100);
    let long = vec![7; usize::try_from(DISK_CACHE_MAX_FILE_LEN).expect("a length") + 1];
    memory.files().insert(a, (long, NOON));
    assert_eq!(cache.get(&a, NOON), None);
    assert!(!memory.holds(&a));
    assert_eq!(cache.counters().rejected, 1);
}

#[test]
fn a_file_that_vanished_is_not_there_and_no_longer_counted() {
    let (cache, memory) = in_memory(1_000);
    let (a, bytes_a) = file(1, 100);
    let (b, bytes_b) = file(2, 100);
    cache.put(a, &bytes_a, NOON).expect("kept");
    cache.put(b, &bytes_b, NOON).expect("kept");
    memory.files().remove(&a);
    assert_eq!(cache.get(&a, NOON), None);
    assert_eq!(cache.usage(), usage(1, 100, 1_000));
    // The other is untouched.
    assert!(cache.get(&b, NOON).is_some());
}

#[test]
fn a_full_disk_costs_one_failed_write_and_then_none_for_a_while() {
    let (cache, memory) = in_memory(1_000);
    let (a, bytes_a) = file(1, 100);
    let (b, bytes_b) = file(2, 100);
    let (c, bytes_c) = file(3, 100);
    cache.put(a, &bytes_a, NOON).expect("kept");

    memory.full.store(true, Ordering::Relaxed);
    assert!(matches!(
        cache.put(b, &bytes_b, NOON),
        Err(CacheError::Io(_))
    ));
    assert_eq!(cache.counters().write_failures, 1);
    // Nothing of the file that was not written is counted, and what was
    // kept before is still there.
    assert_eq!(cache.usage(), usage(1, 100, 1_000));
    assert!(cache.get(&a, NOON).is_some());
    assert_eq!(cache.get(&b, NOON), None);

    // For a minute the disk is not tried again, whether or not it has
    // room meanwhile.
    memory.full.store(false, Ordering::Relaxed);
    let rest = DISK_CACHE_REST.as_secs();
    assert!(matches!(
        cache.put(c, &bytes_c, NOON + rest - 1),
        Err(CacheError::Resting)
    ));
    assert_eq!(cache.counters().write_failures, 1);
    assert_eq!(memory.writes.load(Ordering::Relaxed), 1);
    // Then it is.
    cache.put(c, &bytes_c, NOON + rest).expect("kept");
    assert_eq!(cache.usage().files, 2);
}

#[test]
fn a_lowered_limit_shrinks_the_folder_at_once() {
    let (cache, memory) = in_memory(1_000);
    let mut hashes = Vec::new();
    for mark in 1..=6 {
        let (hash, bytes) = file(mark, 100);
        cache.put(hash, &bytes, NOON).expect("kept");
        hashes.push(hash);
    }
    assert_eq!(cache.usage(), usage(6, 600, 1_000));
    cache.limit_to(250);
    assert_eq!(cache.usage(), usage(2, 200, 250));
    // The newest two stayed.
    for (at, hash) in hashes.iter().enumerate() {
        assert_eq!(memory.holds(hash), at >= 4, "file {at}");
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
fn emptying_removes_every_file() {
    let (cache, memory) = in_memory(1_000);
    for mark in 1..=3 {
        let (hash, bytes) = file(mark, 100);
        cache.put(hash, &bytes, NOON).expect("kept");
    }
    let mut watched = cache.watch();
    watched.borrow_and_update();
    cache.clear();
    assert!(memory.files().is_empty());
    assert_eq!(cache.usage(), usage(0, 0, 1_000));
    // Whoever follows the usage is told.
    assert!(watched.has_changed().expect("the cache lives"));
    assert_eq!(*watched.borrow(), usage(0, 0, 1_000));
    let (a, bytes_a) = file(1, 100);
    assert_eq!(cache.get(&a, NOON), None);
    cache.put(a, &bytes_a, NOON).expect("kept after emptying");
}

#[test]
fn a_start_reads_the_folder_and_orders_it_by_what_the_files_record() {
    let memory = Arc::new(Memory::default());
    let mut hashes = Vec::new();
    // Five files of an earlier run; the third was used last, the fifth
    // first.
    for (mark, recorded) in [(1, 300), (2, 200), (3, 900), (4, 400), (5, 100)] {
        let (hash, bytes) = file(mark, 100);
        memory.files().insert(hash, (bytes, NOON - DAY + recorded));
        hashes.push(hash);
    }
    let cache = DiskCache::over(Box::new(MemoryFolder(Arc::clone(&memory))), 350);
    // Before the folder is read a file is found all the same.
    assert!(cache.get(&hashes[4], NOON).is_some());
    assert_eq!(cache.usage(), usage(1, 100, 350));

    cache.open(NOON);
    // Three fit: the one that was just read, and the two that record the
    // latest use.
    assert_eq!(cache.usage(), usage(3, 300, 350));
    let held: Vec<bool> = hashes.iter().map(|hash| memory.holds(hash)).collect();
    assert_eq!(held, [false, false, true, true, true]);
    assert_eq!(cache.counters().evicted, 2);
}

#[test]
fn a_read_records_its_use_on_disk_once_a_day_and_not_more() {
    let memory = Arc::new(Memory::default());
    let (a, bytes_a) = file(1, 100);
    memory.files().insert(a, (bytes_a, NOON - 3 * DAY));
    let cache = DiskCache::over(Box::new(MemoryFolder(Arc::clone(&memory))), 1_000);
    cache.open(NOON);

    // The first read after days records the use; a hundred more do not.
    for second in 0..100 {
        assert!(cache.get(&a, NOON + second).is_some());
    }
    assert_eq!(memory.touches.load(Ordering::Relaxed), 1);
    assert_eq!(memory.recorded(&a), NOON);
    // A day later, once more.
    assert!(cache.get(&a, NOON + DAY).is_some());
    assert!(cache.get(&a, NOON + DAY + 1).is_some());
    assert_eq!(memory.touches.load(Ordering::Relaxed), 2);

    // A file that was written today records nothing when it is read.
    let (b, bytes_b) = file(2, 100);
    cache.put(b, &bytes_b, NOON).expect("kept");
    assert!(cache.get(&b, NOON + 60).is_some());
    assert_eq!(memory.touches.load(Ordering::Relaxed), 2);
}

#[test]
fn a_file_somebody_else_wrote_is_found_and_counts_against_the_bound() {
    let (cache, memory) = in_memory(250);
    let (a, bytes_a) = file(1, 100);
    let (b, bytes_b) = file(2, 100);
    cache.put(a, &bytes_a, NOON).expect("kept");
    cache.put(b, &bytes_b, NOON).expect("kept");
    // A second client on the same folder wrote a third.
    let (c, bytes_c) = file(3, 100);
    memory.files().insert(c, (bytes_c.clone(), NOON));
    assert_eq!(cache.get(&c, NOON).as_deref(), Some(&bytes_c[..]));
    // It is counted from now on, and the oldest went for it.
    assert_eq!(cache.usage(), usage(2, 200, 250));
    assert!(!memory.holds(&a) && memory.holds(&b) && memory.holds(&c));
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

#[test]
fn nothing_is_created_before_the_first_write_and_a_file_is_named_by_its_hash() {
    let temp = TempDir::new("layout");
    let root = temp.path().join("cache").join("pictures");
    let cache = on_disk(&root, 1_000);
    cache.open(NOON);
    let (a, bytes_a) = file(1, 100);
    assert_eq!(cache.get(&a, NOON), None);
    assert!(!root.exists(), "reading creates nothing");

    cache.put(a, &bytes_a, NOON).expect("kept");
    let name = file_name(&a);
    // One file, in the folder of its first byte, and nothing left of the
    // write under `new`.
    assert_eq!(listing(&root), [format!("{}/{name}", &name[..2])]);
    let path = root.join(&name[..2]).join(&name);
    assert_eq!(std::fs::read(&path).expect("the file"), bytes_a);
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
}

#[test]
fn a_second_start_finds_what_the_first_kept() {
    let temp = TempDir::new("restart");
    let (a, bytes_a) = file(1, 100);
    let (b, bytes_b) = file(2, 200);
    {
        let cache = on_disk(temp.path(), 1_000);
        cache.open(NOON);
        cache.put(a, &bytes_a, NOON).expect("kept");
        cache.put(b, &bytes_b, NOON + 5).expect("kept");
    }
    let cache = on_disk(temp.path(), 1_000);
    // Read before the folder is: found, file by file.
    assert_eq!(cache.get(&a, NOON + 10).as_deref(), Some(&bytes_a[..]));
    cache.open(NOON + 10);
    assert_eq!(cache.usage(), usage(2, 300, 1_000));
    assert_eq!(cache.get(&b, NOON + 10).as_deref(), Some(&bytes_b[..]));
    assert_eq!(cache.counters().hits, 2);
}

#[test]
fn a_start_orders_the_folder_by_the_times_the_files_record() {
    let temp = TempDir::new("order");
    let files: Vec<(PictureHash, Vec<u8>)> = (1..=4).map(|mark| file(mark, 100)).collect();
    {
        let cache = on_disk(temp.path(), 1_000);
        // Written out of order: the second is the oldest.
        for (at, recorded) in [(0, 300), (1, 100), (2, 400), (3, 200)] {
            let (hash, bytes) = &files[at];
            cache.put(*hash, bytes, NOON + recorded).expect("kept");
        }
    }
    // The next run has room for two.
    let cache = on_disk(temp.path(), 250);
    cache.open(NOON + DAY);
    assert_eq!(cache.usage(), usage(2, 200, 250));
    let held: Vec<bool> = files
        .iter()
        .map(|(hash, _)| cache.get(hash, NOON + DAY).is_some())
        .collect();
    assert_eq!(held, [true, false, true, false]);
    assert_eq!(listing(temp.path()).len(), 2);
}

#[test]
fn a_file_changed_on_disk_or_cut_short_is_removed_when_it_is_read() {
    let temp = TempDir::new("tamper");
    let cache = on_disk(temp.path(), 10_000);
    let (a, bytes_a) = file(1, 1_000);
    let (b, bytes_b) = file(2, 1_000);
    cache.put(a, &bytes_a, NOON).expect("kept");
    cache.put(b, &bytes_b, NOON).expect("kept");
    let folder = Folder::new(temp.path().to_owned());

    // Somebody writes other bytes under the name of the first.
    let mut changed = bytes_a.clone();
    changed[500] ^= 0x80;
    std::fs::write(folder.path(&a), &changed).expect("written over");
    // The second loses its end.
    std::fs::write(folder.path(&b), &bytes_b[..400]).expect("cut short");

    assert_eq!(cache.get(&a, NOON), None);
    assert_eq!(cache.get(&b, NOON), None);
    assert!(listing(temp.path()).is_empty(), "both files are gone");
    assert_eq!(cache.usage(), usage(0, 0, 10_000));
    assert_eq!(cache.counters().rejected, 2);
}

#[test]
fn what_a_stopped_client_left_half_written_goes_with_the_next_start() {
    let temp = TempDir::new("crash");
    let cache = on_disk(temp.path(), 10_000);
    let (a, bytes_a) = file(1, 100);
    cache.put(a, &bytes_a, NOON).expect("kept");

    // A client that was stopped in the middle of a write left this, long
    // ago; a client that still runs is writing that.
    let new = temp.path().join("new");
    let old = new.join("77-0.part");
    let fresh = new.join("78-0.part");
    for (path, written) in [(&old, NOON - DAY), (&fresh, NOON - 1)] {
        std::fs::write(path, b"half a pic").expect("a part file");
        std::fs::File::options()
            .write(true)
            .open(path)
            .expect("the part file")
            .set_modified(std::time::UNIX_EPOCH + core::time::Duration::from_secs(written))
            .expect("a time");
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
    assert_eq!(cache_again.get(&a, NOON).as_deref(), Some(&bytes_a[..]));

    // Emptying takes the files of the cache and what was being written,
    // and leaves what is not the cache's.
    cache_again.clear();
    assert_eq!(listing(temp.path()), ["notes.txt"]);
}

#[test]
fn a_folder_that_cannot_be_written_keeps_nothing_and_says_nothing() {
    let temp = TempDir::new("blocked");
    // Where the folder of the cache is to be, there is a file.
    let root = temp.path().join("cache");
    std::fs::write(&root, b"in the way").expect("a file");
    let cache = on_disk(&root, 10_000);
    cache.open(NOON);
    let (a, bytes_a) = file(1, 100);
    assert!(matches!(
        cache.put(a, &bytes_a, NOON),
        Err(CacheError::Io(_))
    ));
    assert_eq!(cache.get(&a, NOON), None);
    assert_eq!(cache.usage(), usage(0, 0, 10_000));
    assert_eq!(cache.counters().write_failures, 1);
    cache.clear();
    assert_eq!(std::fs::read(&root).expect("the file"), b"in the way");
}

#[test]
fn a_read_records_its_use_in_the_file_when_the_record_is_old() {
    let temp = TempDir::new("touch");
    let (a, bytes_a) = file(1, 100);
    on_disk(temp.path(), 1_000)
        .put(a, &bytes_a, NOON - 2 * DAY)
        .expect("kept");
    let path = Folder::new(temp.path().to_owned()).path(&a);
    assert_eq!(modified(&path), NOON - 2 * DAY);

    let cache = on_disk(temp.path(), 1_000);
    cache.open(NOON);
    assert!(cache.get(&a, NOON).is_some());
    assert_eq!(modified(&path), NOON);
    // Read again an hour later: the file is not written to.
    assert!(cache.get(&a, NOON + 3_600).is_some());
    assert_eq!(modified(&path), NOON);
    assert_eq!(std::fs::read(&path).expect("the file"), bytes_a);
}

#[test]
fn two_caches_on_one_folder_do_not_break_each_other() {
    let temp = TempDir::new("two");
    let first = on_disk(temp.path(), 250);
    let second = on_disk(temp.path(), 250);
    first.open(NOON);
    second.open(NOON);
    let files: Vec<(PictureHash, Vec<u8>)> = (1..=4).map(|mark| file(mark, 100)).collect();
    // Each writes two, and both write the same one.
    first.put(files[0].0, &files[0].1, NOON).expect("kept");
    second.put(files[0].0, &files[0].1, NOON).expect("kept");
    first.put(files[1].0, &files[1].1, NOON).expect("kept");
    second.put(files[2].0, &files[2].1, NOON).expect("kept");
    // What one wrote the other reads, with its hash.
    assert_eq!(
        second.get(&files[1].0, NOON).as_deref(),
        Some(&files[1].1[..])
    );
    // The second is over its bound with it and with a fourth, and removes
    // files the first still counts: the first finds one gone and forgets
    // it.
    second.put(files[3].0, &files[3].1, NOON).expect("kept");
    assert_eq!(first.get(&files[0].0, NOON), None);
    assert!(!first.index().contains(&files[0].0));
    // Whatever either hands out is what was kept.
    for (hash, bytes) in &files {
        for cache in [&first, &second] {
            if let Some(found) = cache.get(hash, NOON) {
                assert_eq!(&found[..], &bytes[..]);
            }
        }
    }
}
