//! The folder with what waits: the reports that are not sent yet, the counts
//! of the day, and the record of this run.
//!
//! The folder may not be what it seems. One that is a link leads to files of
//! somebody else: nothing is read, written or deleted there. And in a folder
//! that is real only what has a name of ours is ours ([`is_our_name`]).

use std::ffi::OsStr;
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use crate::{os, record};

/// Reports that wait at most: more are made in no day.
const MAX_WAITING: usize = crate::limits::MAX_PER_DAY;
/// How long a report waits for a network. After that the crash is no news.
const MAX_AGE: Duration = Duration::from_secs(7 * 24 * 60 * 60);
/// Files of the folder looked at. It holds a dozen.
const MAX_FILES: usize = 1000;
/// The longest file with the counts read.
const MAX_COUNTS_LEN: u64 = 4096;

const COUNTS: &str = "counts";
/// The ending of a report.
const REPORT: &str = "report";
/// The ending of a report that is being written.
const UNFINISHED: &str = "part";
/// The ending of the record of a run.
const RECORD: &str = "run";
/// The digits of a name: those of a random number (`reporter::name`).
const NAME_LEN: usize = 32;

/// The folder. It is made with the first file that goes into it.
#[derive(Clone, Debug)]
pub(crate) struct Folder(PathBuf);

impl Folder {
    pub(crate) fn new(path: PathBuf) -> Self {
        Self(path)
    }

    /// Whether the folder is there. The folders above it may be links: a
    /// profile may have been moved.
    ///
    /// # Errors
    ///
    /// It is a link or no folder, or nobody can say what it is. Then nothing
    /// may be done with it.
    pub(crate) fn is_there(&self) -> io::Result<bool> {
        match fs::symlink_metadata(&self.0) {
            Ok(metadata) if os::is_real_folder(&metadata) => Ok(true),
            Ok(_) => Err(io::Error::new(
                io::ErrorKind::NotADirectory,
                "a link or no folder: nothing in it is touched",
            )),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
            Err(error) => Err(error),
        }
    }

    /// Makes the folder if it is not there.
    fn make(&self) -> io::Result<()> {
        if !self.is_there()? {
            fs::create_dir_all(&self.0)?;
        }
        Ok(())
    }

    fn files(&self, ending: &str) -> Vec<PathBuf> {
        if !self.is_there().unwrap_or(false) {
            return Vec::new();
        }
        let Ok(entries) = fs::read_dir(&self.0) else {
            return Vec::new();
        };
        let mut files: Vec<PathBuf> = entries
            .take(MAX_FILES)
            .flatten()
            .filter(|entry| entry.file_type().is_ok_and(|kind| !kind.is_dir()))
            .filter(|entry| is_our_name(&entry.file_name()))
            .map(|entry| entry.path())
            .filter(|path| path.extension().is_some_and(|found| found == ending))
            .collect();
        files.sort_by_key(|path| (modified(path), path.clone()));
        files
    }

    /// Deletes everything of ours but the file `kept`, and the folder with it
    /// if nothing is left in it. Files with other names stay, and that is no
    /// error. What cannot be deleted keeps nothing else; the first error is
    /// returned at the end.
    pub(crate) fn clear(&self, kept: Option<&Path>) -> io::Result<()> {
        if !self.is_there()? {
            return Ok(());
        }
        let mut result = Ok(());
        let mut is_empty = true;
        for entry in fs::read_dir(&self.0)? {
            let removed = match entry {
                Ok(entry) if !is_our_name(&entry.file_name()) => Ok(false),
                Ok(entry) if Some(&*entry.path()) == kept => Ok(false),
                Ok(entry) => fs::remove_file(entry.path()).map(|()| true),
                Err(error) => Err(error),
            };
            is_empty &= matches!(removed, Ok(true));
            result = result.and(removed.map(drop));
        }
        if is_empty {
            result = result.and(fs::remove_dir(&self.0));
        }
        result
    }

    /// Puts a report into the folder, whole or not at all.
    pub(crate) fn put(&self, name: &str, report: &[u8]) -> io::Result<()> {
        self.write(&self.0.join(name).with_extension(REPORT), report)
    }

    /// Writes a file in the place of the one that is there. Never into that
    /// one: it may be a link to a file of somebody else.
    fn write(&self, path: &Path, bytes: &[u8]) -> io::Result<()> {
        self.make()?;
        let unfinished = path.with_extension(UNFINISHED);
        remove(&unfinished);
        File::create_new(&unfinished)?.write_all(bytes)?;
        fs::rename(&unfinished, path)
    }

    /// The reports that wait, the oldest first. Those that waited too long,
    /// those too many and halves of a report are deleted.
    pub(crate) fn waiting(&self) -> Vec<PathBuf> {
        for half in self.files(UNFINISHED) {
            remove(&half);
        }
        let mut reports = self.files(REPORT);
        let oldest = SystemTime::now().checked_sub(MAX_AGE);
        let too_many = reports.len().saturating_sub(MAX_WAITING);
        let mut index = 0;
        reports.retain(|path| {
            let is_old = oldest.is_some_and(|oldest| modified(path) < oldest);
            let goes = index < too_many || is_old;
            index += 1;
            if goes {
                remove(path);
            }
            !goes
        });
        reports
    }

    /// The bytes of a report or a record. `None` for one that is too long,
    /// and for what is no file of its own.
    pub(crate) fn read(&self, path: &Path) -> Option<Vec<u8>> {
        read_bounded(path, record::MAX_LEN)
    }

    pub(crate) fn counts(&self) -> String {
        if !self.is_there().unwrap_or(false) {
            return String::new();
        }
        read_bounded(&self.0.join(COUNTS), MAX_COUNTS_LEN)
            .and_then(|bytes| String::from_utf8(bytes).ok())
            .unwrap_or_default()
    }

    pub(crate) fn set_counts(&self, counts: &str) -> io::Result<()> {
        self.write(&self.0.join(COUNTS), counts.as_bytes())
    }

    /// The records of all runs, the oldest first.
    pub(crate) fn records(&self) -> Vec<PathBuf> {
        self.files(RECORD)
    }

    /// Where the record of a run is.
    pub(crate) fn record(&self, name: &str) -> PathBuf {
        self.0.join(name).with_extension(RECORD)
    }

    /// Makes the record of this run.
    pub(crate) fn make_record(&self, name: &str) -> io::Result<File> {
        self.make()?;
        File::create_new(self.record(name))
    }
}

/// Whether a file with this name is one of ours: the counts, or 32
/// hexadecimal digits with one of our endings.
fn is_our_name(name: &OsStr) -> bool {
    let Some((stem, ending)) = name.to_str().map(|name| match name.split_once('.') {
        Some((stem, ending)) => (stem, Some(ending)),
        None => (name, None),
    }) else {
        return false;
    };
    if stem == COUNTS {
        return matches!(ending, None | Some(UNFINISHED));
    }
    let is_digit = |byte: u8| matches!(byte, b'0'..=b'9' | b'a'..=b'f');
    stem.len() == NAME_LEN
        && stem.bytes().all(is_digit)
        && matches!(ending, Some(REPORT | UNFINISHED | RECORD))
}

/// When a file was written last; 1970 if nobody knows. Of a link its own time.
pub(crate) fn modified(path: &Path) -> SystemTime {
    let written = fs::symlink_metadata(path).and_then(|metadata| metadata.modified());
    written.unwrap_or(SystemTime::UNIX_EPOCH)
}

/// Removes a file of the folder. One that stays is found again.
pub(crate) fn remove(path: &Path) {
    let _ = fs::remove_file(path);
}

/// A whole file of at most `limit` bytes. `None` for a longer one, and for a
/// link: the folder may hold one that leads to a file of the user.
fn read_bounded(path: &Path, limit: u64) -> Option<Vec<u8>> {
    let mut bytes = Vec::new();
    let file = os::open_own(path).ok()?;
    file.take(limit + 1).read_to_end(&mut bytes).ok()?;
    (bytes.len() as u64 <= limit).then_some(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::linked::{contents, link, somebody_elses};

    /// A name as the reporter gives them.
    fn named(number: u32) -> String {
        format!("{number:032x}")
    }

    fn folder() -> (tempfile::TempDir, Folder) {
        let temp = tempfile::tempdir().expect("a directory");
        let folder = Folder::new(temp.path().join("crash-reports"));
        (temp, folder)
    }

    #[test]
    fn a_report_waits_until_it_is_deleted() {
        let (_temp, folder) = folder();
        assert!(folder.waiting().is_empty());
        folder.put(&named(1), b"one").expect("written");
        folder.put(&named(2), b"two").expect("written");
        let waiting = folder.waiting();
        assert_eq!(waiting.len(), 2);
        let mut texts: Vec<_> = waiting
            .iter()
            .filter_map(|path| folder.read(path))
            .collect();
        texts.sort();
        assert_eq!(texts, [b"one", b"two"]);
        let record = folder.make_record(&named(3)).expect("made");
        let kept = folder.record(&named(3));
        folder.clear(Some(&kept)).expect("deleted");
        assert!(folder.waiting().is_empty());
        assert_eq!(folder.records(), [kept]);
        drop(record);
        folder.clear(None).expect("deleted");
        assert!(!folder.0.exists());
        folder.clear(None).expect("nothing to delete");
    }

    #[test]
    fn what_waits_is_bounded_in_number_age_and_length() {
        let (_temp, folder) = folder();
        for index in 0..30 {
            folder.put(&named(index), b"x").expect("written");
        }
        assert_eq!(folder.waiting().len(), MAX_WAITING);
        let left = folder.waiting().pop().expect("a report");
        let week_ago = SystemTime::now() - MAX_AGE - Duration::from_secs(60);
        let file = File::options().write(true).open(&left).expect("opened");
        file.set_modified(week_ago).expect("aged");
        drop(file);
        assert_eq!(folder.waiting().len(), MAX_WAITING - 1);
        assert!(!left.exists());
        folder
            .put(&named(99), &vec![b'x'; record::MAX_LEN as usize + 1])
            .expect("written");
        let long = folder.0.join(named(99)).with_extension(REPORT);
        assert_eq!(folder.read(&long), None);
        // Half a report is none.
        let half = folder.0.join(named(98)).with_extension(UNFINISHED);
        fs::write(&half, b"x").expect("written");
        folder.waiting();
        assert!(!half.exists());
    }

    /// A folder with a name of ours, first in the order of names.
    #[test]
    fn what_cannot_be_deleted_keeps_nothing_else() {
        let (_temp, folder) = folder();
        folder.put(&named(1), b"one").expect("written");
        let stays = folder.0.join(named(0)).with_extension(REPORT);
        fs::create_dir(&stays).expect("made");
        fs::write(stays.join("x"), b"x").expect("written");
        folder.put(&named(2), b"two").expect("written");
        folder.set_counts("{}").expect("written");
        folder.clear(None).expect_err("a folder is left");
        let left: Vec<_> = fs::read_dir(&folder.0).expect("read").flatten().collect();
        assert_eq!(left.len(), 1, "{left:?}");
        // The next try is one: nobody gave up.
        fs::remove_dir_all(&stays).expect("deleted");
        folder.clear(None).expect("deleted");
        assert!(!folder.0.exists());
    }

    #[test]
    fn a_link_is_neither_read_nor_written_through() {
        let (temp, folder) = folder();
        let private = temp.path().join("private");
        fs::write(&private, b"a letter").expect("written");
        fs::create_dir(&folder.0).expect("made");
        let hard = folder.0.join(named(1)).with_extension(REPORT);
        fs::hard_link(&private, &hard).expect("linked");
        assert_eq!(folder.read(&hard), None);
        #[cfg(unix)]
        {
            let soft = folder.0.join(named(2)).with_extension(REPORT);
            std::os::unix::fs::symlink(&private, &soft).expect("linked");
            assert_eq!(folder.read(&soft), None);
        }
        fs::hard_link(&private, folder.0.join(COUNTS)).expect("linked");
        assert_eq!(folder.counts(), "");
        folder.set_counts("{}").expect("written");
        assert_eq!(folder.counts(), "{}");
        folder.clear(None).expect("deleted");
        assert_eq!(fs::read(&private).expect("still there"), b"a letter");
    }

    #[test]
    fn a_name_of_ours_is_known_by_its_form() {
        let random = named(0xfeed);
        for ours in [
            "counts".to_owned(),
            "counts.part".to_owned(),
            format!("{random}.report"),
            format!("{random}.part"),
            format!("{random}.run"),
        ] {
            assert!(is_our_name(ours.as_ref()), "{ours}");
        }
        for other in [
            String::new(),
            "letter.txt".to_owned(),
            "letter.report".to_owned(),
            "counts.report".to_owned(),
            "counts.txt".to_owned(),
            random.clone(),
            format!("{random}.txt"),
            format!("{random}.report.txt"),
            format!("{random}0.report"),
            format!("{}.report", random.to_uppercase()),
            format!("{}.report", "x".repeat(NAME_LEN)),
        ] {
            assert!(!is_our_name(other.as_ref()), "{other}");
        }
    }

    #[test]
    fn files_of_somebody_else_stay_in_the_folder() {
        let (_temp, folder) = folder();
        folder.put(&named(1), b"one").expect("written");
        folder.set_counts("{}").expect("written");
        let others = ["letter.txt", "letter.report", "letter.run", "letter.part"];
        for name in others {
            fs::write(folder.0.join(name), b"a letter").expect("written");
        }
        assert_eq!(folder.waiting().len(), 1);
        assert!(folder.records().is_empty());
        folder.clear(None).expect("this is no error");
        let left = contents(&folder.0);
        assert_eq!(left.len(), others.len(), "{left:?}");
        assert!(left.iter().all(|(name, _)| others.contains(&&**name)));
    }

    #[test]
    fn a_folder_that_is_a_link_is_left_alone() {
        let (temp, folder) = folder();
        let target = temp.path().join("letters");
        somebody_elses(&target);
        let before = contents(&target);
        link(&folder.0, &target);
        folder.is_there().expect_err("a link");
        folder.clear(None).expect_err("a link");
        folder.put(&named(9), b"x").expect_err("a link");
        folder.set_counts("[]").expect_err("a link");
        folder.make_record(&named(9)).expect_err("a link");
        assert!(folder.waiting().is_empty());
        assert!(folder.records().is_empty());
        assert_eq!(folder.counts(), "");
        assert_eq!(contents(&target), before);
        assert!(fs::symlink_metadata(&folder.0).is_ok(), "the link itself");
        // Nor is a file in the place of the folder.
        let file = Folder::new(target.join("letter.txt"));
        file.clear(None).expect_err("a file");
        assert_eq!(contents(&target), before);
    }
}
