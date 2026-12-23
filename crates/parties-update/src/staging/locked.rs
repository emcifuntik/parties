//! A package that is held while it is used.

use std::fs::File;
use std::io::{self, Read as _, Seek as _};
use std::path::{Path, PathBuf};

use sha2::{Digest as _, Sha256};

use super::{CHUNK, StageError};
use crate::manifest::Package;

/// A verified package that nobody else can change while this lives.
#[derive(Debug)]
pub struct LockedPackage {
    file: File,
    path: PathBuf,
}

impl LockedPackage {
    /// Opens the file at `path` and verifies through its handle that it is
    /// `package` ([`super::Staged::lock`]).
    pub(super) fn open(path: &Path, package: &Package) -> Result<Self, StageError> {
        let mut file = open_locked(path).map_err(StageError::Disk)?;
        let size = file.metadata().map_err(StageError::Disk)?.len();
        if size != package.size {
            return Err(StageError::Size);
        }
        let mut hash = Sha256::new();
        let mut chunk = vec![0_u8; CHUNK];
        loop {
            match file.read(&mut chunk) {
                Ok(0) => break,
                Ok(count) => hash.update(&chunk[..count]),
                Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                Err(error) => return Err(StageError::Disk(error)),
            }
        }
        if <[u8; 32]>::from(hash.finalize()) != package.sha256 {
            return Err(StageError::Hash);
        }
        file.rewind().map_err(StageError::Disk)?;
        Ok(Self {
            file,
            path: path.to_owned(),
        })
    }

    /// Where it is.
    #[must_use]
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// The handle that holds it: a further check (the publisher) reads
    /// through it.
    #[must_use]
    pub const fn file(&self) -> &File {
        &self.file
    }
}

/// Opens a file for reading and lets others only read it (and run it)
/// meanwhile.
#[cfg(windows)]
fn open_locked(path: &Path) -> io::Result<File> {
    use std::os::windows::fs::OpenOptionsExt as _;

    /// `FILE_SHARE_READ`: neither writing nor removing nor renaming.
    const SHARE_READ: u32 = 1;
    std::fs::OpenOptions::new()
        .read(true)
        .share_mode(SHARE_READ)
        .open(path)
}

/// Other systems have no such lock: there it is the directory that nobody
/// else can enter ([`super::Staging`]).
#[cfg(not(windows))]
fn open_locked(path: &Path) -> io::Result<File> {
    File::open(path)
}
