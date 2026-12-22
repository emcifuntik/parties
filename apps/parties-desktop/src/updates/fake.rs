//! The installer as tests see it: it is started only in name, and
//! remembers what it was asked.

use std::ffi::OsString;
use std::fs::File;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use super::{Installer, MayEnd, StartError, Update, lock};
use crate::services::ServiceError;

/// How often an installation that is held looks whether it may go on.
const LOOK: Duration = Duration::from_millis(5);

/// An installer that is started only in name.
#[derive(Debug, Default)]
pub struct FakeInstaller {
    /// Who signed every installer; `None` is nobody.
    pub signed_by: Mutex<Option<String>>,
    /// The system refuses to start it.
    pub refuses: AtomicBool,
    /// The user may not change the folder of the client.
    pub locked_folder: AtomicBool,
    /// An installation takes for as long as this is set.
    pub held: AtomicBool,
    /// The folders of downloads that were cleaned up.
    pub cleaned: Mutex<Vec<PathBuf>>,
    busy: AtomicBool,
    started: Mutex<Vec<(PathBuf, Vec<OsString>)>>,
}

impl FakeInstaller {
    /// The installers that were started, with their arguments.
    pub fn started(&self) -> Vec<(PathBuf, Vec<OsString>)> {
        lock(&self.started).clone()
    }

    /// Whether an installation is under way.
    pub fn is_busy(&self) -> bool {
        self.busy.load(Ordering::Acquire)
    }
}

impl Installer for FakeInstaller {
    fn is_signed_by(&self, _file: &File, _path: &Path, publisher: &str) -> bool {
        lock(&self.signed_by).as_deref() == Some(publisher)
    }

    fn start(&self, update: &Update<'_>, may_end: MayEnd<'_>) -> Result<(), StartError> {
        let setup = update.package;
        // It is still held: nobody can have changed it.
        if cfg!(windows) {
            assert!(std::fs::OpenOptions::new().write(true).open(setup).is_err());
        }
        if self.refuses.load(Ordering::Acquire) {
            return Err(ServiceError::Failed("refused".to_owned()).into());
        }
        if self.locked_folder.load(Ordering::Acquire) {
            return Err(StartError::Folder("refused".to_owned()));
        }
        self.busy.store(true, Ordering::Release);
        while self.held.load(Ordering::Acquire) {
            std::thread::sleep(LOOK);
        }
        self.busy.store(false, Ordering::Release);
        if !may_end() {
            return Err(StartError::InCall);
        }
        lock(&self.started).push((setup.to_owned(), update.setup_args().to_vec()));
        Ok(())
    }

    fn clean_up(&self, downloads: &Path) {
        lock(&self.cleaned).push(downloads.to_owned());
    }
}
