//! The client's log: a file in the data directory that rotates by size.
//!
//! `tracing` events of every crate go to `logs/parties.log`. When the file
//! would pass [`LOG_FILE_BYTES`] it becomes `parties.1.log`, the one
//! before it `parties.2.log`, and so on up to [`LOG_FILES_KEPT`] old
//! files: the folder never holds more than about
//! `(LOG_FILES_KEPT + 1) * LOG_FILE_BYTES`.
//!
//! What is never logged, by this crate or the ones it builds on
//! (`docs/rust-rewrite/02-target-architecture.md` section 7): keys,
//! recovery phrases, join codes and links, PINs, message text. The wiring
//! test of this crate searches the log of a whole run for them.

use std::fs::{File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use tracing::{Level, Subscriber};
use tracing_subscriber::Layer as _;
use tracing_subscriber::filter::Targets;
use tracing_subscriber::layer::SubscriberExt as _;

/// The size a log file may reach before it is set aside.
pub const LOG_FILE_BYTES: u64 = 2 * 1024 * 1024;

/// How many files that were set aside are kept.
pub const LOG_FILES_KEPT: u32 = 4;

/// Crates that are logged at [`Level::INFO`] at most, whatever the level
/// of the client's own events. The window toolkit writes a line for every
/// pass of its reactivity at debug level, several a second while
/// something moves: a log asked for with `--verbose` would hold little
/// else.
pub const QUIET_TARGETS: [&str; 1] = ["lurq"];

/// The name of the current log file.
pub const LOG_FILE_NAME: &str = "parties.log";

/// A file that sets itself aside when it is full.
#[derive(Debug)]
pub struct RotatingFile {
    dir: PathBuf,
    max_bytes: u64,
    kept: u32,
    file: Option<File>,
    written: u64,
}

impl RotatingFile {
    /// Opens the log file of `dir`, continuing the one that is there.
    ///
    /// # Errors
    ///
    /// What the file system reports.
    pub fn open(dir: &Path, max_bytes: u64, kept: u32) -> io::Result<Self> {
        std::fs::create_dir_all(dir)?;
        let mut log = Self {
            dir: dir.to_owned(),
            max_bytes: max_bytes.max(1),
            kept,
            file: None,
            written: 0,
        };
        log.reopen()?;
        Ok(log)
    }

    /// The path of the current file (`None`), or of the `n`th old one.
    fn path(&self, n: Option<u32>) -> PathBuf {
        match n {
            None => self.dir.join(LOG_FILE_NAME),
            Some(n) => self.dir.join(format!("parties.{n}.log")),
        }
    }

    fn reopen(&mut self) -> io::Result<()> {
        let file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(self.path(None))?;
        self.written = file.metadata()?.len();
        self.file = Some(file);
        Ok(())
    }

    /// Sets the current file aside and starts a new one. A step that fails
    /// (a file another program holds open) is skipped: losing an old log
    /// is better than losing the new lines.
    fn rotate(&mut self) -> io::Result<()> {
        self.file = None;
        if self.kept == 0 {
            let _ = std::fs::remove_file(self.path(None));
        } else {
            let _ = std::fs::remove_file(self.path(Some(self.kept)));
            for n in (1..self.kept).rev() {
                let _ = std::fs::rename(self.path(Some(n)), self.path(Some(n + 1)));
            }
            let _ = std::fs::rename(self.path(None), self.path(Some(1)));
        }
        self.reopen()
    }
}

impl Write for RotatingFile {
    fn write(&mut self, buffer: &[u8]) -> io::Result<usize> {
        let len = buffer.len() as u64;
        if self.written > 0 && self.written.saturating_add(len) > self.max_bytes {
            self.rotate()?;
        }
        let Some(file) = &mut self.file else {
            return Err(io::Error::other("the log file is not open"));
        };
        // One event is one write: the whole line or none of it.
        file.write_all(buffer)?;
        self.written = self.written.saturating_add(len);
        Ok(buffer.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        match &mut self.file {
            Some(file) => file.flush(),
            None => Ok(()),
        }
    }
}

/// A subscriber that writes every event at `level` or above to the log
/// file of `dir`, one line each, without colour codes. The crates of
/// [`QUIET_TARGETS`] are held to [`Level::INFO`].
///
/// # Errors
///
/// What the file system reports when the file cannot be opened.
pub fn subscriber(dir: &Path, level: Level) -> io::Result<Box<dyn Subscriber + Send + Sync>> {
    let file = RotatingFile::open(dir, LOG_FILE_BYTES, LOG_FILES_KEPT)?;
    // A level is greater the more it lets through.
    let quiet = level.min(Level::INFO);
    let filter = QUIET_TARGETS
        .iter()
        .fold(Targets::new().with_default(level), |filter, target| {
            filter.with_target(*target, quiet)
        });
    let lines = tracing_subscriber::fmt::layer()
        .with_ansi(false)
        .with_writer(Mutex::new(file))
        .with_filter(filter);
    Ok(Box::new(tracing_subscriber::registry().with(lines)))
}

/// Why logging could not be set up.
#[derive(Debug, thiserror::Error)]
pub enum LogError {
    /// The log file could not be opened.
    #[error("the log file could not be opened: {0}")]
    File(#[from] io::Error),
    /// The process already has a subscriber.
    #[error("logging was already set up")]
    AlreadySet,
}

/// Makes the log file of `dir` the destination of every `tracing` event of
/// the process, and logs a panic before the process ends with it.
///
/// # Errors
///
/// A [`LogError`].
pub fn init(dir: &Path, level: Level) -> Result<(), LogError> {
    let subscriber = subscriber(dir, level)?;
    tracing::subscriber::set_global_default(subscriber).map_err(|_| LogError::AlreadySet)?;
    log_panics();
    Ok(())
}

/// Logs where a panic happened and what it said, then lets the hook that
/// was there before do its part. A panic is a bug
/// (`docs/rust-rewrite/02-target-architecture.md` section 7); the log is
/// where a report of it starts.
pub fn log_panics() {
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let location = info
            .location()
            .map(|location| format!("{}:{}", location.file(), location.line()))
            .unwrap_or_default();
        let message = info
            .payload()
            .downcast_ref::<&str>()
            .map(|text| (*text).to_owned())
            .or_else(|| info.payload().downcast_ref::<String>().cloned())
            .unwrap_or_default();
        tracing::error!(%location, %message, "the client panicked");
        previous(info);
    }));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(dir: &Path) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(dir)
            .expect("the folder")
            .map(|entry| {
                entry
                    .expect("an entry")
                    .file_name()
                    .to_string_lossy()
                    .into_owned()
            })
            .collect();
        names.sort();
        names
    }

    #[test]
    fn a_full_file_is_set_aside_and_only_so_many_are_kept() {
        let temp = tempfile::tempdir().expect("a directory");
        let mut log = RotatingFile::open(temp.path(), 10, 2).expect("opened");
        for line in ["aaaaaaaa\n", "bbbbbbbb\n", "cccccccc\n", "dddddddd\n"] {
            log.write_all(line.as_bytes()).expect("written");
        }
        log.flush().expect("flushed");
        assert_eq!(
            names(temp.path()),
            ["parties.1.log", "parties.2.log", "parties.log"]
        );
        let read = |name: &str| std::fs::read_to_string(temp.path().join(name)).expect("readable");
        assert_eq!(read("parties.log"), "dddddddd\n");
        assert_eq!(read("parties.1.log"), "cccccccc\n");
        assert_eq!(read("parties.2.log"), "bbbbbbbb\n");
    }

    #[test]
    fn a_line_longer_than_a_file_is_still_written_whole() {
        let temp = tempfile::tempdir().expect("a directory");
        let mut log = RotatingFile::open(temp.path(), 4, 1).expect("opened");
        log.write_all(b"0123456789\n").expect("written");
        log.write_all(b"x\n").expect("written");
        let read = |name: &str| std::fs::read_to_string(temp.path().join(name)).expect("readable");
        assert_eq!(read("parties.1.log"), "0123456789\n");
        assert_eq!(read("parties.log"), "x\n");
    }

    #[test]
    fn a_new_run_continues_the_file_of_the_last() {
        let temp = tempfile::tempdir().expect("a directory");
        {
            let mut log = RotatingFile::open(temp.path(), 100, 1).expect("opened");
            log.write_all(b"first\n").expect("written");
        }
        let mut log = RotatingFile::open(temp.path(), 100, 1).expect("opened");
        log.write_all(b"second\n").expect("written");
        let text = std::fs::read_to_string(temp.path().join(LOG_FILE_NAME)).expect("readable");
        assert_eq!(text, "first\nsecond\n");
    }

    #[test]
    fn keeping_no_old_file_starts_over() {
        let temp = tempfile::tempdir().expect("a directory");
        let mut log = RotatingFile::open(temp.path(), 6, 0).expect("opened");
        log.write_all(b"aaaa\n").expect("written");
        log.write_all(b"bbbb\n").expect("written");
        assert_eq!(names(temp.path()), ["parties.log"]);
        let text = std::fs::read_to_string(temp.path().join(LOG_FILE_NAME)).expect("readable");
        assert_eq!(text, "bbbb\n");
    }

    #[test]
    fn events_reach_the_file_as_lines() {
        let temp = tempfile::tempdir().expect("a directory");
        let subscriber = subscriber(temp.path(), Level::INFO).expect("a subscriber");
        tracing::subscriber::with_default(subscriber, || {
            tracing::info!(parties = 3, "started");
            tracing::debug!("not at this level");
        });
        let text = std::fs::read_to_string(temp.path().join(LOG_FILE_NAME)).expect("readable");
        assert!(text.contains("started"), "{text}");
        assert!(text.contains("parties=3"), "{text}");
        assert!(!text.contains("not at this level"), "{text}");
        assert!(!text.contains('\u{1b}'), "no colour codes: {text}");
    }

    #[test]
    fn the_toolkit_stays_quiet_in_a_verbose_log() {
        let temp = tempfile::tempdir().expect("a directory");
        let subscriber = subscriber(temp.path(), Level::DEBUG).expect("a subscriber");
        tracing::subscriber::with_default(subscriber, || {
            tracing::debug!("the client's own detail");
            tracing::debug!(target: "lurq::reactivity", "a pass settled");
            tracing::warn!(target: "lurq::app", "the toolkit's warning");
        });
        let text = std::fs::read_to_string(temp.path().join(LOG_FILE_NAME)).expect("readable");
        assert!(text.contains("the client's own detail"), "{text}");
        assert!(text.contains("the toolkit's warning"), "{text}");
        assert!(!text.contains("a pass settled"), "{text}");
    }
}
