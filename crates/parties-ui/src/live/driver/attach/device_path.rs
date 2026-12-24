//! Paths that name a device or a pipe and no file.
//!
//! Windows reaches them through paths, and a question to the disk is no way
//! to tell them from files: a named pipe answers that it is a file, and the
//! question itself already opens it. So the path is looked at before anything
//! is asked or opened. On the other systems a device, a socket and a FIFO are
//! entries of a folder whose type says what they are, and no path is told
//! apart by its text.

use std::path::Path;

/// Whether `path` leads into the devices of the system. Nothing is opened.
#[cfg(windows)]
pub(super) fn names_a_device(path: &Path) -> bool {
    // The system makes a whole path of `COM1` and of `C:\folder\NUL` by its own
    // rules, which are not the same in every version of it.
    into_devices(path) || std::path::absolute(path).is_ok_and(|whole| into_devices(&whole))
}

#[cfg(not(windows))]
pub(super) fn names_a_device(_path: &Path) -> bool {
    false
}

/// Whether a path begins in the devices: `\\.\COM1`, `\\?\pipe\name`,
/// `\\?\GLOBALROOT\Device`, or the pipes of a server,
/// `\\server\pipe\name`. After `\\?\` a file is on a drive, on a share or on a
/// volume, and everything else is a device.
#[cfg(windows)]
fn into_devices(path: &Path) -> bool {
    use std::path::{Component, Prefix};

    const PIPES: [&str; 3] = ["pipe", "mailslot", "ipc$"];
    let Some(Component::Prefix(prefix)) = path.components().next() else {
        return false;
    };
    match prefix.kind() {
        Prefix::DeviceNS(_) => true,
        Prefix::Verbatim(name) => !name
            .to_string_lossy()
            .to_ascii_lowercase()
            .starts_with("volume{"),
        Prefix::UNC(_, share) | Prefix::VerbatimUNC(_, share) => {
            PIPES.iter().any(|pipes| share.eq_ignore_ascii_case(pipes))
        }
        Prefix::VerbatimDisk(_) | Prefix::Disk(_) => false,
    }
}

#[cfg(windows)]
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_path_into_the_devices_is_told_from_the_path_of_a_file() {
        for device in [
            "NUL",
            "nul",
            "COM1",
            "CON",
            r"\\.\COM1",
            r"\\.\pipe\name",
            r"\\.\PhysicalDrive0",
            "//./pipe/name",
            r"\\?\pipe\name",
            r"\\?\GLOBALROOT\Device\NamedPipe\name",
            r"\\?\GlobalRoot\Device\Null",
            r"\\server\pipe\name",
            r"\\server\PIPE\name",
            r"\\?\UNC\server\pipe\name",
            r"\\server\mailslot\name",
            r"\\server\IPC$\name",
        ] {
            assert!(names_a_device(Path::new(device)), "{device}");
        }
        for file in [
            "notes.txt",
            r"C:\folder\notes.txt",
            r"\\?\C:\folder\notes.txt",
            r"\\server\share\pipe\notes.txt",
            r"\\?\UNC\server\share\notes.txt",
            r"\\?\Volume{00000000-0000-0000-0000-000000000000}\notes.txt",
            r"C:\pipe\com.txt",
            "",
        ] {
            assert!(!names_a_device(Path::new(file)), "{file}");
        }
    }
}
