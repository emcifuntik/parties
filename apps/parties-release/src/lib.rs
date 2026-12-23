//! Makes a release of the Parties client
//! (`docs/architecture/11-quality-and-release.md` sections 5 and 6).
//!
//! | Command | Module | Runs where |
//! |---|---|---|
//! | `keygen`, `public-key` | [`key`] | On the machine that keeps the release key |
//! | `windows` | [`windows`] | On a Windows build machine, without the release key |
//! | `windows-programs`, `windows-installer` | [`windows`] | The same where the signature is made elsewhere: a workflow |
//! | `macos-app`, `macos-image` | [`macos`] | On a Mac |
//! | `licences` | [`licences`] | Where the sources are: a workflow, or an image being built |
//! | `manifest`, `take-back` | [`feed`], [`made_for`] | Where the release key is |
//! | `verify`, `plan` | [`feed`], [`plan`] | Anywhere |
//!
//! The release key and the build do not meet: the build needs the public
//! half, and the signature needs the finished installer and nothing of the
//! source tree.

pub mod cli;
pub mod feed;
pub mod key;
pub mod licences;
pub mod macos;
pub mod made_for;
pub mod plan;
#[cfg(test)]
mod testing;
pub mod windows;

use std::path::{Path, PathBuf};
use std::process::Command;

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

/// The root of the source tree this program was built from.
fn source_root() -> Result<PathBuf, ReleaseError> {
    let here = Path::new(env!("CARGO_MANIFEST_DIR"));
    let root = here
        .join("..")
        .join("..")
        .canonicalize()
        .map_err(file(here))?;
    // `cmd` and some tools do not take the long form of a path.
    Ok(PathBuf::from(
        root.to_string_lossy().trim_start_matches(r"\\?\"),
    ))
}

/// The cargo this program was started by, or the one on the path, at work
/// in `root`.
fn cargo(root: &Path) -> Command {
    let mut command = Command::new(std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into()));
    command.current_dir(root);
    command
}
