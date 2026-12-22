//! Removing the identity of a data directory without a window: what the
//! uninstaller asks of the client when the user removes their data as well
//! (`--forget-identity`).
//!
//! The keys are in the credential store of the system under names only the
//! client database knows. Deleting the data directory alone would leave
//! them there with nothing that could ever remove them.

use parties_store::{KeystoreError, Store, StoreError};

use crate::paths::DataDir;
use crate::platform::KeystoreChoice;

/// Why the identity is still there.
#[derive(Debug, thiserror::Error)]
pub enum ForgetError {
    /// The keystore.
    #[error(transparent)]
    Keystore(#[from] KeystoreError),
    /// The client database, or an entry of the keystore.
    #[error(transparent)]
    Store(#[from] StoreError),
}

/// Removes the keys of the identity of `data` from the keystore. A data
/// directory without a database has none, and gets none.
///
/// # Errors
///
/// A [`ForgetError`].
pub fn forget_identity(data: &DataDir, keystore: &KeystoreChoice) -> Result<(), ForgetError> {
    if !data.database().exists() {
        return Ok(());
    }
    let keystore = keystore.open(&data.keystore())?;
    Store::open(data.database())?.remove_identity(&*keystore)?;
    Ok(())
}
