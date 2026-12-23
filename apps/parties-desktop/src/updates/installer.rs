//! What the updater asks of the system: to start the installation of an
//! update, and to say who signed it.

use std::ffi::OsString;
use std::fs::File;
use std::path::Path;

use parties_update::Version;
use parties_update::desktop::ALLOW_OLDER_OPTION;

use super::SETUP_LOG;
use crate::services::ServiceError;

/// An update whose package was verified, on its way to be installed.
#[derive(Clone, Copy, Debug)]
pub struct Update<'a> {
    /// The package. Nobody else can change it while it is installed.
    pub package: &'a Path,
    /// The version its manifest was signed for.
    pub version: &'a Version,
    /// It is older than the client that runs, and that is what is wanted.
    /// Without it an installer refuses an older version.
    pub allow_older: bool,
    /// Who must have signed what is installed, in a build that expects
    /// somebody.
    pub publisher: Option<&'a str>,
    /// The private folder of the downloads.
    pub downloads: &'a Path,
}

impl Update<'_> {
    /// The arguments of a package that is an installer (`apps/parties-setup`).
    #[must_use]
    pub fn setup_args(&self) -> Vec<OsString> {
        let mut args = vec![
            "--update".into(),
            "--log".into(),
            self.downloads.join(SETUP_LOG).into(),
        ];
        if self.allow_older {
            args.push(ALLOW_OLDER_OPTION.into());
        }
        args
    }
}

/// Why an installation was not started. Its text is for the log.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum StartError {
    /// This user may not change the folder the client is in.
    #[error("the folder of the client cannot be written to: {0}")]
    Folder(String),
    /// What is in the package is not signed by the expected publisher.
    #[error("not signed by the expected publisher: {0}")]
    Publisher(String),
    /// What is in the package does not run on this version of the system.
    #[error("not for this version of the system: {0}")]
    System(String),
    /// The client may not end now.
    #[error("the user is in a call")]
    InCall,
    /// Anything else.
    #[error(transparent)]
    Service(#[from] ServiceError),
}

/// Says whether the client may end now, for an update that is installed.
pub type MayEnd<'a> = &'a dyn Fn() -> bool;

/// The installer of an update.
pub trait Installer: Send + Sync {
    /// Whether the package `file`, which is open and lies at `path`, is
    /// signed by `publisher`, with a certificate the system trusts.
    fn is_signed_by(&self, file: &File, path: &Path, publisher: &str) -> bool;

    /// Installs `update` as far as it can be done while this client runs,
    /// and sees to it that the new client starts once this one has ended.
    /// Blocks for as long as that takes. `may_end` says whether the client
    /// may end now. An installer that needs time asks it right before the
    /// step that cannot be taken back.
    ///
    /// # Errors
    ///
    /// A [`StartError`]: the client that runs is in its place as before.
    fn start(&self, update: &Update<'_>, may_end: MayEnd<'_>) -> Result<(), StartError>;

    /// Removes what an earlier installation left behind, here and in the
    /// private folder of the downloads. Nothing is being installed
    /// meanwhile. Blocks.
    fn clean_up(&self, downloads: &Path) {
        // An installer that is a program of its own does that itself.
        let _ = downloads;
    }
}
