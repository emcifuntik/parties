//! What the cache on disk holds, as plain data: which files of which
//! servers, how long each is, in which order they were used, and the
//! bound.
//!
//! One index, one order and one bound for the files of all servers: what
//! was used longest ago goes first, whichever server it came from, and
//! whether or not this run has the key of that server. A file is known by
//! where it is ([`Entry`]), which is all that can be known of the files
//! of a server without its key.
//!
//! Pure: nothing here touches a file or reads a clock. The time is an
//! argument, in seconds since the Unix epoch, and what is to be deleted is
//! a return value, so every rule of the cache (the order, the bound, a
//! lowered bound, a disk that is full) is tested without a disk.
//!
//! # The order
//!
//! A file is *used* when it is read or written. Within a run the order is
//! exact: every use takes the next number of a counter. Across runs it is
//! what the files record, their time of modification, which the cache
//! sets itself ([`Index::touch`] says when): a file that was used in an
//! earlier run comes before every file used in this one, and the files of
//! earlier runs are ordered by that time.

use std::collections::BTreeMap;

use super::seal::{Entry, ServerFolder};

/// When a file was last used.
///
/// The variants are in the order of time: whatever was last used before
/// this run comes before whatever was used in it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Used {
    /// Before this run, at the time its file records, in seconds since
    /// the Unix epoch.
    Earlier(u64),
    /// In this run, as the number of the use.
    Now(u64),
}

#[derive(Clone, Copy, Debug)]
struct Row {
    len: u64,
    used: Used,
    /// The time the file itself records as its last use.
    recorded: u64,
}

/// A file the folder was found to hold.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Found {
    /// Where it is: the folder of its server, and its name there.
    pub entry: Entry,
    /// Its length in bytes, as it is on disk.
    pub len: u64,
    /// The time it records as its last use, in seconds since the Unix
    /// epoch.
    pub recorded: u64,
}

/// How much the cache holds.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CacheUsage {
    /// How many files, of all servers.
    pub files: usize,
    /// How many bytes they are together, as they are on disk.
    pub bytes: u64,
    /// The most bytes the cache keeps.
    pub limit: u64,
}

/// Why a file is not stored.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Refused {
    /// It is longer than the whole cache may be.
    TooLong,
    /// A write failed lately: the disk is given a rest.
    Resting,
}

/// The files of the cache and their order. Two bounds: the bytes of all
/// files, and how many files there are.
#[derive(Debug)]
pub(crate) struct Index {
    rows: BTreeMap<Entry, Row>,
    bytes: u64,
    limit: u64,
    max_files: usize,
    /// The number of the last use.
    uses: u64,
    /// No write is tried before this time: one failed.
    resting_until: u64,
}

impl Index {
    pub(crate) fn new(limit: u64, max_files: usize) -> Self {
        Self {
            rows: BTreeMap::new(),
            bytes: 0,
            limit,
            max_files: max_files.max(1),
            uses: 0,
            resting_until: 0,
        }
    }

    pub(crate) fn usage(&self) -> CacheUsage {
        CacheUsage {
            files: self.rows.len(),
            bytes: self.bytes,
            limit: self.limit,
        }
    }

    pub(crate) fn contains(&self, entry: &Entry) -> bool {
        self.rows.contains_key(entry)
    }

    fn next_use(&mut self) -> Used {
        self.uses += 1;
        Used::Now(self.uses)
    }

    /// The file that was used longest ago, `keep` aside.
    fn oldest(&self, keep: Option<&Entry>) -> Option<Entry> {
        self.rows
            .iter()
            .filter(|(entry, _)| Some(*entry) != keep)
            .min_by_key(|(_, row)| row.used)
            .map(|(entry, _)| *entry)
    }

    /// Takes files out, the one used longest ago first, until the cache
    /// has room for `more` bytes in `more_files` further files. `keep` is
    /// never taken. Returns what went: the caller deletes those files.
    fn make_room(&mut self, more: u64, more_files: usize, keep: Option<&Entry>) -> Vec<Entry> {
        let mut gone = Vec::new();
        while self.bytes.saturating_add(more) > self.limit
            || self.rows.len().saturating_add(more_files) > self.max_files
        {
            let Some(oldest) = self.oldest(keep) else {
                break;
            };
            self.remove(&oldest);
            gone.push(oldest);
        }
        gone
    }

    /// Takes in what the folder was found to hold. A file the index knows
    /// already keeps its place in the order: it was used in this run.
    /// Returns the files that are over the bounds: the caller deletes
    /// them.
    pub(crate) fn merge(&mut self, found: impl IntoIterator<Item = Found>) -> Vec<Entry> {
        for file in found {
            if self.rows.contains_key(&file.entry) {
                continue;
            }
            self.bytes += file.len;
            self.rows.insert(
                file.entry,
                Row {
                    len: file.len,
                    used: Used::Earlier(file.recorded),
                    recorded: file.recorded,
                },
            );
        }
        self.make_room(0, 0, None)
    }

    /// A file was read: it is the one used last. A file the index did not
    /// know (the folder is not read yet, or somebody else wrote it) is
    /// taken in with its length on disk.
    ///
    /// Returns whether the file should record `now` as its last use: only
    /// when what it records is older than `record_after` seconds, so that
    /// a read is not a write. The index takes it as recorded.
    pub(crate) fn touch(&mut self, entry: Entry, len: u64, now: u64, record_after: u64) -> bool {
        let used = self.next_use();
        match self.rows.get_mut(&entry) {
            Some(row) => {
                row.used = used;
                let stale = now.saturating_sub(row.recorded) >= record_after;
                if stale {
                    row.recorded = now;
                }
                stale
            }
            None => {
                self.bytes += len;
                // What the file records is not known: a read that finds
                // it again in this run does not write, and the next run
                // reads what the file says.
                self.rows.insert(
                    entry,
                    Row {
                        len,
                        used,
                        recorded: now,
                    },
                );
                false
            }
        }
    }

    /// Brings the cache back within its bounds, never taking `keep`.
    /// Returns what went.
    pub(crate) fn trim(&mut self, keep: &Entry) -> Vec<Entry> {
        self.make_room(0, 0, Some(keep))
    }

    /// Makes room for a file of `len` bytes that is about to be written.
    /// Returns the files that went for it: the caller deletes them, and
    /// then writes.
    ///
    /// # Errors
    ///
    /// [`Refused::TooLong`] for a file the cache could not hold alone, and
    /// [`Refused::Resting`] while a write that failed is not long ago;
    /// nothing went then.
    pub(crate) fn admit(
        &mut self,
        entry: &Entry,
        len: u64,
        now: u64,
    ) -> Result<Vec<Entry>, Refused> {
        if now < self.resting_until {
            return Err(Refused::Resting);
        }
        if len > self.limit {
            return Err(Refused::TooLong);
        }
        // A file of this name that is replaced does not count twice.
        self.remove(entry);
        Ok(self.make_room(len, 1, Some(entry)))
    }

    /// A file was written: it is the one used last, and records `now`.
    pub(crate) fn insert(&mut self, entry: Entry, len: u64, now: u64) {
        self.remove(&entry);
        let used = self.next_use();
        self.bytes += len;
        self.rows.insert(
            entry,
            Row {
                len,
                used,
                recorded: now,
            },
        );
    }

    /// A write failed: none is tried again before `until`.
    pub(crate) fn rest_until(&mut self, until: u64) {
        self.resting_until = until;
    }

    /// Forgets a file: it is gone, or it was not what its name says.
    /// Returns whether the index held it.
    pub(crate) fn remove(&mut self, entry: &Entry) -> bool {
        match self.rows.remove(entry) {
            Some(row) => {
                self.bytes -= row.len;
                true
            }
            None => false,
        }
    }

    /// Forgets every file of a server: its folder is removed. Returns how
    /// many files the index held of it.
    pub(crate) fn remove_server(&mut self, server: &ServerFolder) -> usize {
        let before = self.rows.len();
        let mut bytes = 0;
        self.rows.retain(|entry, row| {
            let stays = entry.server != *server;
            if !stays {
                bytes += row.len;
            }
            stays
        });
        self.bytes -= bytes;
        before - self.rows.len()
    }

    /// Sets the bound. Returns the files that are over it now: the caller
    /// deletes them.
    pub(crate) fn set_limit(&mut self, limit: u64) -> Vec<Entry> {
        self.limit = limit;
        self.make_room(0, 0, None)
    }

    /// Forgets every file, and that a write failed.
    pub(crate) fn clear(&mut self) {
        self.rows.clear();
        self.bytes = 0;
        self.resting_until = 0;
    }

    /// The files in the order they would go, the first one first.
    #[cfg(test)]
    pub(crate) fn order(&self) -> Vec<Entry> {
        let mut rows: Vec<(&Entry, &Row)> = self.rows.iter().collect();
        rows.sort_by_key(|(_, row)| row.used);
        rows.into_iter().map(|(entry, _)| *entry).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::super::seal::{FOLDER_LEN, FileName, NAME_LEN};
    use super::*;

    /// A day, in seconds: what the tests record a use after.
    const DAY: u64 = 86_400;

    /// A file by a mark. The upper half of the mark says which server it
    /// is of, so the files of a test are of several.
    fn hash(mark: u8) -> Entry {
        Entry {
            server: ServerFolder([mark >> 4; FOLDER_LEN]),
            name: FileName([mark; NAME_LEN]),
        }
    }

    fn found(mark: u8, len: u64, recorded: u64) -> Found {
        Found {
            entry: hash(mark),
            len,
            recorded,
        }
    }

    /// Admits and inserts, as a write that succeeds does.
    fn store(index: &mut Index, mark: u8, len: u64, now: u64) -> Vec<Entry> {
        let gone = index.admit(&hash(mark), len, now).expect("admitted");
        index.insert(hash(mark), len, now);
        gone
    }

    #[test]
    fn what_was_used_longest_ago_goes_first() {
        let mut index = Index::new(300, 100);
        assert!(store(&mut index, 1, 100, 10).is_empty());
        assert!(store(&mut index, 2, 100, 11).is_empty());
        assert!(store(&mut index, 3, 100, 12).is_empty());
        assert_eq!(
            index.usage(),
            CacheUsage {
                files: 3,
                bytes: 300,
                limit: 300
            }
        );
        // A read of the first makes the second the oldest.
        assert!(!index.touch(hash(1), 100, 13, DAY));
        assert_eq!(index.order(), [hash(2), hash(3), hash(1)]);
        assert_eq!(store(&mut index, 4, 100, 14), [hash(2)]);
        // A longer file takes as many as it needs, oldest first.
        assert_eq!(store(&mut index, 5, 250, 15), [hash(3), hash(1), hash(4)]);
        assert_eq!(index.usage().bytes, 250);
        assert_eq!(index.order(), [hash(5)]);
    }

    #[test]
    fn the_count_of_files_is_a_bound_too() {
        let mut index = Index::new(1_000_000, 2);
        store(&mut index, 1, 1, 0);
        store(&mut index, 2, 1, 0);
        assert_eq!(store(&mut index, 3, 1, 0), [hash(1)]);
        assert_eq!(index.usage().files, 2);
    }

    #[test]
    fn a_file_longer_than_the_cache_is_not_stored_and_costs_nothing() {
        let mut index = Index::new(100, 10);
        store(&mut index, 1, 60, 0);
        assert_eq!(index.admit(&hash(2), 101, 0), Err(Refused::TooLong));
        assert!(index.contains(&hash(1)));
        // One that just fits pushes everything else out.
        assert_eq!(store(&mut index, 3, 100, 0), [hash(1)]);
    }

    #[test]
    fn the_same_file_again_counts_once() {
        let mut index = Index::new(100, 10);
        store(&mut index, 1, 40, 0);
        store(&mut index, 2, 40, 0);
        // Written again: nothing has to go for it, and it is the newest.
        assert!(store(&mut index, 1, 40, 1).is_empty());
        assert_eq!(index.usage().bytes, 80);
        assert_eq!(index.order(), [hash(2), hash(1)]);
    }

    #[test]
    fn a_lowered_bound_shrinks_at_once() {
        let mut index = Index::new(1_000, 10);
        for mark in 1..=5 {
            store(&mut index, mark, 100, u64::from(mark));
        }
        assert_eq!(index.set_limit(250), [hash(1), hash(2), hash(3)]);
        assert_eq!(
            index.usage(),
            CacheUsage {
                files: 2,
                bytes: 200,
                limit: 250
            }
        );
        // Raised again: nothing comes back, nothing goes.
        assert!(index.set_limit(1_000).is_empty());
        assert_eq!(index.usage().files, 2);
        // Lowered to nothing: empty.
        assert_eq!(index.set_limit(0).len(), 2);
        assert_eq!(index.usage().bytes, 0);
    }

    #[test]
    fn the_files_of_earlier_runs_come_before_those_of_this_one() {
        let mut index = Index::new(1_000, 10);
        // Used in this run before the folder was read.
        store(&mut index, 9, 100, 5_000);
        let gone = index.merge([
            found(1, 100, 3_000),
            found(2, 100, 1_000),
            found(3, 100, 2_000),
            // Known already: it keeps its place and counts once.
            found(9, 100, 1),
        ]);
        assert!(gone.is_empty());
        assert_eq!(index.usage().bytes, 400);
        assert_eq!(index.order(), [hash(2), hash(3), hash(1), hash(9)]);
        // A read moves a file of an earlier run to the end.
        index.touch(hash(2), 100, 5_001, DAY);
        assert_eq!(index.order(), [hash(3), hash(1), hash(9), hash(2)]);
    }

    #[test]
    fn a_folder_that_holds_too_much_is_cut_when_it_is_read() {
        let mut index = Index::new(250, 10);
        let gone = index.merge([
            found(1, 100, 30),
            found(2, 100, 10),
            found(3, 100, 20),
            found(4, 100, 40),
        ]);
        assert_eq!(gone, [hash(2), hash(3)]);
        assert_eq!(index.usage().bytes, 200);
    }

    #[test]
    fn a_read_is_recorded_on_disk_only_when_the_record_is_old() {
        let mut index = Index::new(1_000, 10);
        index.merge([found(1, 100, 1_000)]);
        // Read within a day of what the file records: no write.
        assert!(!index.touch(hash(1), 100, 1_000 + DAY - 1, DAY));
        // A day later: one write, and then none for another day.
        assert!(index.touch(hash(1), 100, 1_000 + DAY, DAY));
        assert!(!index.touch(hash(1), 100, 1_000 + DAY + 5, DAY));
        assert!(index.touch(hash(1), 100, 1_000 + 2 * DAY, DAY));
        // A clock that went back records nothing.
        assert!(!index.touch(hash(1), 100, 0, DAY));
    }

    #[test]
    fn a_file_the_index_did_not_know_is_taken_in_when_it_is_read() {
        let mut index = Index::new(250, 10);
        store(&mut index, 1, 100, 0);
        store(&mut index, 2, 100, 0);
        // Found on disk by a read: it counts from now on, and something
        // else goes for it.
        assert!(!index.touch(hash(3), 100, 1, DAY));
        assert_eq!(index.usage().bytes, 300);
        assert_eq!(index.trim(&hash(3)), [hash(1)]);
        assert_eq!(index.usage().bytes, 200);
        // The file that was just read is never the one that goes, even
        // when it alone is over the bound.
        index.touch(hash(4), 400, 2, DAY);
        assert_eq!(index.trim(&hash(4)), [hash(2), hash(3)]);
        assert!(index.contains(&hash(4)));
    }

    #[test]
    fn a_file_that_vanished_is_forgotten() {
        let mut index = Index::new(1_000, 10);
        store(&mut index, 1, 100, 0);
        assert!(index.remove(&hash(1)));
        assert!(!index.remove(&hash(1)));
        assert_eq!(index.usage().bytes, 0);
    }

    #[test]
    fn one_order_and_one_bound_for_the_files_of_all_servers() {
        // Marks from 0x10 are of a second server, from 0x20 of a third.
        let mut index = Index::new(300, 100);
        store(&mut index, 0x01, 100, 10);
        store(&mut index, 0x11, 100, 11);
        store(&mut index, 0x02, 100, 12);
        assert_ne!(hash(0x01).server, hash(0x11).server);
        // The bound is one bound: a file of a third server makes the
        // oldest go, which is of the first.
        assert_eq!(store(&mut index, 0x21, 100, 13), [hash(0x01)]);
        // And then the one of the second, not the other of the first.
        assert_eq!(store(&mut index, 0x22, 100, 14), [hash(0x11)]);
        assert_eq!(index.order(), [hash(0x02), hash(0x21), hash(0x22)]);
        // Files of a server this run never entered, found by the start,
        // are older than all of them and go before them.
        let mut index = Index::new(300, 100);
        store(&mut index, 0x01, 100, 5_000);
        index.merge([found(0x31, 100, 2_000), found(0x32, 100, 1_000)]);
        assert_eq!(store(&mut index, 0x02, 100, 5_001), [hash(0x32)]);
        assert_eq!(store(&mut index, 0x03, 100, 5_002), [hash(0x31)]);
        assert_eq!(store(&mut index, 0x04, 100, 5_003), [hash(0x01)]);
    }

    #[test]
    fn the_files_of_a_server_are_forgotten_together() {
        let mut index = Index::new(1_000, 100);
        store(&mut index, 0x01, 100, 10);
        store(&mut index, 0x11, 150, 11);
        store(&mut index, 0x12, 50, 12);
        store(&mut index, 0x02, 100, 13);
        assert_eq!(index.remove_server(&hash(0x11).server), 2);
        assert_eq!(
            index.usage(),
            CacheUsage {
                files: 2,
                bytes: 200,
                limit: 1_000
            }
        );
        assert_eq!(index.order(), [hash(0x01), hash(0x02)]);
        // A server the index holds nothing of.
        assert_eq!(index.remove_server(&hash(0x31).server), 0);
        assert_eq!(index.remove_server(&hash(0x11).server), 0);
        assert_eq!(index.usage().bytes, 200);
    }

    #[test]
    fn a_failed_write_gives_the_disk_a_rest() {
        let mut index = Index::new(1_000, 10);
        store(&mut index, 1, 100, 100);
        index.rest_until(160);
        assert_eq!(index.admit(&hash(2), 100, 159), Err(Refused::Resting));
        // Nothing went for the file that was not written.
        assert!(index.contains(&hash(1)));
        assert!(index.admit(&hash(2), 100, 160).is_ok());
        // Emptying the cache ends the rest: the user made room.
        index.rest_until(1_000);
        index.clear();
        assert!(index.admit(&hash(2), 100, 161).is_ok());
        assert_eq!(index.usage().files, 0);
    }

    // -----------------------------------------------------------------
    // For every sequence of uses
    // -----------------------------------------------------------------

    use proptest::collection::vec;
    use proptest::prelude::*;

    /// What a cache is asked to do.
    #[derive(Clone, Debug)]
    enum Step {
        /// A file is written.
        Store { mark: u8, len: u64 },
        /// A file is read: one the index knows, or one it finds.
        Read { mark: u8, len: u64 },
        /// A file vanished.
        Lose { mark: u8 },
        /// The limit changes.
        Limit { limit: u64 },
        /// The folder is read: files of earlier runs turn up.
        Start { found: Vec<(u8, u64)> },
        /// The folder of a server is removed.
        Purge { server: u8 },
    }

    fn step() -> impl Strategy<Value = Step> {
        let mark = 0_u8..48;
        let len = 0_u64..400;
        prop_oneof![
            6 => (mark.clone(), len.clone()).prop_map(|(mark, len)| Step::Store { mark, len }),
            4 => (mark.clone(), len.clone()).prop_map(|(mark, len)| Step::Read { mark, len }),
            1 => mark.clone().prop_map(|mark| Step::Lose { mark }),
            1 => (0_u64..1_500).prop_map(|limit| Step::Limit { limit }),
            1 => vec((mark, len), 0..8).prop_map(|found| Step::Start { found }),
            1 => (0_u8..4).prop_map(|server| Step::Purge { server }),
        ]
    }

    /// The cache as a list, the file that goes first at its front: what
    /// the index is held to.
    #[derive(Debug, Default)]
    struct Model {
        files: Vec<(Entry, u64)>,
        /// How many of them, from the front, are of earlier runs.
        earlier: usize,
    }

    impl Model {
        fn bytes(&self) -> u64 {
            self.files.iter().map(|(_, len)| len).sum()
        }

        fn take(&mut self, hash: &Entry) -> Option<u64> {
            let at = self.files.iter().position(|(held, _)| held == hash)?;
            if at < self.earlier {
                self.earlier -= 1;
            }
            Some(self.files.remove(at).1)
        }

        /// Drops from the front, `keep` aside, until `more` bytes in
        /// `more_files` files fit.
        fn make_room(
            &mut self,
            more: u64,
            more_files: usize,
            limit: u64,
            max_files: usize,
            keep: Option<&Entry>,
        ) -> Vec<Entry> {
            let mut gone = Vec::new();
            while self.bytes() + more > limit || self.files.len() + more_files > max_files {
                let Some(at) = self.files.iter().position(|(hash, _)| Some(hash) != keep) else {
                    break;
                };
                let hash = self.files[at].0;
                self.take(&hash);
                gone.push(hash);
            }
            gone
        }
    }

    proptest! {
        #![proptest_config(ProptestConfig {
            cases: 512,
            failure_persistence: None,
            ..ProptestConfig::default()
        })]

        /// Whatever is written, read, lost and found, and whatever the
        /// limit is set to:
        ///
        /// - the index counts exactly the files it holds and their bytes;
        /// - after a write, and after a new limit, the cache is within
        ///   both bounds;
        /// - what goes is what was used longest ago, in that order, and
        ///   no more of it than has to go;
        /// - the file that is written or read is never what goes for it;
        /// - the files are of three servers, and none of this asks which
        ///   server a file is of, except removing the folder of one,
        ///   which takes exactly its files.
        #[test]
        fn the_bound_holds_and_the_oldest_goes_first(
            max_files in 1_usize..12,
            first_limit in 0_u64..1_500,
            steps in vec(step(), 0..80),
        ) {
            let mut index = Index::new(first_limit, max_files);
            let mut model = Model::default();
            let mut limit = first_limit;
            // Every file of an earlier run records another time, so that
            // their order is one order.
            let mut recorded = 0;
            for (now, step) in steps.into_iter().enumerate() {
                let now = now as u64;
                match step {
                    Step::Store { mark, len } => {
                        let hash = hash(mark);
                        match index.admit(&hash, len, now) {
                            Err(refused) => {
                                prop_assert_eq!(refused, Refused::TooLong);
                                prop_assert!(len > limit);
                            }
                            Ok(gone) => {
                                model.take(&hash);
                                let expected =
                                    model.make_room(len, 1, limit, max_files, Some(&hash));
                                prop_assert_eq!(&gone, &expected);
                                prop_assert!(!gone.contains(&hash));
                                index.insert(hash, len, now);
                                model.files.push((hash, len));
                                // Within both bounds after every write.
                                prop_assert!(index.usage().bytes <= limit);
                                prop_assert!(index.usage().files <= max_files);
                            }
                        }
                    }
                    Step::Read { mark, len } => {
                        let hash = hash(mark);
                        // A file the index knows has the length it knows.
                        let len = model.take(&hash).unwrap_or(len);
                        index.touch(hash, len, now, DAY);
                        model.files.push((hash, len));
                        let gone = index.trim(&hash);
                        let expected = model.make_room(0, 0, limit, max_files, Some(&hash));
                        prop_assert_eq!(&gone, &expected);
                        prop_assert!(index.contains(&hash));
                    }
                    Step::Lose { mark } => {
                        let hash = hash(mark);
                        prop_assert_eq!(index.remove(&hash), model.take(&hash).is_some());
                    }
                    Step::Limit { limit: new } => {
                        limit = new;
                        let gone = index.set_limit(limit);
                        let expected = model.make_room(0, 0, limit, max_files, None);
                        prop_assert_eq!(&gone, &expected);
                        prop_assert!(index.usage().bytes <= limit);
                    }
                    Step::Start { found } => {
                        let mut new = Vec::new();
                        for (mark, len) in found {
                            let hash = hash(mark);
                            let known = model.files.iter().any(|(held, _)| *held == hash)
                                || new.iter().any(|file: &Found| file.entry == hash);
                            recorded += 1;
                            if !known {
                                // Found in any order; older than whatever
                                // an earlier reading of the folder found.
                                new.push(Found { entry: hash, len, recorded: 1_000_000 - recorded });
                            }
                        }
                        // In the model the oldest is at the front: these
                        // are older than every file it holds.
                        for file in &new {
                            model.files.insert(0, (file.entry, file.len));
                            model.earlier += 1;
                        }
                        new.reverse();
                        let gone = index.merge(new);
                        let expected = model.make_room(0, 0, limit, max_files, None);
                        prop_assert_eq!(&gone, &expected);
                    }
                    Step::Purge { server } => {
                        let server = hash(server << 4).server;
                        let held: Vec<Entry> = model
                            .files
                            .iter()
                            .map(|(entry, _)| *entry)
                            .filter(|entry| entry.server == server)
                            .collect();
                        for entry in &held {
                            model.take(entry);
                        }
                        prop_assert_eq!(index.remove_server(&server), held.len());
                    }
                }
                // The index counts what it holds, in the order of the
                // model.
                let order: Vec<Entry> =
                    model.files.iter().map(|(hash, _)| *hash).collect();
                prop_assert_eq!(index.order(), order);
                prop_assert_eq!(
                    index.usage(),
                    CacheUsage { files: model.files.len(), bytes: model.bytes(), limit }
                );
            }
        }
    }
}
