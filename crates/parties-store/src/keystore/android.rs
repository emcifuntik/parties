//! The credential store of Android, through the keyring project's crate for
//! it.
//!
//! Read in the source of `android-native-keyring-store` 2.0.0:
//!
//! - **The bytes** are in a file of the application's `SharedPreferences`,
//!   one string for each entry: the nonce and the ciphertext in Base64. Its
//!   key is `<entry>` and `<service>` with a divider between them, not
//!   sealed.
//! - **The cipher** is AES in GCM without padding, with a nonce of 12 bytes
//!   that the system draws for each write and a tag of 128 bits.
//! - **The key** is made by the provider `AndroidKeyStore`, one for the
//!   file, under the file's name. The crate never sees its bytes. It asks for
//!   no key size and takes the system's, and it does not ask whether the
//!   phone keeps the key in hardware.

use std::collections::HashMap;
use std::sync::Arc;

pub(super) use android_native_keyring_store::Store;
use keyring_core::Error;

use super::KEYSTORE_SERVICE;

/// Opens the one file the application keeps its secrets in; the first time
/// it makes the file and the key. The services share it: the service is part
/// of the name of an entry.
///
/// The file remembers how it was made and does not open in another way, so
/// neither value can change once a client was released.
pub(super) fn open_store() -> Result<Arc<Store>, Error> {
    Store::new_with_configuration(&HashMap::from([
        // The file is `keyring-Parties`.
        ("name", KEYSTORE_SERVICE),
        // A reconnect reads the identity key while the screen is locked and
        // nobody is there to unlock anything.
        ("user-auth-required", "false"),
    ]))
}
