//! Makes a release of the Parties client
//! (`docs/rust-rewrite/11-quality-and-release.md` sections 5 and 6).
//!
//! | Command | Module | Runs where |
//! |---|---|---|
//! | `keygen`, `public-key` | [`key`] | On the machine that keeps the release key |
//! | `windows` | [`windows`] | On a Windows build machine, without the release key |
//! | `manifest`, `verify` | [`feed`] | Where the release key is; `verify` anywhere |
//!
//! The release key and the build do not meet: the build needs the public
//! half, and the signature needs the finished installer and nothing of the
//! source tree.

pub mod cli;
pub mod feed;
pub mod key;
pub mod windows;

use std::path::{Path, PathBuf};

/// Why a command did not do what it was asked.
#[derive(Debug, thiserror::Error)]
pub enum ReleaseError {
    /// A file.
    #[error("{path}: {error}", path = path.display())]
    File {
        /// The file.
        path: PathBuf,
        /// What the system reports.
        error: std::io::Error,
    },
    /// Anything else, in words.
    #[error("{0}")]
    Refused(String),
}

impl ReleaseError {
    fn refused(what: impl Into<String>) -> Self {
        Self::Refused(what.into())
    }
}

/// Puts the name of a file to what the system reports about it.
fn file(path: &Path) -> impl FnOnce(std::io::Error) -> ReleaseError {
    let path = path.to_owned();
    move |error| ReleaseError::File { path, error }
}
