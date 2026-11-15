//! The key file of an identity.
//!
//! `--identity FILE` names a file that holds one identity key, in one of
//! three forms:
//!
//! | Form | What it is |
//! |---|---|
//! | 32 bytes | The Ed25519 seed, as the server keeps its own key in `identity.key` |
//! | 64 hex digits | The same seed as text: what `identity new` writes, and the "private key" the 1.x client exports |
//! | Twelve or twenty-four words | A recovery phrase of Parties 2.0: the identity of a desktop client |
//!
//! The file is a secret. On Unix it must not be readable or writable by
//! anyone but its owner, as SSH demands of a private key; a file that is,
//! is refused. On Windows the access-control list of a file that is read
//! is not inspected: keep it inside the user's profile. A file that
//! `identity new` writes is restricted on both: see [`write_new_key`].
//! Nothing of the file is ever printed, and an error names the file and
//! what is wrong, never its content.

use std::fs;
use std::io::{Read as _, Write as _};
use std::path::Path;

use parties_identity::{PhraseV2, PublicKey, SigningKey, Zeroizing};

use crate::private_file;

/// The longest key file that is read: a phrase of twenty-four words is far
/// shorter.
pub const MAX_KEY_FILE_LEN: usize = 1024;

/// Reads the identity key out of the content of a key file.
///
/// # Errors
///
/// A sentence for the user. It never quotes the content.
pub fn parse_key(content: &[u8]) -> Result<SigningKey, &'static str> {
    const NOT_A_KEY: &str =
        "not an identity key file: it holds neither 32 bytes, 64 hex digits nor a recovery phrase";
    if let Ok(seed) = <&[u8; 32]>::try_from(content) {
        return Ok(SigningKey::from_seed(seed));
    }
    let text = core::str::from_utf8(content).map_err(|_| NOT_A_KEY)?;
    let text = text.trim();
    if let Ok(key) = SigningKey::from_seed_hex(text) {
        return Ok(key);
    }
    PhraseV2::parse(text)
        .map(|phrase| phrase.signing_key())
        .map_err(|_| NOT_A_KEY)
}

/// Reads at most [`MAX_KEY_FILE_LEN`] bytes of a file that holds a secret.
/// The buffer is wiped when dropped.
fn read_secret_file(path: &Path) -> Result<Zeroizing<Vec<u8>>, String> {
    let failed = |error: std::io::Error| format!("{}: {error}", path.display());
    let file = fs::File::open(path).map_err(failed)?;
    check_private(path, &file)?;
    // The buffer has its final size from the start, so no copy of the
    // secret is left behind by a reallocation.
    let mut content = Zeroizing::new(Vec::with_capacity(MAX_KEY_FILE_LEN + 1));
    file.take(u64::try_from(MAX_KEY_FILE_LEN + 1).unwrap_or(u64::MAX))
        .read_to_end(&mut content)
        .map_err(failed)?;
    if content.len() > MAX_KEY_FILE_LEN {
        return Err(format!(
            "{}: too long for an identity key file",
            path.display()
        ));
    }
    Ok(content)
}

/// Refuses a key file that others can read or write.
#[cfg(unix)]
fn check_private(path: &Path, file: &fs::File) -> Result<(), String> {
    use std::os::unix::fs::PermissionsExt as _;

    let metadata = file
        .metadata()
        .map_err(|error| format!("{}: {error}", path.display()))?;
    let mode = metadata.permissions().mode() & 0o777;
    if mode & 0o077 != 0 {
        return Err(format!(
            "{}: the key file can be read or written by others (mode {mode:03o}); make it yours alone with `chmod 600`",
            path.display()
        ));
    }
    Ok(())
}

/// Windows protects a file by its access-control list, which is not
/// inspected here.
#[cfg(not(unix))]
const fn check_private(_: &Path, _: &fs::File) -> Result<(), String> {
    Ok(())
}

/// Reads the identity key of a key file.
///
/// # Errors
///
/// A sentence for the user that names the file.
pub fn read_key_file(path: &Path) -> Result<SigningKey, String> {
    let content = read_secret_file(path)?;
    parse_key(&content).map_err(|error| format!("{}: {error}", path.display()))
}

/// Makes a new identity key and writes it to a new file, as 64 hex digits
/// and a line end, readable by its owner only: mode `0600` on Unix, and on
/// Windows the access list the server gives its own key file (this
/// account, `SYSTEM` and `Administrators`, nothing inherited), from the
/// same code ([`crate::private_file`]). An existing file is not replaced.
/// When the file cannot be restricted, no key is written and no file is
/// left.
///
/// # Errors
///
/// A sentence for the user that names the file.
pub fn write_new_key(path: &Path) -> Result<PublicKey, String> {
    let failed = |error: std::io::Error| format!("{}: {error}", path.display());
    let key = SigningKey::generate();
    let mut text = Zeroizing::new(String::with_capacity(65));
    text.push_str(&key.to_seed_hex());
    text.push('\n');

    // Private before a byte of the key is written, and not written at all
    // when it cannot be made private.
    let mut file = private_file::create(path).map_err(|error| match error {
        private_file::CreateError::Io(error) => failed(error),
        restrict @ private_file::CreateError::Restrict(_) => {
            format!("{}: {restrict}", path.display())
        }
    })?;
    let written = file
        .write_all(text.as_bytes())
        .and_then(|()| file.sync_all());
    if let Err(error) = written {
        // Half a key is of no use to anyone.
        drop(file);
        let _ = fs::remove_file(path);
        return Err(failed(error));
    }
    Ok(key.public_key())
}

#[cfg(test)]
mod tests {
    use super::*;

    const SEED: [u8; 32] = [7; 32];

    fn expected() -> PublicKey {
        SigningKey::from_seed(&SEED).public_key()
    }

    #[test]
    fn the_three_forms_are_read() {
        assert_eq!(
            parse_key(&SEED).map(|key| key.public_key()).ok(),
            Some(expected())
        );
        let hex = "07".repeat(32);
        for text in [
            hex.clone(),
            format!("{hex}\n"),
            format!("  {}\r\n", hex.to_uppercase()),
        ] {
            assert_eq!(
                parse_key(text.as_bytes()).map(|key| key.public_key()).ok(),
                Some(expected())
            );
        }
        let phrase = PhraseV2::from_entropy(&[0x5a; 16]).expect("a phrase");
        let words = format!("{}\n", phrase.expose().as_str());
        assert_eq!(
            parse_key(words.as_bytes()).map(|key| key.public_key()).ok(),
            Some(phrase.signing_key().public_key())
        );
    }

    #[test]
    fn anything_else_is_refused_without_quoting_it() {
        let cases: [&[u8]; 6] = [
            b"",
            b"hunter2",
            &[7; 31],
            &[7; 33],
            &[0xff; 64],
            b"abandon abandon abandon",
        ];
        for content in cases {
            let error = parse_key(content).err().expect("refused");
            assert!(!error.contains("hunter2") && !error.contains("abandon"));
        }
        let almost = "07".repeat(31) + "0g";
        assert!(parse_key(almost.as_bytes()).is_err());
    }

    struct TempDir(std::path::PathBuf);

    impl TempDir {
        fn new(name: &str) -> Self {
            let path = std::env::temp_dir()
                .join(format!("partiesctl-identity-{name}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&path);
            fs::create_dir_all(&path).expect("a temporary directory");
            Self(path)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn a_new_key_is_written_once_and_read_back() {
        let dir = TempDir::new("new");
        let path = dir.0.join("admin.key");
        let public = write_new_key(&path).expect("written");
        let content = fs::read_to_string(&path).expect("readable");
        assert_eq!(content.len(), 65);
        assert!(content.ends_with('\n'));
        assert_eq!(
            read_key_file(&path).map(|key| key.public_key()).ok(),
            Some(public)
        );
        // An existing file is not replaced.
        let again = write_new_key(&path).expect_err("refused");
        assert!(again.contains("admin.key"));
        assert_eq!(fs::read_to_string(&path).expect("readable"), content);
        // Two keys are two keys.
        let other = write_new_key(&dir.0.join("other.key")).expect("written");
        assert_ne!(other, public);
    }

    #[cfg(windows)]
    #[test]
    fn a_new_key_file_has_the_access_list_of_the_servers_key_file() {
        let dir = TempDir::new("acl");
        let path = dir.0.join("admin.key");
        write_new_key(&path).expect("written");
        let list = private_file::windows_acl::show(&path).expect("icacls runs");
        // "(I)" marks an inherited entry; none is left.
        assert!(!list.contains("(I)"), "{list}");
        for broad in ["Everyone", "BUILTIN\\Users", "Authenticated Users"] {
            assert!(!list.contains(broad), "{broad} in {list}");
        }
        // The account that made the file still reads it.
        assert!(read_key_file(&path).is_ok());
    }

    #[test]
    fn a_key_that_cannot_be_written_leaves_no_file() {
        let dir = TempDir::new("nowhere");
        let path = dir.0.join("missing").join("admin.key");
        let error = write_new_key(&path).expect_err("refused");
        assert!(error.contains("admin.key"), "{error}");
        assert!(!path.exists());
    }

    #[test]
    fn errors_name_the_file_and_not_its_content() {
        let dir = TempDir::new("errors");
        let missing = dir.0.join("missing.key");
        assert!(
            read_key_file(&missing)
                .err()
                .expect("refused")
                .contains("missing.key")
        );
        let bad = dir.0.join("bad.key");
        fs::write(&bad, "hunter2 is not a key").expect("written");
        make_private(&bad);
        let error = read_key_file(&bad).err().expect("refused");
        assert!(error.contains("bad.key") && !error.contains("hunter2"));
        let long = dir.0.join("long.key");
        fs::write(&long, vec![b'a'; MAX_KEY_FILE_LEN + 1]).expect("written");
        make_private(&long);
        assert!(
            read_key_file(&long)
                .err()
                .expect("refused")
                .contains("too long")
        );
    }

    #[cfg(unix)]
    fn make_private(path: &Path) {
        use std::os::unix::fs::PermissionsExt as _;
        fs::set_permissions(path, fs::Permissions::from_mode(0o600)).expect("chmod");
    }

    #[cfg(not(unix))]
    fn make_private(_: &Path) {}

    #[cfg(unix)]
    #[test]
    fn a_key_file_others_can_read_is_refused() {
        use std::os::unix::fs::PermissionsExt as _;

        let dir = TempDir::new("mode");
        let path = dir.0.join("admin.key");
        write_new_key(&path).expect("written");
        let mode = fs::metadata(&path).expect("metadata").permissions().mode() & 0o777;
        assert_eq!(mode, 0o600, "a new key file is its owner's alone");
        for open in [0o640, 0o604, 0o660, 0o644] {
            fs::set_permissions(&path, fs::Permissions::from_mode(open)).expect("chmod");
            let error = read_key_file(&path).err().expect("refused");
            assert!(error.contains("chmod 600"), "{open:o}: {error}");
        }
        fs::set_permissions(&path, fs::Permissions::from_mode(0o400)).expect("chmod");
        assert!(read_key_file(&path).is_ok());
    }
}
