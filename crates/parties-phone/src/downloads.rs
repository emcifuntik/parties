//! Where a file of a message is saved on the phone: among the downloads, under
//! a name nothing else has there. There is no dialog.

use std::collections::VecDeque;
use std::fs::{self, OpenOptions};
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};

use crate::file_names::{file_name, numbered};

/// How many names are tried for a file: "report.pdf", "report (1).pdf" and so
/// on. Beyond it the folder does not take files, or somebody fills it.
pub const MAX_NAMES: u32 = 100;

/// How many paths are remembered that were given away. A download that waits
/// for its turn has no file yet, and its name must not go to a second one.
const MAX_GIVEN: usize = 64;

/// The paths that were given to downloads.
#[derive(Debug, Default)]
pub struct Downloads {
    /// Without capitals: the storage does not tell "A.pdf" from "a.pdf".
    given: Mutex<VecDeque<String>>,
}

impl Downloads {
    /// The path in `folder` for a file another member calls `name`: that of the
    /// try that failed, `earlier`, where it can be had again, and a new one
    /// otherwise. `None` when the folder takes none.
    pub fn path(&self, folder: &Path, name: &str, earlier: Option<&Path>) -> Option<PathBuf> {
        earlier
            .and_then(|earlier| self.again(folder, earlier))
            .or_else(|| self.place(folder, name))
    }

    /// A path in `folder` for a file another member calls `name`, that no file
    /// has and that was given to no other download. `None` when the folder
    /// takes none.
    fn place(&self, folder: &Path, name: &str) -> Option<PathBuf> {
        if let Err(error) = fs::create_dir_all(folder) {
            tracing::warn!(kind = ?error.kind(), "there is no folder for a download");
            return None;
        }
        let name = file_name(name);
        let mut given = self.given.lock().unwrap_or_else(PoisonError::into_inner);
        for number in 0..MAX_NAMES {
            let name = match number {
                0 => name.clone(),
                _ => numbered(&name, number),
            };
            if given.contains(&name.to_lowercase())
                || has_unfinished(folder, &name)
                || !may_have(&folder.join(&name))
            {
                continue;
            }
            let path = folder.join(&name);
            remember(&mut given, &name);
            return Some(path);
        }
        tracing::warn!("no name was free for a download");
        None
    }

    /// The path `earlier` once more, for a second try of the download it was
    /// given to: what that one got is beside it. `None` when it is not in
    /// `folder` any more, or a file has the name now.
    fn again(&self, folder: &Path, earlier: &Path) -> Option<PathBuf> {
        let name = earlier.file_name()?.to_str()?;
        if earlier.parent() != Some(folder) || !may_have(earlier) {
            return None;
        }
        let mut given = self.given.lock().unwrap_or_else(PoisonError::into_inner);
        remember(&mut given, name);
        Some(earlier.to_owned())
    }
}

/// Keeps `name` from other downloads, as the last one that was given.
fn remember(given: &mut VecDeque<String>, name: &str) {
    let key = name.to_lowercase();
    given.retain(|it| *it != key);
    if given.len() == MAX_GIVEN {
        given.pop_front();
    }
    given.push_back(key);
}

/// Whether the engine has begun a file of this name: what it writes until the
/// file is whole.
fn has_unfinished(folder: &Path, name: &str) -> bool {
    let unfinished = folder.join(format!("{name}.part"));
    !matches!(unfinished.try_exists(), Ok(false))
}

/// Whether a file can be here: it is made, and deleted again. Another
/// application's file takes a name too, and may be one we are not shown.
fn may_have(path: &Path) -> bool {
    let made = OpenOptions::new().write(true).create_new(true).open(path);
    match made.and_then(|_| fs::remove_file(path)) {
        Ok(()) => true,
        Err(error) => {
            if error.kind() != ErrorKind::AlreadyExists {
                tracing::warn!(kind = ?error.kind(), "the folder refused a download");
            }
            false
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn placed(downloads: &Downloads, folder: &Path, name: &str) -> String {
        let path = downloads.place(folder, name).expect("a place");
        assert_eq!(path.parent(), Some(folder));
        assert!(!path.exists(), "the engine makes the file");
        let name = path.file_name().expect("a name");
        name.to_str().expect("a text").to_owned()
    }

    #[test]
    fn a_name_that_is_taken_gets_a_number() {
        let folder = tempfile::tempdir().expect("a directory");
        let folder = folder.path();
        for taken in ["report.pdf", "report (1).pdf", "half.zip.part"] {
            fs::write(folder.join(taken), "mine").expect("a file");
        }
        let downloads = Downloads::default();
        assert_eq!(placed(&downloads, folder, "report.pdf"), "report (2).pdf");
        assert_eq!(placed(&downloads, folder, "half.zip"), "half (1).zip");
        assert_eq!(placed(&downloads, folder, "../../new.txt"), "new.txt");
        let kept = fs::read(folder.join("report.pdf")).expect("it is there");
        assert_eq!(kept, b"mine");
    }

    #[test]
    fn two_downloads_of_one_name_do_not_write_into_one_file() {
        let folder = tempfile::tempdir().expect("a directory");
        let downloads = Downloads::default();
        let names = ["a.txt", "A.txt", "a.txt"].map(|name| placed(&downloads, folder.path(), name));
        assert_eq!(names, ["a.txt", "A (1).txt", "a (2).txt"]);
    }

    #[test]
    fn a_second_try_gets_the_path_of_the_first_unless_a_file_is_there() {
        let folder = tempfile::tempdir().expect("a directory");
        let folder = folder.path();
        let downloads = Downloads::default();
        let first = downloads.place(folder, "a.txt").expect("a place");
        fs::write(folder.join("a.txt.part"), "half").expect("a file");
        assert_eq!(downloads.again(folder, &first), Some(first.clone()));
        let half = fs::read(folder.join("a.txt.part")).expect("it is there");
        assert_eq!(half, b"half");
        assert_eq!(placed(&downloads, folder, "a.txt"), "a (1).txt");

        assert_eq!(downloads.again(&folder.join("other"), &first), None);
        fs::write(&first, "mine").expect("a file");
        assert_eq!(downloads.again(folder, &first), None);
        assert_eq!(fs::read(&first).expect("it is there"), b"mine");
    }

    #[test]
    fn a_folder_that_is_missing_is_made_and_one_that_cannot_be_is_an_answer() {
        let folder = tempfile::tempdir().expect("a directory");
        let missing = folder.path().join("Download");
        let downloads = Downloads::default();
        assert_eq!(placed(&downloads, &missing, "a.txt"), "a.txt");
        fs::write(folder.path().join("file"), "").expect("a file");
        let none = folder.path().join("file").join("Download");
        assert_eq!(downloads.place(&none, "a.txt"), None);
    }

    #[test]
    fn the_search_for_a_name_ends() {
        let folder = tempfile::tempdir().expect("a directory");
        let downloads = Downloads::default();
        fs::write(folder.path().join("a"), "").expect("a file");
        for number in 1..MAX_NAMES {
            fs::write(folder.path().join(format!("a ({number})")), "").expect("a file");
        }
        assert_eq!(downloads.place(folder.path(), "a"), None);
    }
}
