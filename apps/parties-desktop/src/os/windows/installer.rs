//! Starting the installer of an update.

use std::ffi::OsString;
use std::fs::File;
use std::path::Path;
use std::process::Command;

use super::win32::authenticode;
use crate::services::{Installer, ServiceError};

/// Starts installers as programs of the current user.
#[derive(Clone, Copy, Debug)]
pub struct SystemInstaller;

impl Installer for SystemInstaller {
    fn is_signed_by(&self, file: &File, path: &Path, publisher: &str) -> bool {
        authenticode::publisher(file, path).as_deref() == Some(publisher)
            && !authenticode::is_revoked(file, path)
    }

    fn start(&self, setup: &Path, args: &[OsString]) -> Result<(), ServiceError> {
        Command::new(setup)
            .args(args)
            // Not the folder of the client, which it is about to change.
            .current_dir(std::env::temp_dir())
            .spawn()
            .map(drop)
            .map_err(ServiceError::failed)
    }
}
