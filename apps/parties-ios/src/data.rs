//! The directory of the client's data, below the one iOS names for what an
//! application keeps and the user does not see.

use std::io;
use std::path::{Path, PathBuf};

/// Its name, as on macOS.
const NAME: &str = "Parties";

/// The directory below `support`, made if it is missing.
///
/// # Errors
///
/// It cannot be made.
pub fn directory(support: &Path) -> io::Result<PathBuf> {
    let directory = support.join(NAME);
    std::fs::create_dir_all(&directory)?;
    Ok(directory)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_directory_is_made_once_and_keeps_what_is_in_it() {
        let phone = tempfile::tempdir().expect("a directory");
        // A new phone has not even the one above it.
        let support = phone.path().join("Application Support");
        let first = directory(&support).expect("it is made");
        assert_eq!(first, support.join("Parties"));
        std::fs::write(first.join("kept"), "x").expect("it takes a file");
        let second = directory(&support).expect("it is there");
        assert!(second.join("kept").is_file());
    }

    #[test]
    fn a_file_in_its_place_is_an_error() {
        let phone = tempfile::tempdir().expect("a directory");
        std::fs::write(phone.path().join("Parties"), "x").expect("it takes a file");
        assert!(directory(phone.path()).is_err());
    }
}
