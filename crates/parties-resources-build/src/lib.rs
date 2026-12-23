//! What Windows shows about an executable: its name, its version, its
//! copyright and its icon.
//!
//! The build script of a program calls [`embed`]. It writes a compiled
//! resource file (`.res`) into the build directory and hands it to the
//! linker, which takes such files as they are: no resource compiler is
//! needed. The version is the one of the crate, and the copyright the line
//! of the `LICENSE` file of the repository.
//!
//! For another system than Windows there is nothing to do, and nothing is
//! read.
//!
//! A test of the program reads the executable back with [`Resources`].

use std::path::{Path, PathBuf};
use std::{env, fs};

mod read;
mod version;

pub use read::Resources;

/// The product the programs belong to.
pub const PRODUCT: &str = "Parties";

/// The kinds of resource used here, by the numbers of Windows.
const ICON: u16 = 3;
const ICON_GROUP: u16 = 14;
const VERSION: u16 = 16;
/// The number of the version resource and of the icon.
const ONLY: u16 = 1;
/// The languages of a resource: English (United States), and none.
const ENGLISH: u16 = 0x0409;
const NEUTRAL: u16 = 0;

/// What an executable says about itself.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Program<'a> {
    /// The name of its file: `parties.exe`.
    pub file: &'a str,
    /// What it is. The task manager and the volume mixer show this as the
    /// name of the program.
    pub description: &'a str,
    /// The file of its icon, from the folder of the crate.
    pub icon: Option<&'a str>,
}

/// Puts the resources of `program` into the executables of the crate whose
/// build script this is.
///
/// # Panics
///
/// When a file cannot be read or is not what it should be: that ends the
/// build.
pub fn embed(program: &Program<'_>) {
    println!("cargo:rerun-if-changed=build.rs");
    let variable = |name: &str| env::var(name).unwrap_or_default();
    if variable("CARGO_CFG_TARGET_OS") != "windows" || variable("CARGO_CFG_TARGET_ENV") != "msvc" {
        return;
    }
    let folder = PathBuf::from(variable("CARGO_MANIFEST_DIR"));
    let licence = folder.join("..").join("..").join("LICENSE");
    println!("cargo:rerun-if-changed={}", licence.display());
    let licence = fs::read_to_string(&licence).expect("LICENSE of the repository can be read");
    let copyright = copyright(&licence).expect("LICENSE has a line with the copyright");
    let icon = program.icon.map(|path| {
        let path = folder.join(path);
        println!("cargo:rerun-if-changed={}", path.display());
        fs::read(&path).expect("the icon can be read")
    });
    let file = resource_file(
        program,
        &variable("CARGO_PKG_VERSION"),
        copyright,
        icon.as_deref(),
    )
    .expect("the version is one, and the icon is an .ico file");
    let out = Path::new(&variable("OUT_DIR")).join("program.res");
    fs::write(&out, file).expect("the build directory is writable");
    println!("cargo:rustc-link-arg-bins={}", out.display());
}

/// Whether an executable can carry `version`: Windows has 16 bits for each of
/// its three numbers.
#[must_use]
pub fn takes_version(version: &str) -> bool {
    version::Numbers::parse(version).is_some()
}

/// The line of a licence file that says whose it is.
#[must_use]
pub fn copyright(licence: &str) -> Option<&str> {
    licence
        .lines()
        .map(str::trim)
        .find(|line| line.starts_with("Copyright"))
}

/// A `.res` file. `None` when the version is none, or the icon no `.ico`.
fn resource_file(
    program: &Program<'_>,
    version: &str,
    copyright: &str,
    icon: Option<&[u8]>,
) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    // Every such file begins with an empty resource.
    put(&mut out, 0, 0, NEUTRAL, &[]);
    let numbers = version::Numbers::parse(version)?;
    let info = version::write(program, version, numbers, copyright);
    put(&mut out, VERSION, ONLY, ENGLISH, &info);
    if let Some(icon) = icon {
        let (group, pictures) = split_icon(icon)?;
        for (number, picture) in (ONLY..).zip(pictures) {
            put(&mut out, ICON, number, NEUTRAL, picture);
        }
        put(&mut out, ICON_GROUP, ONLY, NEUTRAL, &group);
    }
    Some(out)
}

/// Puts a resource to a `.res` file: a header of 32 bytes, the data, and
/// nothing up to the next multiple of four.
fn put(out: &mut Vec<u8>, kind: u16, number: u16, language: u16, data: &[u8]) {
    /// Says that a number follows, and not a name.
    const NUMBER: u16 = 0xffff;
    let length = u32::try_from(data.len()).expect("a resource is small");
    out.extend(length.to_le_bytes());
    out.extend(32_u32.to_le_bytes());
    for half in [NUMBER, kind, NUMBER, number] {
        out.extend(half.to_le_bytes());
    }
    // The version of the data, and the memory flags of 16-bit Windows.
    out.extend(0_u32.to_le_bytes());
    out.extend(0_u16.to_le_bytes());
    out.extend(language.to_le_bytes());
    // The version of the resource, and its characteristics.
    out.extend([0; 8]);
    out.extend(data);
    out.resize(out.len().next_multiple_of(4), 0);
}

/// Takes an `.ico` file apart: the directory as a resource has it, which
/// names each picture by its number, and the pictures.
fn split_icon(file: &[u8]) -> Option<(Vec<u8>, Vec<&[u8]>)> {
    let (head, rest) = file.split_at_checked(6)?;
    let count = u16::from_le_bytes([head[4], head[5]]);
    if head[..4] != [0, 0, 1, 0] || count == 0 {
        return None;
    }
    let mut group = head.to_vec();
    let mut pictures = Vec::new();
    for (number, entry) in (ONLY..=count).zip(rest.chunks_exact(16)) {
        let long = |at: usize| {
            let bytes = entry[at..at + 4].try_into().ok()?;
            usize::try_from(u32::from_le_bytes(bytes)).ok()
        };
        let (length, start) = (long(8)?, long(12)?);
        pictures.push(file.get(start..start.checked_add(length)?)?);
        group.extend(&entry[..12]);
        group.extend(number.to_le_bytes());
    }
    (pictures.len() == usize::from(count)).then_some((group, pictures))
}

#[cfg(test)]
mod tests {
    use super::*;

    const PROGRAM: Program<'_> = Program {
        file: "one.exe",
        description: "One program",
        icon: None,
    };

    /// An `.ico` file with these pictures.
    fn icon(pictures: &[&[u8]]) -> Vec<u8> {
        let mut file = vec![0, 0, 1, 0, u8::try_from(pictures.len()).expect("few"), 0];
        let mut start = 6 + 16 * pictures.len();
        for picture in pictures {
            file.extend([16, 16, 0, 0, 1, 0, 32, 0]);
            for number in [picture.len(), start] {
                file.extend(u32::try_from(number).expect("small").to_le_bytes());
            }
            start += picture.len();
        }
        file.extend(pictures.concat());
        file
    }

    #[test]
    fn a_resource_file_is_made_of_whole_fours() {
        let two = icon(&[b"first", b"second picture"]);
        let file = resource_file(&PROGRAM, "1.2.3", "Copyright", Some(&two)).expect("made");
        let mut kinds = Vec::new();
        let mut rest = file.as_slice();
        while !rest.is_empty() {
            let length = u32::from_le_bytes(rest[..4].try_into().expect("four"));
            assert_eq!(rest[4..8], [32, 0, 0, 0]);
            kinds.push((
                u16::from_le_bytes([rest[10], rest[11]]),
                u16::from_le_bytes([rest[14], rest[15]]),
                length,
            ));
            rest = &rest[(32 + length as usize).next_multiple_of(4)..];
        }
        assert_eq!(kinds[0], (0, 0, 0));
        assert_eq!((kinds[1].0, kinds[1].1), (VERSION, ONLY));
        assert_eq!(
            kinds[2..],
            [(ICON, 1, 5), (ICON, 2, 14), (ICON_GROUP, 1, 34)]
        );
    }

    #[test]
    fn an_icon_that_is_none_is_refused() {
        let good = icon(&[b"picture"]);
        let (group, pictures) = split_icon(&good).expect("an icon");
        assert_eq!(pictures, [b"picture"]);
        assert_eq!(group.len(), 6 + 14);
        assert_eq!(split_icon(&good[..good.len() - 1]), None, "cut off");
        assert_eq!(split_icon(&good[..10]), None);
        assert_eq!(split_icon(b"\x89PNG\r\n\x1a\n"), None);
        assert_eq!(split_icon(&icon(&[])), None);
    }

    #[test]
    fn the_copyright_is_the_line_of_the_licence() {
        assert_eq!(
            copyright("MIT License\r\n\r\nCopyright (c) 2026 Somebody\r\n\r\nPermission"),
            Some("Copyright (c) 2026 Somebody")
        );
        assert_eq!(copyright("MIT License"), None);
    }
}
