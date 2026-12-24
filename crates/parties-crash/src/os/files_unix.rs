//! Files of our own, on systems with inodes.

use std::fs::{File, Metadata, OpenOptions};
use std::io;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::Path;

/// Opens a file for reading, if it is a regular one with this name alone:
/// neither a link nor a pipe, and no second name of another file.
pub(crate) fn open_own(path: &Path) -> io::Result<File> {
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)?;
    let metadata = file.metadata()?;
    if metadata.is_file() && metadata.nlink() == 1 {
        Ok(file)
    } else {
        Err(io::ErrorKind::InvalidInput.into())
    }
}

/// Whether this is a folder itself and no link to one. `metadata` is that of
/// the entry, not of what it leads to.
pub(crate) fn is_real_folder(metadata: &Metadata) -> bool {
    metadata.is_dir()
}
