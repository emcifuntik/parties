//! A keystore in a folder, for a trial run (`--keystore file`).
//!
//! **It is not a place for a real identity.** Each entry is a file that
//! holds the secret as it is: whoever can read the folder has the key.
//! What it is for: starting the client next to a debugger, or on a side
//! monitor, without writing to the credential store of the operating
//! system. The command line refuses it in release builds
//! ([`crate::cli::allow_keystore`]) and without `--data-dir`.
//!
//! It keeps the contract of every [`Keystore`]: the same entry names, the
//! same lengths ([`check_entry_name`], [`check_secret_len`]), and what is
//! held for one run ([`Keystore::hold`]: the key of a hardware key) is
//! never written to the folder.

use std::io::{self, Read as _, Write as _};
use std::path::{Path, PathBuf};

use parties_store::keystore::{check_entry_name, check_secret_len};
use parties_store::limits::MAX_SECRET_LEN;
use parties_store::{HeldSecrets, Keystore, KeystoreError};
use zeroize::Zeroizing;

/// What follows the name of an entry in the name of its file.
const EXTENSION: &str = "secret";

/// A keystore whose entries are files of one folder, unencrypted.
#[derive(Debug)]
pub struct FileKeystore {
    dir: PathBuf,
    /// What is held for this run only: in memory, never in the folder.
    held: HeldSecrets,
}

impl FileKeystore {
    /// Opens the keystore in `dir`, making the folder.
    ///
    /// # Errors
    ///
    /// [`KeystoreError::NoAccess`] when the folder cannot be made.
    pub fn open(dir: &Path) -> Result<Self, KeystoreError> {
        std::fs::create_dir_all(dir).map_err(|error| KeystoreError::NoAccess(error.to_string()))?;
        Ok(Self {
            dir: dir.to_owned(),
            held: HeldSecrets::new(),
        })
    }

    /// The file of an entry. Entry names hold only letters, digits, `-`,
    /// `_` and `.`, so a name is never a path.
    fn file(&self, entry: &str) -> PathBuf {
        self.dir.join(format!("{entry}.{EXTENSION}"))
    }
}

fn platform(error: &io::Error) -> KeystoreError {
    KeystoreError::Platform(error.to_string())
}

impl Keystore for FileKeystore {
    fn put(&self, entry: &str, secret: &[u8]) -> Result<(), KeystoreError> {
        check_entry_name(entry)?;
        check_secret_len(secret)?;
        // Written beside the entry and moved over it, so that an entry is
        // never half of a secret.
        let target = self.file(entry);
        let partial = self.dir.join(format!("{entry}.{EXTENSION}.new"));
        let written = (|| {
            let mut file = std::fs::File::create(&partial)?;
            file.write_all(secret)?;
            file.sync_all()?;
            drop(file);
            std::fs::rename(&partial, &target)
        })();
        if written.is_err() {
            let _ = std::fs::remove_file(&partial);
        }
        written.map_err(|error| platform(&error))
    }

    fn hold(&self, entry: &str, secret: &[u8]) -> Result<(), KeystoreError> {
        self.held.hold(entry, secret)
    }

    fn get(&self, entry: &str) -> Result<Option<Zeroizing<Vec<u8>>>, KeystoreError> {
        check_entry_name(entry)?;
        if let Some(held) = self.held.get(entry) {
            return Ok(Some(held));
        }
        let file = match std::fs::File::open(self.file(entry)) {
            Ok(file) => file,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(platform(&error)),
        };
        // One byte more than fits tells a file that is too long from one
        // that is full.
        let mut secret = Zeroizing::new(Vec::with_capacity(MAX_SECRET_LEN + 1));
        file.take(MAX_SECRET_LEN as u64 + 1)
            .read_to_end(&mut secret)
            .map_err(|error| platform(&error))?;
        if secret.is_empty() || secret.len() > MAX_SECRET_LEN {
            return Err(KeystoreError::Unreadable);
        }
        Ok(Some(secret))
    }

    fn remove(&self, entry: &str) -> Result<(), KeystoreError> {
        check_entry_name(entry)?;
        self.held.remove(entry);
        match std::fs::remove_file(self.file(entry)) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(platform(&error)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_entry_is_kept_replaced_and_removed() {
        let temp = tempfile::tempdir().expect("a directory");
        let keystore = FileKeystore::open(&temp.path().join("keys")).expect("opened");
        assert_eq!(keystore.get("identity.one").expect("readable"), None);
        keystore.put("identity.one", b"first").expect("stored");
        keystore.put("identity.one", b"second").expect("replaced");
        assert_eq!(
            keystore
                .get("identity.one")
                .expect("readable")
                .expect("an entry")
                .as_slice(),
            b"second"
        );
        // Another keystore over the same folder: the next run.
        let again = FileKeystore::open(&temp.path().join("keys")).expect("opened");
        assert!(again.get("identity.one").expect("readable").is_some());
        again.remove("identity.one").expect("removed");
        again
            .remove("identity.one")
            .expect("removing twice is fine");
        assert_eq!(keystore.get("identity.one").expect("readable"), None);
        // Nothing but the folder is left.
        assert_eq!(
            std::fs::read_dir(temp.path().join("keys"))
                .expect("the folder")
                .count(),
            0
        );
    }

    /// The key of a hardware key: there for this run, in no file, and gone
    /// in the next.
    #[test]
    fn what_is_held_never_reaches_the_folder() {
        let temp = tempfile::tempdir().expect("a directory");
        let keystore = FileKeystore::open(temp.path()).expect("opened");
        keystore
            .hold("identity.held", b"for this run")
            .expect("held");
        assert_eq!(
            keystore
                .get("identity.held")
                .expect("readable")
                .expect("held")
                .as_slice(),
            b"for this run"
        );
        assert_eq!(
            std::fs::read_dir(temp.path()).expect("the folder").count(),
            0
        );
        // The next run has nothing of it.
        let again = FileKeystore::open(temp.path()).expect("opened");
        assert_eq!(again.get("identity.held").expect("readable"), None);
        keystore.remove("identity.held").expect("removed");
        assert_eq!(keystore.get("identity.held").expect("readable"), None);
    }

    #[test]
    fn it_takes_what_every_keystore_takes() {
        let temp = tempfile::tempdir().expect("a directory");
        let keystore = FileKeystore::open(temp.path()).expect("opened");
        for name in ["", "../escape", "a/b", "a\\b", "with space", "c:evil"] {
            assert_eq!(
                keystore.put(name, b"x"),
                Err(KeystoreError::EntryName),
                "{name:?}"
            );
            assert_eq!(keystore.get(name), Err(KeystoreError::EntryName));
            assert_eq!(keystore.remove(name), Err(KeystoreError::EntryName));
        }
        assert_eq!(
            keystore.put("empty", b""),
            Err(KeystoreError::SecretLength { len: 0 })
        );
        let long = vec![7_u8; MAX_SECRET_LEN + 1];
        assert!(matches!(
            keystore.put("long", &long),
            Err(KeystoreError::SecretLength { .. })
        ));
        let full = vec![7_u8; MAX_SECRET_LEN];
        keystore.put("full", &full).expect("a full entry fits");
        assert_eq!(
            keystore
                .get("full")
                .expect("readable")
                .expect("an entry")
                .len(),
            MAX_SECRET_LEN
        );
    }

    #[test]
    fn a_file_that_is_no_entry_is_refused() {
        let temp = tempfile::tempdir().expect("a directory");
        let keystore = FileKeystore::open(temp.path()).expect("opened");
        std::fs::write(temp.path().join("empty.secret"), b"").expect("written");
        assert_eq!(keystore.get("empty"), Err(KeystoreError::Unreadable));
        std::fs::write(
            temp.path().join("huge.secret"),
            vec![1_u8; MAX_SECRET_LEN + 10],
        )
        .expect("written");
        assert_eq!(keystore.get("huge"), Err(KeystoreError::Unreadable));
    }
}
