//! The directory of the client database: `Library/Application Support/Parties`
//! in the container of the application.
//!
//! It is kept out of the backups of the phone. The keys of the user are in the
//! keychain for this device only, so a backup that is restored on another
//! phone would bring a database that names keys which are not there. Android
//! keeps it out for the same reason. After the loss of a phone the recovery
//! phrase brings the identity back, and the user joins each party again.
//!
//! The files have the protection iOS gives by default: readable once the phone
//! was unlocked after its start, so a voice room goes on behind a locked
//! screen. The entries in the keychain are the same.

#![allow(unsafe_code)]

use std::io;
use std::path::{Path, PathBuf};

use objc2::rc::autoreleasepool;
use objc2_foundation::{
    NSError, NSFileManager, NSNumber, NSSearchPathDirectory, NSSearchPathDomainMask, NSURL,
    NSURLIsExcludedFromBackupKey,
};

/// Why there is no directory.
#[derive(Debug, thiserror::Error)]
pub(super) enum DirectoryError {
    /// iOS named none.
    #[error("the system names no directory for the application's data (code {0})")]
    NotNamed(isize),
    /// It could not be made.
    #[error("the directory for the application's data could not be made: {0}")]
    NotMade(#[from] io::Error),
}

/// The directory, made if it is missing.
pub(super) fn open() -> Result<PathBuf, DirectoryError> {
    let directory = crate::data::directory(&support()?)?;
    // It is said at each start: nobody promises that it is kept.
    if let Err(code) = keep_out_of_backups(&directory) {
        tracing::warn!(
            code,
            "the client's data may go into the backups of the phone"
        );
    }
    Ok(directory)
}

fn support() -> Result<PathBuf, DirectoryError> {
    autoreleasepool(|_| {
        let manager = NSFileManager::defaultManager();
        let url = manager
            .URLForDirectory_inDomain_appropriateForURL_create_error(
                NSSearchPathDirectory::ApplicationSupportDirectory,
                NSSearchPathDomainMask::UserDomainMask,
                None,
                true,
            )
            .map_err(|error| DirectoryError::NotNamed(error.code()))?;
        url.to_file_path().ok_or(DirectoryError::NotNamed(0))
    })
}

/// Tells iOS to leave out `directory` with all that is in it. An error is the
/// code of the refusal.
fn keep_out_of_backups(directory: &Path) -> Result<(), isize> {
    autoreleasepool(|_| {
        let url = NSURL::from_directory_path(directory).ok_or(0_isize)?;
        let yes = NSNumber::numberWithBool(true);
        // SAFETY: the constant is there as long as Foundation is, and by
        // `NSURL.h` the value of this key is a number that is true or false.
        let set =
            unsafe { url.setResourceValue_forKey_error(Some(&yes), NSURLIsExcludedFromBackupKey) };
        set.map_err(|error| NSError::code(&error))
    })
}
