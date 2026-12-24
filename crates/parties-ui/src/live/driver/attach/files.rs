//! Which of the paths the user chose or pasted are attached.

use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use super::device_path::names_a_device;
use crate::live::effect::NotAttached;
use crate::live::limits::MAX_ATTACHED_PATHS;

/// Adds `reason` to what is said, once however many files it is about.
pub(super) fn refuse(refused: &mut Vec<NotAttached>, reason: NotAttached) {
    if !refused.contains(&reason) {
        refused.push(reason);
    }
}

/// Which of `paths` are attached, at most `room`, and why the others are
/// not ([`why_not`]). A path that leads nowhere, or where the user has no
/// access, is left to the upload, which says so. It asks the disk about each
/// path, up to [`MAX_ATTACHED_PATHS`].
pub(super) fn files_for(paths: Vec<PathBuf>, room: usize) -> (Vec<PathBuf>, Vec<NotAttached>) {
    let mut files = Vec::new();
    let mut refused = Vec::new();
    for (place, path) in paths.into_iter().enumerate() {
        if place == MAX_ATTACHED_PATHS {
            refuse(&mut refused, NotAttached::NoRoom);
            break;
        }
        if let Some(why) = why_not(&path) {
            refuse(&mut refused, why);
        } else if files.len() == room {
            refuse(&mut refused, NotAttached::NoRoom);
            break;
        } else {
            files.push(path);
        }
    }
    (files, refused)
}

/// Why nothing is read of `path`, if so. What is no file, a folder, a device
/// or a pipe, may never end when it is read, and which paths a clipboard
/// holds is the choice of another program.
fn why_not(path: &Path) -> Option<NotAttached> {
    if names_a_device(path) {
        return Some(NotAttached::NoFile);
    }
    why_not_what_was_found(std::fs::metadata(path).map(|found| found.is_file()))
}

/// The same, by what the system says is there: whether it is a file, or why
/// it cannot say. A path it cannot say anything about is not read either,
/// but it may well be a file, on a share that dropped out for one: nobody is
/// told that it is a folder.
fn why_not_what_was_found(is_file: std::io::Result<bool>) -> Option<NotAttached> {
    match is_file.map_err(|error| error.kind()) {
        Ok(true) | Err(ErrorKind::NotFound | ErrorKind::PermissionDenied) => None,
        Ok(false) => Some(NotAttached::NoFile),
        Err(_) => Some(NotAttached::Unreadable),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A folder of the test's own, gone when the test ends.
    struct Folder(PathBuf);

    impl Folder {
        fn new(name: &str) -> Self {
            let path = std::env::temp_dir().join(format!("{name}-{}", std::process::id()));
            std::fs::create_dir_all(&path).expect("a folder");
            Self(path)
        }

        fn file(&self, name: &str) -> PathBuf {
            let path = self.0.join(name);
            std::fs::write(&path, b"content").expect("a file");
            path
        }

        fn folder(&self, name: &str) -> PathBuf {
            let path = self.0.join(name);
            std::fs::create_dir_all(&path).expect("a folder");
            path
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn what_fits_is_attached_and_the_rest_is_said_once() {
        let dir = Folder::new("parties-attach");
        let files: Vec<PathBuf> = (0..4).map(|n| dir.file(&format!("{n}.txt"))).collect();
        let folders = [dir.folder("one"), dir.folder("two")];
        // All of it fits.
        assert_eq!(files_for(files.clone(), 4), (files.clone(), Vec::new()));
        // Folders are left out, wherever they stand, and take no place.
        let mixed = vec![
            folders[0].clone(),
            files[0].clone(),
            folders[1].clone(),
            files[1].clone(),
        ];
        assert_eq!(
            files_for(mixed, 2),
            (files[..2].to_vec(), vec![NotAttached::NoFile])
        );
        // One file more than there is room for, and a folder.
        let more = vec![
            files[0].clone(),
            folders[0].clone(),
            files[1].clone(),
            files[2].clone(),
        ];
        assert_eq!(
            files_for(more, 2),
            (
                files[..2].to_vec(),
                vec![NotAttached::NoFile, NotAttached::NoRoom]
            )
        );
        // A path that leads nowhere is the upload's to refuse.
        let gone = vec![dir.0.join("gone.txt")];
        assert_eq!(files_for(gone.clone(), 2), (gone, Vec::new()));
    }

    /// What another program names as a file may be nothing that can be read
    /// to its end.
    #[cfg(windows)]
    #[test]
    fn a_device_and_a_pipe_are_no_files() {
        let devices = [
            "NUL",
            "COM1",
            r"\\.\COM1",
            r"\\.\pipe\parties-attach",
            r"\\?\pipe\parties-attach",
            r"\\?\GLOBALROOT\Device\Null",
        ]
        .map(PathBuf::from);
        for device in devices {
            assert_eq!(
                files_for(vec![device.clone()], 1),
                (Vec::new(), vec![NotAttached::NoFile]),
                "{device:?}"
            );
        }
    }

    /// The errors of a drive that is not ready and of a share that dropped
    /// out: what is there may be a file, and is not called a folder.
    #[cfg(windows)]
    #[test]
    fn a_file_the_system_cannot_look_at_is_unreadable_and_no_folder() {
        for code in [21, 64, 121, 1231, 1232, 1326] {
            let error = std::io::Error::from_raw_os_error(code);
            assert_eq!(
                why_not_what_was_found(Err(error)),
                Some(NotAttached::Unreadable),
                "{code}"
            );
        }
        // Not there, and no access: the upload says so.
        for code in [2, 3, 5] {
            let error = std::io::Error::from_raw_os_error(code);
            assert_eq!(why_not_what_was_found(Err(error)), None, "{code}");
        }
        // Said once, however many there are. No file has such a name.
        let paths = vec!["a|b.txt".into(), "c|d.txt".into()];
        assert_eq!(
            files_for(paths, 2),
            (Vec::new(), vec![NotAttached::Unreadable])
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_device_and_a_socket_are_no_files() {
        let dir = Folder::new("parties-attach-devices");
        let socket = dir.0.join("socket");
        let _listener = std::os::unix::net::UnixListener::bind(&socket).expect("a socket");
        let fifo = dir.0.join("fifo");
        let made = std::process::Command::new("mkfifo").arg(&fifo).status();
        assert!(made.is_ok_and(|made| made.success()), "a FIFO");
        for path in [socket, fifo, "/dev/null".into()] {
            assert_eq!(
                files_for(vec![path.clone()], 1),
                (Vec::new(), vec![NotAttached::NoFile]),
                "{path:?}"
            );
        }
    }

    #[test]
    fn no_more_paths_are_looked_at_than_the_bound() {
        let dir = Folder::new("parties-attach-many");
        let mut paths = vec![dir.folder("one"); MAX_ATTACHED_PATHS];
        assert_eq!(
            files_for(paths.clone(), 1),
            (Vec::new(), vec![NotAttached::NoFile])
        );
        paths.push(dir.file("last.txt"));
        assert_eq!(
            files_for(paths, 1),
            (Vec::new(), vec![NotAttached::NoFile, NotAttached::NoRoom])
        );
    }
}
