//! The two directories of an import: the upload directory of the 1.x
//! server, which is only read, and the data directory of the 2.0 server,
//! which is new.
//!
//! A path of the 1.x database is data. The mapping has already reduced it
//! to plain components ([`super::mapping::path_inside`]); here it is
//! joined to the upload directory and, once the links on the way are
//! resolved, must still lie inside it.

use std::fs::{self, File, OpenOptions};
use std::io::{self, ErrorKind, Read, Write};
use std::path::{Component, Path, PathBuf};

use parties_proto::limits::CONTENT_HASH_LEN;
use sha2::{Digest, Sha512};

use super::ImportError;
use super::report::Reason;
use crate::net::files::SNIFF_LEN;

/// How many bytes of a file are in memory while it is copied.
pub(crate) const COPY_BUFFER_LEN: usize = 64 * 1024;

/// The file name of the database in a 2.0 data directory
/// (`docs/rust-rewrite/06-server-design.md` section 7.3).
pub(crate) const DATABASE_FILE: &str = "parties.db";

fn io_error(action: &'static str, path: &Path) -> impl FnOnce(io::Error) -> ImportError {
    let path = path.to_path_buf();
    move |source| ImportError::Io {
        action,
        path,
        source,
    }
}

/// Whether an error says that there is no such file, as opposed to a file
/// that cannot be read.
fn is_absent(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        ErrorKind::NotFound | ErrorKind::NotADirectory | ErrorKind::InvalidFilename
    )
}

/// The upload directory of the 1.x server.
#[derive(Debug)]
pub(crate) struct Uploads {
    root: PathBuf,
    /// The directory with every link resolved; `None` when it does not
    /// exist.
    resolved: Option<PathBuf>,
}

impl Uploads {
    /// Looks at the directory. One that does not exist holds no file.
    pub(crate) fn open(root: &Path) -> Result<Self, ImportError> {
        let resolved = match fs::canonicalize(root) {
            Ok(resolved) => Some(resolved),
            Err(error) if is_absent(&error) => None,
            Err(error) => return Err(io_error("look at the upload directory", root)(error)),
        };
        Ok(Self {
            root: root.to_path_buf(),
            resolved,
        })
    }

    /// Whether the directory exists.
    pub(crate) const fn exists(&self) -> bool {
        self.resolved.is_some()
    }

    /// The file a path of the database names.
    pub(crate) fn path(&self, relative: &Path) -> PathBuf {
        self.root.join(relative)
    }

    /// How long the file at `relative` is, or why it cannot be imported.
    /// A file that is there and cannot be opened is an error: the operator
    /// has to decide about it, not the import.
    pub(crate) fn find(&self, relative: &Path) -> Result<Result<u64, Reason>, ImportError> {
        let Some(root) = &self.resolved else {
            return Ok(Err(Reason::FileMissing));
        };
        let path = self.path(relative);
        let resolved = match fs::canonicalize(&path) {
            Ok(resolved) => resolved,
            Err(error) if is_absent(&error) => return Ok(Err(Reason::FileMissing)),
            Err(error) => return Err(io_error("look at the uploaded file", &path)(error)),
        };
        // A link inside the directory may point anywhere.
        if !resolved.starts_with(root) {
            return Ok(Err(Reason::PathOutside));
        }
        let metadata =
            fs::metadata(&resolved).map_err(io_error("look at the uploaded file", &path))?;
        if !metadata.is_file() {
            return Ok(Err(Reason::NotAFile));
        }
        File::open(&resolved).map_err(io_error("open the uploaded file", &path))?;
        Ok(Ok(metadata.len()))
    }
}

/// Copies a file and returns its length, its SHA-512, computed while it
/// streams, and its first [`SNIFF_LEN`] bytes (fewer for a shorter file),
/// for the media type: at most [`COPY_BUFFER_LEN`] bytes of it are in
/// memory. The destination must not exist; its directories are created.
pub(crate) fn copy_hashed(
    from: &Path,
    to: &Path,
) -> Result<(u64, [u8; CONTENT_HASH_LEN], Vec<u8>), ImportError> {
    let mut source = File::open(from).map_err(io_error("open the uploaded file", from))?;
    if let Some(parent) = to.parent() {
        fs::create_dir_all(parent).map_err(io_error("create the directory", parent))?;
    }
    let mut target = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(to)
        .map_err(io_error("create the file", to))?;
    let mut hasher = Sha512::new();
    let mut buffer = vec![0u8; COPY_BUFFER_LEN];
    let mut length = 0u64;
    let mut head = Vec::with_capacity(SNIFF_LEN);
    loop {
        let read = match source.read(&mut buffer) {
            Ok(0) => break,
            Ok(read) => read,
            Err(error) if error.kind() == ErrorKind::Interrupted => continue,
            Err(error) => return Err(io_error("read the uploaded file", from)(error)),
        };
        let wanted = SNIFF_LEN.saturating_sub(head.len()).min(read);
        head.extend_from_slice(&buffer[..wanted]);
        hasher.update(&buffer[..read]);
        target
            .write_all(&buffer[..read])
            .map_err(io_error("write the file", to))?;
        length += u64::try_from(read).unwrap_or(0);
    }
    target.sync_all().map_err(io_error("write the file", to))?;
    Ok((length, hasher.finalize().into(), head))
}

/// Whether a path a file layout returned stays inside the data directory:
/// relative, not empty, plain components only.
pub(crate) fn is_plain_relative(path: &Path) -> bool {
    let mut components = path.components().peekable();
    components.peek().is_some()
        && components.all(|component| matches!(component, Component::Normal(_)))
}

/// The data directory of the new 2.0 server.
#[derive(Debug)]
pub(crate) struct Target {
    root: PathBuf,
    /// The import created the directory itself; otherwise it was there and
    /// empty.
    created: bool,
}

impl Target {
    /// Whether `root` can take an import: it does not exist, or it is an
    /// empty directory. Nothing is touched.
    pub(crate) fn check(root: &Path) -> Result<(), ImportError> {
        match fs::read_dir(root) {
            Ok(mut entries) => match entries.next() {
                None => Ok(()),
                Some(_) => Err(ImportError::TargetNotEmpty(root.to_path_buf())),
            },
            Err(error) if error.kind() == ErrorKind::NotFound => Ok(()),
            // A file, for one.
            Err(error) if error.kind() == ErrorKind::NotADirectory => {
                Err(ImportError::TargetNotEmpty(root.to_path_buf()))
            }
            Err(error) => match fs::symlink_metadata(root) {
                Ok(metadata) if !metadata.is_dir() => {
                    Err(ImportError::TargetNotEmpty(root.to_path_buf()))
                }
                _ => Err(io_error("look at the target directory", root)(error)),
            },
        }
    }

    /// Checks `root` as [`Target::check`] does and creates it when it does
    /// not exist. Its parent must exist.
    pub(crate) fn prepare(root: &Path) -> Result<Self, ImportError> {
        Self::check(root)?;
        let created = match fs::create_dir(root) {
            Ok(()) => true,
            Err(error) if error.kind() == ErrorKind::AlreadyExists => false,
            Err(error) => return Err(io_error("create the target directory", root)(error)),
        };
        Ok(Self {
            root: root.to_path_buf(),
            created,
        })
    }

    /// The directory.
    pub(crate) fn root(&self) -> &Path {
        &self.root
    }

    /// Takes back everything the import wrote: the directory itself when
    /// the import created it, else everything in it.
    pub(crate) fn remove(&self) -> io::Result<()> {
        if self.created {
            return fs::remove_dir_all(&self.root);
        }
        for entry in fs::read_dir(&self.root)? {
            let entry = entry?;
            if entry.file_type()?.is_dir() {
                fs::remove_dir_all(entry.path())?;
            } else {
                fs::remove_file(entry.path())?;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_layout_path_is_plain_and_relative() {
        assert!(is_plain_relative(Path::new("files/abc/0001")));
        assert!(!is_plain_relative(Path::new("")));
        assert!(!is_plain_relative(Path::new("../files/1")));
        assert!(!is_plain_relative(Path::new("files/../../1")));
        assert!(!is_plain_relative(Path::new("/files/1")));
        if cfg!(windows) {
            assert!(!is_plain_relative(Path::new(r"C:\files\1")));
            assert!(!is_plain_relative(Path::new(r"\files\1")));
        }
    }
}
