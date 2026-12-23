//! Which version may be installed over which.

use parties_update::bundle::Bundle;
use parties_update::desktop::Record;

use crate::install::InstallError;

/// Whether the package may go over the version that is there, `before`. An
/// older one only when `allow_older`: the user asked the client for exactly
/// that build ([`parties_update::desktop::ALLOW_OLDER_OPTION`]).
///
/// # Errors
///
/// [`InstallError::Newer`].
pub fn check_version(
    before: Option<&Record>,
    bundle: &Bundle<'_>,
    allow_older: bool,
) -> Result<(), InstallError> {
    match before {
        Some(before) if before.version > bundle.version && !allow_older => {
            Err(InstallError::Newer(before.version.clone()))
        }
        _ => Ok(()),
    }
}
