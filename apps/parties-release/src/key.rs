//! The release key: made once, by whoever answers for the releases. A copy
//! stays offline, and the release workflow on GitHub has it as a secret.
//!
//! The file is the key. Whoever has it can give every client an update,
//! so it is written where it was asked for and nowhere else, it is never
//! printed, and it is refused inside a source tree, from where a commit
//! would publish it.

use std::fs::OpenOptions;
use std::io::Write as _;
use std::path::Path;

use parties_update::{ReleaseKey, ReleaseSecret};
use zeroize::Zeroizing;

use crate::{ReleaseError, file};

/// Makes a new release key, writes it into the new file `path`, and
/// returns its public half.
///
/// # Errors
///
/// A [`ReleaseError`] when the file exists, lies inside a Git work tree,
/// or cannot be written.
pub fn generate(path: &Path) -> Result<ReleaseKey, ReleaseError> {
    let whole = std::path::absolute(path).map_err(file(path))?;
    // The way the file system sees it: a link into a work tree is inside.
    let folder = whole
        .parent()
        .unwrap_or(&whole)
        .canonicalize()
        .map_err(file(path))?;
    if folder.ancestors().any(|dir| dir.join(".git").exists()) {
        return Err(ReleaseError::refused(format!(
            "{} is inside a Git work tree: a release key must never be committed. \
             Keep it on an offline medium",
            path.display()
        )));
    }
    let secret = ReleaseSecret::generate()
        .map_err(|error| ReleaseError::refused(format!("no random numbers: {error}")))?;
    let mut options = OpenOptions::new();
    // An existing key is never replaced: with it, the clients that trust
    // it would be lost.
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.mode(0o600);
    }
    let mut out = options.open(&whole).map_err(file(path))?;
    out.write_all(secret.to_file().as_bytes())
        .and_then(|()| out.sync_all())
        .map_err(file(path))?;
    Ok(secret.public())
}

/// Stands for the standard input in the place of the file of the key: the
/// release workflow has the key as a secret, and this way no file holds it.
const STANDARD_INPUT: &str = "-";

/// Reads the release key from its file, or from the standard input for `-`.
///
/// # Errors
///
/// A [`ReleaseError`] when the file cannot be read or holds no key. It
/// says nothing of what the file holds.
pub fn read(path: &Path) -> Result<ReleaseSecret, ReleaseError> {
    let text = if path == Path::new(STANDARD_INPUT) {
        std::io::read_to_string(std::io::stdin())
    } else {
        std::fs::read_to_string(path)
    };
    let text = Zeroizing::new(text.map_err(file(path))?);
    ReleaseSecret::from_file(&text)
        .ok_or_else(|| ReleaseError::refused(format!("{} holds no release key", path.display())))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_key_is_written_once_and_read_back() {
        let temp = tempfile::tempdir().expect("a directory");
        let path = temp.path().join("release.key");
        let public = generate(&path).expect("a key");
        assert_eq!(read(&path).expect("read").public(), public);
        let before = std::fs::read(&path).expect("read");
        assert!(generate(&path).is_err(), "it is not replaced");
        assert_eq!(std::fs::read(&path).expect("read"), before);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mode = std::fs::metadata(&path)
                .expect("known")
                .permissions()
                .mode();
            assert_eq!(mode & 0o077, 0, "for the user alone");
        }
    }

    #[test]
    fn a_source_tree_gets_no_key() {
        let temp = tempfile::tempdir().expect("a directory");
        // In a worktree `.git` is a file.
        std::fs::write(temp.path().join(".git"), "gitdir: elsewhere").expect("written");
        let inside = temp.path().join("deep");
        std::fs::create_dir(&inside).expect("made");
        let path = inside.join("release.key");
        let error = generate(&path).expect_err("refused").to_string();
        assert!(error.contains("Git work tree"), "{error}");
        assert!(!path.exists());
    }

    #[test]
    fn a_file_that_is_no_key_is_not_repeated() {
        let temp = tempfile::tempdir().expect("a directory");
        let path = temp.path().join("release.key");
        std::fs::write(&path, "PARTIES-RELEASE-KEY 1\nnearly a key\n").expect("written");
        let error = read(&path).expect_err("no key").to_string();
        assert!(!error.contains("nearly"), "{error}");
    }
}
