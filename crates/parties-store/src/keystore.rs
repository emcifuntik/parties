//! Where secrets live: the [`Keystore`] trait and its two implementations
//! (`docs/architecture/04-connection-security.md` section 9).
//!
//! A keystore is a small map from an entry name to secret bytes, kept by the
//! operating system and protected by the user's sign-in: Windows Credential
//! Manager, the Keychain on macOS and iOS. The client database never
//! holds what goes in here.
//!
//! | Implementation | Keeps secrets | Used by |
//! |---|---|---|
//! | [`OsKeystore`] | In the operating system's credential store | The client |
//! | [`MemoryKeystore`] | In the process, until it is dropped | Tests, and a headless client that must leave nothing behind |
//!
//! The platform shell may bring its own implementation (a Keychain access
//! group on iOS, for example); the trait is the seam.
//!
//! What this crate stores through the trait is described in
//! [`crate::secret`]. Entry names are not secret: the name of an identity
//! key's entry contains its public key.
//!
//! # Stored, or held
//!
//! A keystore keeps a secret in one of two ways. [`Keystore::put`] stores
//! it: it is there in the next run. [`Keystore::hold`] keeps it in the
//! memory of the process and nowhere else: it is gone when the client ends.
//! The key a hardware key gives is held, never stored, so that the next run
//! needs the hardware key again
//! (`docs/architecture/13-profiles-access-and-hardware-keys.md` section
//! 6.7). Reading does not tell the two apart: [`Keystore::get`] answers
//! with what is held before it looks at what is stored. [`HeldSecrets`] is
//! the held half, for every implementation to build on.

use core::fmt;
use std::collections::BTreeMap;
use std::sync::{Mutex, MutexGuard, PoisonError};

use zeroize::Zeroizing;

use crate::limits::{MAX_ENTRY_NAME_LEN, MAX_SECRET_LEN};

#[cfg(target_os = "android")]
mod android;

/// The service name under which the client keeps its entries in the
/// operating system's credential store.
pub const KEYSTORE_SERVICE: &str = "Parties";

/// Why the keystore did not do what was asked.
///
/// No variant carries the content of an entry.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum KeystoreError {
    /// This platform has no credential store this crate can use yet.
    #[error("there is no keystore for this platform")]
    Unsupported,
    /// The credential store exists but cannot be used now: it is locked, or
    /// the process may not access it. The text is the platform's reason.
    #[error("the keystore cannot be accessed: {0}")]
    NoAccess(String),
    /// The entry name is empty, longer than [`MAX_ENTRY_NAME_LEN`], or has a
    /// character other than an ASCII letter, a digit, `-`, `_` or `.`.
    #[error("the keystore entry name is not valid")]
    EntryName,
    /// The secret is empty or longer than [`MAX_SECRET_LEN`].
    #[error("a secret of {len} bytes does not fit a keystore entry")]
    SecretLength {
        /// The length that was refused, in bytes.
        len: usize,
    },
    /// The credential store holds something under the name that it cannot
    /// hand back as bytes.
    #[error("the keystore entry cannot be read")]
    Unreadable,
    /// The credential store reported a failure. The text is the platform's
    /// description of it.
    #[error("the keystore failed: {0}")]
    Platform(String),
}

/// A place that keeps secrets for the client.
///
/// Implementations are shared between threads. They accept exactly the
/// names [`check_entry_name`] accepts and secrets of 1 to
/// [`MAX_SECRET_LEN`] bytes, so that what works with one keystore works
/// with every other.
pub trait Keystore: Send + Sync {
    /// Stores `secret` under `entry`, replacing what was there.
    ///
    /// # Errors
    ///
    /// [`KeystoreError::EntryName`], [`KeystoreError::SecretLength`], or
    /// what the platform reports.
    fn put(&self, entry: &str, secret: &[u8]) -> Result<(), KeystoreError>;

    /// Keeps `secret` under `entry` for as long as the keystore lives, in
    /// the memory of the process and nowhere else: nothing is written to
    /// the credential store, to a file or to anything that outlasts the
    /// client. It replaces what was held under the name; what is stored
    /// under it stays as it is, behind it.
    ///
    /// # Errors
    ///
    /// [`KeystoreError::EntryName`], [`KeystoreError::SecretLength`].
    fn hold(&self, entry: &str, secret: &[u8]) -> Result<(), KeystoreError>;

    /// The secret held under `entry`, or else the one stored under it, or
    /// `None` when there is neither. The copy is wiped when dropped.
    ///
    /// # Errors
    ///
    /// [`KeystoreError::EntryName`], or what the platform reports.
    fn get(&self, entry: &str) -> Result<Option<Zeroizing<Vec<u8>>>, KeystoreError>;

    /// Removes `entry`, held and stored. Removing an entry that does not
    /// exist succeeds.
    ///
    /// # Errors
    ///
    /// [`KeystoreError::EntryName`], or what the platform reports.
    fn remove(&self, entry: &str) -> Result<(), KeystoreError>;
}

/// Checks the name of a keystore entry: 1 to [`MAX_ENTRY_NAME_LEN`] ASCII
/// letters, digits, `-`, `_` and `.`.
///
/// # Errors
///
/// [`KeystoreError::EntryName`].
pub fn check_entry_name(entry: &str) -> Result<(), KeystoreError> {
    let allowed = |byte: u8| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.');
    if (1..=MAX_ENTRY_NAME_LEN).contains(&entry.len()) && entry.bytes().all(allowed) {
        Ok(())
    } else {
        Err(KeystoreError::EntryName)
    }
}

/// Checks the length of a secret: 1 to [`MAX_SECRET_LEN`] bytes.
///
/// # Errors
///
/// [`KeystoreError::SecretLength`].
pub fn check_secret_len(secret: &[u8]) -> Result<(), KeystoreError> {
    if (1..=MAX_SECRET_LEN).contains(&secret.len()) {
        Ok(())
    } else {
        Err(KeystoreError::SecretLength { len: secret.len() })
    }
}

/// The secrets a keystore holds for this run only ([`Keystore::hold`]): a
/// map in the memory of the process, wiped when it is dropped.
///
/// Every implementation of [`Keystore`] has one and looks into it first.
/// `Debug` shows the entry names, never a secret.
#[derive(Default)]
pub struct HeldSecrets {
    entries: Mutex<BTreeMap<String, Zeroizing<Vec<u8>>>>,
}

impl HeldSecrets {
    /// Nothing held.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Holds `secret` under `entry`, replacing what was held there.
    ///
    /// # Errors
    ///
    /// [`KeystoreError::EntryName`], [`KeystoreError::SecretLength`].
    pub fn hold(&self, entry: &str, secret: &[u8]) -> Result<(), KeystoreError> {
        check_entry_name(entry)?;
        check_secret_len(secret)?;
        self.lock()
            .insert(entry.to_owned(), Zeroizing::new(secret.to_vec()));
        Ok(())
    }

    /// The secret held under `entry`.
    #[must_use]
    pub fn get(&self, entry: &str) -> Option<Zeroizing<Vec<u8>>> {
        self.lock().get(entry).cloned()
    }

    /// Lets go of what is held under `entry`.
    pub fn remove(&self, entry: &str) {
        self.lock().remove(entry);
    }

    /// Lets go of everything, as the end of the client does.
    pub fn clear(&self) {
        self.lock().clear();
    }

    /// The names of what is held, sorted.
    #[must_use]
    pub fn names(&self) -> Vec<String> {
        self.lock().keys().cloned().collect()
    }

    /// The map. A thread that panicked while holding the lock cannot have
    /// left the map half changed, so a poisoned lock is still good.
    fn lock(&self) -> MutexGuard<'_, BTreeMap<String, Zeroizing<Vec<u8>>>> {
        self.entries.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl fmt::Debug for HeldSecrets {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("HeldSecrets")
            .field("entries", &self.names())
            .finish()
    }
}

/// A keystore that lives in the process and forgets everything when it is
/// dropped.
///
/// It still tells what was stored from what is held: a test asks it which
/// secrets a real keystore would have kept for the next run
/// ([`MemoryKeystore::entry_names`]), and plays the end of a run with
/// [`MemoryKeystore::forget_held`].
///
/// `Debug` shows the entry names, never a secret.
#[derive(Default)]
pub struct MemoryKeystore {
    entries: Mutex<BTreeMap<String, Zeroizing<Vec<u8>>>>,
    held: HeldSecrets,
}

impl MemoryKeystore {
    /// An empty keystore.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// The names of the stored entries, sorted: what a real keystore
    /// would still have in the next run.
    #[must_use]
    pub fn entry_names(&self) -> Vec<String> {
        self.lock().keys().cloned().collect()
    }

    /// The names of what is held for this run only, sorted.
    #[must_use]
    pub fn held_names(&self) -> Vec<String> {
        self.held.names()
    }

    /// Lets go of everything that is held, as the end of the client does.
    /// What was stored stays.
    pub fn forget_held(&self) {
        self.held.clear();
    }

    /// How many entries are stored.
    #[must_use]
    pub fn len(&self) -> usize {
        self.lock().len()
    }

    /// Whether no entry is stored.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.lock().is_empty()
    }

    /// The map. A thread that panicked while holding the lock cannot have
    /// left the map half changed, so a poisoned lock is still good.
    fn lock(&self) -> MutexGuard<'_, BTreeMap<String, Zeroizing<Vec<u8>>>> {
        self.entries.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl Keystore for MemoryKeystore {
    fn put(&self, entry: &str, secret: &[u8]) -> Result<(), KeystoreError> {
        check_entry_name(entry)?;
        check_secret_len(secret)?;
        self.lock()
            .insert(entry.to_owned(), Zeroizing::new(secret.to_vec()));
        Ok(())
    }

    fn hold(&self, entry: &str, secret: &[u8]) -> Result<(), KeystoreError> {
        self.held.hold(entry, secret)
    }

    fn get(&self, entry: &str) -> Result<Option<Zeroizing<Vec<u8>>>, KeystoreError> {
        check_entry_name(entry)?;
        if let Some(held) = self.held.get(entry) {
            return Ok(Some(held));
        }
        Ok(self.lock().get(entry).cloned())
    }

    fn remove(&self, entry: &str) -> Result<(), KeystoreError> {
        check_entry_name(entry)?;
        self.held.remove(entry);
        self.lock().remove(entry);
        Ok(())
    }
}

impl fmt::Debug for MemoryKeystore {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("MemoryKeystore")
            .field("entries", &self.entry_names())
            .field("held", &self.held_names())
            .finish()
    }
}

/// The operating system's credential store.
///
/// | Platform | Store | State |
/// |---|---|---|
/// | Windows | Credential Manager: a generic credential per entry, named `<service>:<entry>`, kept on this machine (it does not roam with the profile) and encrypted by Windows for the signed-in user | Implemented |
/// | macOS | The login keychain of the signed-in user: a generic password per entry, with the service and the entry as its service and account. It stays on this machine (iCloud does not carry that keychain), and another program is let in only when the user agrees | Implemented |
/// | Android | A file of the application's own preferences, `shared_prefs/keyring-Parties.xml`. It has the name of an entry in the clear and its secret sealed with AES-GCM, under a key that Android's Keystore makes and does not hand out. The key asks for no unlock by the user | Implemented |
/// | iOS | The Keychain: a generic password per entry, with the service and the entry as its service and account, in the application's own access group. It can be read once the user has unlocked the device after a start, also while the screen is locked later, and it stays on this device. The program must be signed with an application identifier | Implemented |
/// | Others | | [`KeystoreError::Unsupported`] |
///
/// What is held ([`Keystore::hold`]) never reaches the credential store: it
/// lives in this value.
///
/// On Android an entry can be read behind a locked screen, which a client
/// that reconnects there needs, as soon as the phone was unlocked once after
/// it started: before that the system keeps the file itself closed. The key
/// does not leave the device, so a copy of the file is of no use on another
/// one: with entries in the file and no key to them, [`OsKeystore::open`]
/// fails. A file the system could not write is not reported: the library
/// drops that answer, and the entry is gone in the next run. When it is the
/// very first write that fails, the next run finds a key without the file's
/// configuration, and every `open` fails until the application's data is
/// cleared.
///
/// `Debug` shows the service name only.
pub struct OsKeystore {
    inner: platform::Inner,
    held: HeldSecrets,
}

impl OsKeystore {
    /// Opens the credential store for entries of `service`. The client
    /// passes [`KEYSTORE_SERVICE`]; a test passes a name of its own so that
    /// it never touches the user's entries.
    ///
    /// # Errors
    ///
    /// [`KeystoreError::EntryName`] if `service` is not a valid name (the
    /// rule of [`check_entry_name`]), [`KeystoreError::Unsupported`] on a
    /// platform without an implementation, or what the platform reports.
    ///
    /// # Panics
    ///
    /// On Android in a process without an activity, such as a program
    /// started through `adb`: the library has no way to Java there.
    pub fn open(service: &str) -> Result<Self, KeystoreError> {
        check_entry_name(service)?;
        Ok(Self {
            inner: platform::Inner::open(service)?,
            held: HeldSecrets::new(),
        })
    }
}

impl Keystore for OsKeystore {
    fn put(&self, entry: &str, secret: &[u8]) -> Result<(), KeystoreError> {
        check_entry_name(entry)?;
        check_secret_len(secret)?;
        self.inner.put(entry, secret)
    }

    fn hold(&self, entry: &str, secret: &[u8]) -> Result<(), KeystoreError> {
        self.held.hold(entry, secret)
    }

    fn get(&self, entry: &str) -> Result<Option<Zeroizing<Vec<u8>>>, KeystoreError> {
        check_entry_name(entry)?;
        if let Some(held) = self.held.get(entry) {
            return Ok(Some(held));
        }
        self.inner.get(entry)
    }

    fn remove(&self, entry: &str) -> Result<(), KeystoreError> {
        check_entry_name(entry)?;
        self.held.remove(entry);
        self.inner.remove(entry)
    }
}

impl fmt::Debug for OsKeystore {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("OsKeystore")
            .field("service", &self.inner.service())
            .finish()
    }
}

#[cfg(any(windows, target_os = "macos", target_os = "ios", target_os = "android"))]
mod platform {
    //! Windows Credential Manager, the login keychain of macOS, the
    //! Keychain of iOS and the sealed file of Android, through the keyring
    //! project.

    #[cfg(any(windows, target_os = "ios"))]
    use std::collections::HashMap;
    use std::sync::Arc;

    #[cfg(target_os = "android")]
    use super::android::{Store, open_store};
    #[cfg(target_os = "macos")]
    use apple_native_keyring_store::keychain::Store;
    #[cfg(target_os = "ios")]
    use apple_native_keyring_store::protected::Store;

    use keyring_core::api::CredentialStoreApi as _;
    use keyring_core::{Entry, Error};
    #[cfg(windows)]
    use windows_native_keyring_store::Store;
    use zeroize::{Zeroize as _, Zeroizing};

    use super::KeystoreError;

    pub(super) struct Inner {
        store: Arc<Store>,
        service: String,
    }

    impl Inner {
        pub(super) fn open(service: &str) -> Result<Self, KeystoreError> {
            #[cfg(not(target_os = "android"))]
            let open_store = Store::new;
            Ok(Self {
                store: open_store().map_err(convert)?,
                service: service.to_owned(),
            })
        }

        pub(super) fn service(&self) -> &str {
            &self.service
        }

        /// The credential of an entry. Nothing is read or written yet.
        #[cfg(any(target_os = "macos", target_os = "android"))]
        fn entry(&self, entry: &str) -> Result<Entry, KeystoreError> {
            self.store
                .build(&self.service, entry, None)
                .map_err(convert)
        }

        /// The credential of an entry. Nothing is read or written yet.
        #[cfg(target_os = "ios")]
        fn entry(&self, entry: &str) -> Result<Entry, KeystoreError> {
            // Every reconnect reads the key again, also behind a locked
            // screen while the user is in a voice room. The default,
            // `when-unlocked`, is for reading while the screen is unlocked
            // only. `this-device-only` keeps the key out of what a backup
            // brings to another device.
            let modifiers =
                HashMap::from([("access-policy", "after-first-unlock-this-device-only")]);
            self.store
                .build(&self.service, entry, Some(&modifiers))
                .map_err(convert)
        }

        /// The credential of an entry. Nothing is read or written yet.
        #[cfg(windows)]
        fn entry(&self, entry: &str) -> Result<Entry, KeystoreError> {
            // The name the credential has in Credential Manager.
            let target = format!("{}:{entry}", self.service);
            // `Local`: the credential stays on this machine. The default,
            // `Enterprise`, would copy it to other machines of a domain
            // with roaming profiles, where the database is not.
            let modifiers = HashMap::from([("target", target.as_str()), ("persistence", "Local")]);
            self.store
                .build(&self.service, entry, Some(&modifiers))
                .map_err(convert)
        }

        pub(super) fn put(&self, entry: &str, secret: &[u8]) -> Result<(), KeystoreError> {
            self.entry(entry)?.set_secret(secret).map_err(convert)
        }

        pub(super) fn get(&self, entry: &str) -> Result<Option<Zeroizing<Vec<u8>>>, KeystoreError> {
            match self.entry(entry)?.get_secret() {
                Ok(secret) => Ok(Some(Zeroizing::new(secret))),
                Err(Error::NoEntry) => Ok(None),
                Err(error) => Err(convert(error)),
            }
        }

        pub(super) fn remove(&self, entry: &str) -> Result<(), KeystoreError> {
            match self.entry(entry)?.delete_credential() {
                Ok(()) | Err(Error::NoEntry) => Ok(()),
                Err(error) => Err(convert(error)),
            }
        }
    }

    /// Turns an error of the keyring library into one of this crate.
    ///
    /// Two of its variants carry the bytes that were read from the store.
    /// They are wiped here and go no further, which is also why the
    /// library's error is never kept as a source or formatted as a whole.
    fn convert(error: Error) -> KeystoreError {
        match error {
            Error::NoStorageAccess(reason) => KeystoreError::NoAccess(reason.to_string()),
            Error::PlatformFailure(reason) => KeystoreError::Platform(reason.to_string()),
            Error::BadEncoding(mut bytes) | Error::BadDataFormat(mut bytes, _) => {
                bytes.zeroize();
                KeystoreError::Unreadable
            }
            Error::TooLong(what, limit) => {
                KeystoreError::Platform(format!("{what} is over the limit of {limit}"))
            }
            Error::Invalid(what, reason) => KeystoreError::Platform(format!("{what} {reason}")),
            Error::NoEntry => KeystoreError::Platform("the entry does not exist".to_owned()),
            Error::Ambiguous(entries) => KeystoreError::Platform(format!(
                "{} credentials have the name of the entry",
                entries.len()
            )),
            Error::BadStoreFormat(reason) | Error::NotSupportedByStore(reason) => {
                KeystoreError::Platform(reason)
            }
            Error::NoDefaultStore => KeystoreError::Unsupported,
            // The library may add variants; none of them is known to carry
            // a secret, and none is formatted here.
            _ => KeystoreError::Platform("unknown failure".to_owned()),
        }
    }

    #[cfg(all(test, target_os = "ios"))]
    mod tests {
        use apple_native_keyring_store::protected::{AccessPolicy, Cred};

        use super::Inner;

        #[test]
        fn an_entry_asks_for_access_after_the_first_unlock_on_this_device_only() {
            let keystore = Inner::open("parties-store-test").expect("the store");
            let entry = keystore.entry("an-entry").expect("the entry");
            let credential: &Cred = entry.as_any().downcast_ref().expect("a protected item");
            assert_eq!(
                credential.access_policy,
                AccessPolicy::AfterFirstUnlockThisDeviceOnly
            );
            assert!(!credential.cloud_synchronize);
            assert_eq!(credential.access_group, None);
        }
    }
}

#[cfg(not(any(windows, target_os = "macos", target_os = "ios", target_os = "android")))]
mod platform {
    //! No credential store yet: the type has no value, so a keystore cannot
    //! be opened and nothing below is ever reached.

    use zeroize::Zeroizing;

    use super::KeystoreError;

    pub(super) enum Inner {}

    impl Inner {
        pub(super) fn open(_service: &str) -> Result<Self, KeystoreError> {
            Err(KeystoreError::Unsupported)
        }

        pub(super) fn service(&self) -> &str {
            match *self {}
        }

        pub(super) fn put(&self, _entry: &str, _secret: &[u8]) -> Result<(), KeystoreError> {
            match *self {}
        }

        pub(super) fn get(
            &self,
            _entry: &str,
        ) -> Result<Option<Zeroizing<Vec<u8>>>, KeystoreError> {
            match *self {}
        }

        pub(super) fn remove(&self, _entry: &str) -> Result<(), KeystoreError> {
            match *self {}
        }
    }
}
