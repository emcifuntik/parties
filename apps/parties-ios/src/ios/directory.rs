//! The directories in the container of the application: that of the client
//! database, `Library/Application Support/Parties`, `Documents` for what the
//! user saves, and `tmp`.
//!
//! The first is kept out of the backups of the phone. The keys of the user are
//! in the keychain for this device only, so a backup that is restored on
//! another phone would bring a database that names keys which are not there.
//! Android keeps it out for the same reason. After the loss of a phone the
//! recovery phrase brings the identity back, and the user joins each party
//! again.
//!
//! The files have the protection iOS gives by default: readable once the phone
//! was unlocked after its start, so a voice room goes on behind a locked
//! screen. The entries in the keychain are the same.
//!
//! `Documents` is the user's: the application Files shows it, and lets them do
//! with it what they like, because the `Info.plist` says so
//! (`UIFileSharingEnabled`, `LSSupportsOpeningDocumentsInPlace`). It goes into
//! the backups, as any files of theirs.

#![allow(unsafe_code)]

use std::io;
use std::path::{Path, PathBuf};

use objc2::rc::autoreleasepool;
use objc2_foundation::{
    NSBundle, NSError, NSFileManager, NSNumber, NSSearchPathDirectory, NSSearchPathDomainMask,
    NSURL, NSURLIsExcludedFromBackupKey,
};

use crate::temporary::Temporary;

/// Why there is no directory.
#[derive(Debug, thiserror::Error)]
pub(super) enum DirectoryError {
    /// iOS named none.
    #[error("the system names no such directory (code {0})")]
    NotNamed(isize),
    /// It could not be made.
    #[error("the directory for the application's data could not be made: {0}")]
    NotMade(#[from] io::Error),
}

/// The directory, made if it is missing.
pub(super) fn open() -> Result<PathBuf, DirectoryError> {
    let directory =
        crate::data::directory(&named(NSSearchPathDirectory::ApplicationSupportDirectory)?)?;
    // It is said at each start: nobody promises that it is kept.
    if let Err(code) = keep_out_of_backups(&directory) {
        tracing::warn!(
            code,
            "the client's data may go into the backups of the phone"
        );
    }
    Ok(directory)
}

/// The directory of what the user saves. None if iOS names none: then nothing
/// is saved, and everything else goes on.
pub(super) fn documents() -> Option<PathBuf> {
    let documents = named(NSSearchPathDirectory::DocumentDirectory);
    if let Err(error) = &documents {
        tracing::warn!(%error, "no file of a message can be saved");
    }
    documents.ok()
}

/// The directory of what is only there to be sent, without what earlier runs
/// left in it.
pub(super) fn temporary() -> Temporary {
    let identifier = autoreleasepool(|_| NSBundle::mainBundle().bundleIdentifier());
    let identifier = identifier.map(|it| it.to_string()).unwrap_or_default();
    Temporary::cleared(std::env::temp_dir(), &identifier)
}

/// The directory iOS names for `purpose`, made if it is missing.
fn named(purpose: NSSearchPathDirectory) -> Result<PathBuf, DirectoryError> {
    autoreleasepool(|_| {
        let manager = NSFileManager::defaultManager();
        let url = manager
            .URLForDirectory_inDomain_appropriateForURL_create_error(
                purpose,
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
