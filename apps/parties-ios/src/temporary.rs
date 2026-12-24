//! The files that are only there to be sent, in the temporary folder of the
//! application: what the pickers hand over, and the photos made of it.
//!
//! While the client runs, the engine reads an upload whenever its turn comes,
//! and nobody says when it was the last time. So what is sent stays until the
//! next start, which deletes all of it ([`Temporary::cleared`]). iOS may empty
//! the folder too, while the application does not run.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::{fs, io};

use parties_phone::file_names::file_name;

/// The folder of the photos, as they come from the library and as they are made
/// here.
const OWN: &str = "parties-chosen";

/// What stands behind the identifier of the application in the name of the
/// folder iOS puts copies from Files into.
const OF_FILES: &str = "-Inbox";

/// The temporary folder of one run of the application.
#[derive(Debug)]
pub struct Temporary {
    folder: PathBuf,
    /// The names of the folders in it that are ours.
    ours: [String; 2],
    next: AtomicU32,
}

impl Temporary {
    /// The temporary `folder` of the application `identifier`. What an earlier
    /// run left of ours is deleted, and nothing else.
    #[must_use]
    pub fn cleared(folder: PathBuf, identifier: &str) -> Self {
        let ours = [OWN.to_owned(), format!("{identifier}{OF_FILES}")];
        for entry in fs::read_dir(&folder).into_iter().flatten().flatten() {
            let name = entry.file_name();
            if ours.iter().any(|ours| name == ours.as_str()) {
                // A link among them is deleted and not followed.
                if let Err(error) = fs::remove_dir_all(entry.path()) {
                    tracing::warn!(kind = ?error.kind(), "copies of chosen files were left");
                }
            }
        }
        Self {
            folder,
            ours,
            next: AtomicU32::new(0),
        }
    }

    /// A path for a new file `name`, in a folder of its own, so that two files
    /// of one name keep it.
    ///
    /// # Errors
    ///
    /// There is no folder for it.
    pub fn place(&self, name: &str) -> io::Result<PathBuf> {
        let number = self.next.fetch_add(1, Ordering::Relaxed);
        let folder = self.folder.join(OWN).join(number.to_string());
        fs::create_dir_all(&folder)?;
        Ok(folder.join(file_name(name)))
    }

    /// Keeps `file`, which the system deletes soon, under the name `suggested`
    /// with the ending the file has, or its own where nothing is suggested. It
    /// is moved, which takes no room, and copied only where that is not possible.
    ///
    /// # Errors
    ///
    /// There is no such file, or no place for it.
    pub fn keep(&self, file: &Path, suggested: Option<&str>) -> io::Result<PathBuf> {
        let ending = file.extension().map(|it| it.to_string_lossy());
        let name = match (suggested, ending) {
            (Some(name), Some(ending)) if !name.is_empty() => format!("{name}.{ending}"),
            _ => (file.file_name().unwrap_or_default().to_string_lossy()).into_owned(),
        };
        let to = self.place(&name)?;
        if fs::rename(file, &to).is_err() {
            fs::copy(file, &to).inspect_err(|_| self.forget(&to))?;
        }
        Ok(to)
    }

    /// Deletes a file that nobody will read, if it is in one of our folders.
    pub fn forget(&self, file: &Path) {
        if let Some(file) = self.found_in_ours(file) {
            // What stays goes with the next start.
            let _ = fs::remove_file(file);
        }
    }

    /// Where `file` really is, if that is in one of our folders.
    ///
    /// One directory may have two spellings: `/var` is a link to `/private/var`
    /// on macOS, and we take it for one on iOS. Nobody says in which of them a
    /// picker gives its files, so both sides are resolved before they are
    /// compared. That also finds the file outside whose path leads out of our
    /// folders through a link, and ours are no links themselves: their names are
    /// put behind the resolved folder. The file is not resolved, so that a link
    /// in its place is what goes.
    fn found_in_ours(&self, file: &Path) -> Option<PathBuf> {
        let parent = file.parent()?.canonicalize().ok()?;
        let folder = self.folder.canonicalize().ok()?;
        let is_ours = (self.ours.iter()).any(|ours| parent.starts_with(folder.join(ours)));
        is_ours.then_some(parent.join(file.file_name()?))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const IDENTIFIER: &str = "app.parties.client";

    #[test]
    fn a_start_deletes_the_copies_of_earlier_runs_and_nothing_beside_them() {
        let place = tempfile::tempdir().expect("a directory");
        let ours = ["parties-chosen", "app.parties.client-Inbox"];
        let others = ["lurq-emoji", "another.client-Inbox", "Inbox", "parties"];
        for name in ours.iter().chain(&others) {
            let folder = place.path().join(name).join("0");
            fs::create_dir_all(&folder).expect("a directory");
            fs::write(folder.join("a.jpg"), "x").expect("a file");
        }
        let _temporary = Temporary::cleared(place.path().to_owned(), IDENTIFIER);
        let mut left: Vec<_> = fs::read_dir(place.path())
            .expect("the directory")
            .map(|entry| entry.expect("an entry").file_name())
            .collect();
        left.sort();
        let mut others = others;
        others.sort_unstable();
        assert_eq!(left, others);
    }

    #[test]
    fn a_file_stays_while_the_client_runs_unless_it_is_forgotten() {
        let place = tempfile::tempdir().expect("a directory");
        let temporary = Temporary::cleared(place.path().join("tmp"), IDENTIFIER);
        let [first, second] = [(); 2].map(|()| {
            let file = temporary.place("../IMG 1.jpg").expect("a place");
            fs::write(&file, "photo").expect("a file");
            file
        });
        assert_ne!(first, second);
        for file in [&first, &second] {
            assert_eq!(file.file_name(), Some("IMG 1.jpg".as_ref()));
            assert!(file.starts_with(place.path().join("tmp")));
        }
        temporary.forget(&first);
        assert!(!first.exists());
        assert!(second.exists());

        let file = place.path().join("tmp/6F1A.heic");
        for (suggested, name) in [
            (Some("IMG_1"), "IMG_1.heic"),
            (Some("a/../b"), "b.heic"),
            (Some(""), "6F1A.heic"),
            (None, "6F1A.heic"),
        ] {
            fs::write(&file, "photo").expect("a file");
            let kept = temporary.keep(&file, suggested).expect("a place");
            assert_eq!(kept.file_name(), Some(name.as_ref()));
            assert_eq!(fs::read(&kept).expect("it is there"), b"photo");
            assert!(!file.exists(), "it was moved");
        }
        assert!(temporary.keep(&file, None).is_err(), "it is gone");
    }

    /// A folder with a link to it, as `/var` is one to `/private/var`.
    fn link(to: &Path, at: &Path) {
        #[cfg(unix)]
        std::os::unix::fs::symlink(to, at).expect("a link");
        // A junction, which needs no right, unlike a link of Windows.
        #[cfg(windows)]
        {
            let mut makes = std::process::Command::new("cmd");
            makes.args(["/C", "mklink", "/J"]).arg(at).arg(to);
            let made = makes.output().expect("it runs");
            assert!(made.status.success(), "{made:?}");
        }
    }

    fn write(file: PathBuf) -> PathBuf {
        fs::create_dir_all(file.parent().expect("a folder")).expect("a directory");
        fs::write(&file, "photo").expect("a file");
        file
    }

    #[test]
    fn a_copy_is_forgotten_whichever_way_its_folder_is_spelled() {
        let place = tempfile::tempdir().expect("a directory");
        let (real, linked) = (place.path().join("private"), place.path().join("var"));
        fs::create_dir(&real).expect("a directory");
        link(&real, &linked);
        for (ours, theirs) in [(&real, &linked), (&linked, &real)] {
            let temporary = Temporary::cleared(ours.clone(), IDENTIFIER);
            for folder in ["parties-chosen/0", "app.parties.client-Inbox"] {
                let copy = write(theirs.join(folder).join("a.pdf"));
                temporary.forget(&copy);
                assert!(!copy.exists(), "{copy:?} for {ours:?}");
            }
        }
    }

    #[test]
    fn nothing_outside_of_our_folders_is_forgotten() {
        let place = tempfile::tempdir().expect("a directory");
        let tmp = place.path().join("tmp");
        let temporary = Temporary::cleared(tmp.clone(), IDENTIFIER);
        let theirs = write(place.path().join("theirs/a.jpg"));
        let beside = write(tmp.join("lurq-emoji/a.jpg"));
        let own = temporary.place("b.jpg").expect("a place");
        let own = own.parent().expect("a folder");
        link(theirs.parent().expect("a folder"), &own.join("link"));
        let inbox = tmp.join("app.parties.client-Inbox");
        link(theirs.parent().expect("a folder"), &inbox);
        for path in [
            theirs.clone(),
            beside.clone(),
            tmp.join("parties-chosen/../lurq-emoji/a.jpg"),
            own.join("link/a.jpg"),
            inbox.join("a.jpg"),
        ] {
            assert!(path.exists(), "{path:?} leads to a file");
            temporary.forget(&path);
            assert!(theirs.exists() && beside.exists(), "{path:?}");
        }
        // The next start deletes the links, and not what they lead to.
        let _next = Temporary::cleared(tmp, IDENTIFIER);
        assert!(!inbox.exists() && !own.exists());
        assert!(theirs.exists() && beside.exists());
    }
}
