//! Files of our own, on Windows.

use std::fs::{File, Metadata, OpenOptions};
use std::io;
use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
use std::os::windows::io::AsRawHandle;
use std::path::Path;

use windows_sys::Win32::Storage::FileSystem::{
    BY_HANDLE_FILE_INFORMATION, FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_REPARSE_POINT,
    FILE_FLAG_OPEN_REPARSE_POINT, GetFileInformationByHandle,
};

/// Opens a file for reading, if it is a regular one with this name alone:
/// neither a link nor any other reparse point, and no second name of another
/// file.
pub(crate) fn open_own(path: &Path) -> io::Result<File> {
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)?;
    let mut about = BY_HANDLE_FILE_INFORMATION::default();
    #[allow(unsafe_code)]
    // SAFETY: the handle is that of the open file, the structure the one the
    // call fills.
    let known = unsafe { GetFileInformationByHandle(file.as_raw_handle(), &raw mut about) };
    if known == 0 {
        return Err(io::Error::last_os_error());
    }
    let special = FILE_ATTRIBUTE_DIRECTORY | FILE_ATTRIBUTE_REPARSE_POINT;
    if about.dwFileAttributes & special == 0 && about.nNumberOfLinks == 1 {
        Ok(file)
    } else {
        Err(io::ErrorKind::InvalidInput.into())
    }
}

/// Whether this is a folder itself: no link to one, no junction and no other
/// reparse point. `metadata` is that of the entry, not of what it leads to.
pub(crate) fn is_real_folder(metadata: &Metadata) -> bool {
    let special = FILE_ATTRIBUTE_DIRECTORY | FILE_ATTRIBUTE_REPARSE_POINT;
    metadata.file_attributes() & special == FILE_ATTRIBUTE_DIRECTORY
}
