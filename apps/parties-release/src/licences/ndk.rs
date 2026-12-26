//! What the package for Android has from the NDK.
//!
//! Its compiler links parts of itself into every library: libc++, libc++abi,
//! libunwind and the routines of compiler-rt, and the start-up code of the C
//! library. `libc++_shared.so`, which is packed as it is, has the first four
//! too. The NDK says whose they are in two files, `NOTICE` of the compiler
//! and `NOTICE` of its sysroot. Both are taken whole: neither says which of
//! its parts belongs to which file, and the first does not name libunwind.

use std::fs;
use std::path::{Path, PathBuf};

use super::collect::{Kind, Part, read_text};
use crate::{ReleaseError, file};

/// What of the NDK in the folder `ndk` is in the package.
///
/// # Errors
///
/// A [`ReleaseError`] when it is no NDK, or one of another form.
pub fn parts(ndk: &Path) -> Result<Vec<Part>, ReleaseError> {
    let refused = |what: &str| ReleaseError::refused(format!("{}: {what}", ndk.display()));
    let version = read_text(&ndk.join("source.properties"))?
        .lines()
        .find_map(|line| line.strip_prefix("Pkg.Revision = "))
        .map(str::to_owned)
        .ok_or_else(|| refused("source.properties names no revision"))?;
    let compiler = compiler(ndk)?;
    let of_llvm = read_text(&compiler.join("NOTICE"))?;
    if !of_llvm.contains("The libc++ library") {
        return Err(refused(
            "the NOTICE of the compiler does not speak of libc++",
        ));
    }
    let part = |name: &str, licence: &str, url: &str, text| Part {
        kind: Kind::Beside { purl: None },
        name: name.to_owned(),
        version: Some(version.clone()),
        licence: licence.to_owned(),
        authors: Vec::new(),
        url: Some(url.to_owned()),
        texts: vec![text],
    };
    Ok(vec![
        part(
            "Android NDK: libc++, libc++abi, libunwind and compiler-rt",
            "Apache-2.0 WITH LLVM-exception",
            "https://android.googlesource.com/toolchain/llvm-project",
            of_llvm,
        ),
        part(
            "Android NDK: start-up code and headers of the C library",
            "LicenseRef-Android-NDK-sysroot",
            "https://android.googlesource.com/platform/bionic",
            read_text(&compiler.join("sysroot").join("NOTICE"))?,
        ),
    ])
}

/// The folder of the compiler: the only one, named after the computer the NDK
/// runs on.
fn compiler(ndk: &Path) -> Result<PathBuf, ReleaseError> {
    let folder = ndk.join("toolchains/llvm/prebuilt");
    let mut entries = fs::read_dir(&folder).map_err(file(&folder))?;
    match (entries.next(), entries.next()) {
        (Some(only), None) => Ok(only.map_err(file(&folder))?.path()),
        _ => Err(ReleaseError::refused(format!(
            "{}: not one compiler",
            folder.display()
        ))),
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;

    /// A folder with the files of an NDK that are read here.
    pub fn an_ndk(of_the_compiler: &str) -> tempfile::TempDir {
        let temp = tempfile::tempdir().expect("a directory");
        let compiler = temp.path().join("toolchains/llvm/prebuilt/here");
        fs::create_dir_all(compiler.join("sysroot")).expect("made");
        for (path, text) in [
            (
                temp.path().join("source.properties"),
                "Pkg.Desc = Android NDK\nPkg.Revision = 30.0.1\n",
            ),
            (compiler.join("NOTICE"), of_the_compiler),
            (compiler.join("sysroot/NOTICE"), "of bionic\r\n"),
        ] {
            fs::write(path, text).expect("written");
        }
        temp
    }

    #[test]
    fn both_notices_are_taken_whole() {
        let ndk = an_ndk("before\nThe libc++ library is\nafter\n");
        let parts = parts(ndk.path()).expect("read");
        let texts: Vec<_> = parts.iter().flat_map(|part| &part.texts).collect();
        assert_eq!(texts, ["before\nThe libc++ library is\nafter", "of bionic"]);
        assert!(
            parts
                .iter()
                .all(|part| part.version.as_deref() == Some("30.0.1"))
        );
    }

    #[test]
    fn an_ndk_of_another_form_is_refused() {
        assert!(parts(an_ndk("of something else").path()).is_err());
        let two = an_ndk("The libc++ library");
        fs::create_dir(two.path().join("toolchains/llvm/prebuilt/there")).expect("made");
        assert!(parts(two.path()).is_err());
        assert!(parts(&two.path().join("nothing")).is_err());
    }
}
