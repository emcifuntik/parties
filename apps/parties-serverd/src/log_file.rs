//! The log of a server that has no console and no service manager that
//! keeps its output: a Windows service. A file in `logs/` of the data
//! directory, `parties-server.log`, which is set aside when it has grown to
//! [`MAX_LOG_FILE`]: `parties-server.1.log` is the one before it, up to
//! [`KEPT_LOG_FILES`] of them. The disk the log takes is bounded, whatever
//! the server has to say.
//!
//! The file gets its access from the directory: the data directory of an
//! installed service is open to the service's account and administrators
//! only ([`crate::service`]).

use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

/// The directory of the log, in the data directory.
pub const LOG_DIR: &str = "logs";

/// The largest one file of the log becomes, in bytes.
pub const MAX_LOG_FILE: u64 = 10 * 1024 * 1024;

/// How many files are kept beside the current one.
pub const KEPT_LOG_FILES: u32 = 4;

/// The log file of the data directory `data_dir`.
#[must_use]
pub fn path_in(data_dir: &Path) -> PathBuf {
    data_dir.join(LOG_DIR).join("parties-server.log")
}

/// A log file that is set aside when it is full. Each write is one line
/// (or more), and is never split over two files.
#[derive(Debug)]
pub struct LogFile {
    path: PathBuf,
    /// `None` only when it could not be opened again after it was set
    /// aside; the next write tries once more.
    file: Option<File>,
    length: u64,
    max: u64,
    kept: u32,
}

impl LogFile {
    /// Opens the log of the data directory `data_dir`, to add to it. Makes
    /// `logs/` where it is missing, and the data directory never.
    ///
    /// # Errors
    ///
    /// The file or `logs/` cannot be made or opened.
    pub fn open(data_dir: &Path) -> io::Result<Self> {
        Self::open_with(path_in(data_dir), MAX_LOG_FILE, KEPT_LOG_FILES)
    }

    fn open_with(path: PathBuf, max: u64, kept: u32) -> io::Result<Self> {
        if let Some(dir) = path.parent()
            && !dir.is_dir()
        {
            fs::create_dir(dir)?;
        }
        let file = append_to(&path)?;
        let length = file.metadata()?.len();
        Ok(Self {
            path,
            file: Some(file),
            length,
            max,
            kept,
        })
    }

    /// Where the file `number` places before the current one is.
    fn earlier(&self, number: u32) -> PathBuf {
        self.path.with_extension(format!("{number}.log"))
    }

    /// Sets the current file aside. A file that cannot be moved (somebody
    /// holds it open) goes on being written, and is tried again when it has
    /// grown by as much once more.
    fn set_aside(&mut self) {
        // Closed first: Windows moves no file that is open without leave.
        self.file = None;
        for number in (1..self.kept).rev() {
            let _ = fs::rename(self.earlier(number), self.earlier(number + 1));
        }
        let _ = fs::rename(&self.path, self.earlier(1));
        self.length = 0;
    }
}

fn append_to(path: &Path) -> io::Result<File> {
    OpenOptions::new().create(true).append(true).open(path)
}

impl Write for LogFile {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let more = u64::try_from(bytes.len()).unwrap_or(u64::MAX);
        if self.length > 0 && self.length.saturating_add(more) > self.max {
            self.set_aside();
        }
        let file = match &mut self.file {
            Some(file) => file,
            closed => closed.insert(append_to(&self.path)?),
        };
        file.write_all(bytes)?;
        self.length = self.length.saturating_add(more);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        self.file.as_mut().map_or(Ok(()), Write::flush)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(name: &str) -> PathBuf {
        let path = std::env::temp_dir().join(format!("parties-log-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).expect("a temporary directory");
        path
    }

    #[test]
    fn a_full_file_is_set_aside_and_the_oldest_goes() {
        let dir = temp_dir("rotate");
        let path = path_in(&dir);
        let mut log = LogFile::open_with(path.clone(), 10, 2).expect("opened");
        for line in ["one 111\n", "two 222\n", "three 3\n", "four 44\n"] {
            log.write_all(line.as_bytes()).expect("written");
        }
        log.flush().expect("flushed");
        let read = |path: &Path| fs::read_to_string(path).expect("there");
        assert_eq!(read(&path), "four 44\n");
        assert_eq!(
            read(&dir.join("logs").join("parties-server.1.log")),
            "three 3\n"
        );
        assert_eq!(
            read(&dir.join("logs").join("parties-server.2.log")),
            "two 222\n"
        );
        assert_eq!(fs::read_dir(dir.join("logs")).expect("there").count(), 3);
        drop(log);
        // The next run adds to the file, and knows how long it is.
        let mut log = LogFile::open_with(path.clone(), 10, 2).expect("opened");
        log.write_all(b"5\n").expect("written");
        assert_eq!(read(&path), "four 44\n5\n");
        log.write_all(b"6\n").expect("written");
        assert_eq!(read(&path), "6\n");
        // A line longer than a file is written whole, to a file of its own.
        log.write_all(b"a line of more than ten bytes\n")
            .expect("written");
        assert_eq!(read(&path), "a line of more than ten bytes\n");
        drop(log);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_data_directory_that_is_not_there_is_not_made() {
        let dir = temp_dir("nowhere").join("missing");
        assert!(LogFile::open(&dir).is_err());
        assert!(!dir.exists());
        let _ = fs::remove_dir_all(dir.parent().expect("a parent"));
    }
}
