//! The package an installer carries inside its own executable: the files of
//! a release.
//!
//! ```text
//! PARTIES-PACKAGE 1
//! version 2.0.1
//! platform windows-x86_64
//! channel stable
//! file 48211968 20101120 <SHA-256: 64 digits> parties.exe
//! file ...
//! <an empty line>
//! <the files, each compressed with deflate, one after the other>
//! ```
//!
//! A `file` line gives the size of the file, the size of its compressed
//! bytes, the hash of the file and its name. The package is part of an
//! installer whose bytes were verified as a whole, so it needs no signature
//! of its own; it is still read as strictly as a file from outside.
//!
//! `channel` is the one the client in it was made for, or `-` when that has
//! no updater ([`crate::made_for`]). An installer does nothing with it: it is
//! there for whoever offers the installer to others.

use std::io::{Read as _, Write as _};

use flate2::Compression;
use flate2::read::DeflateDecoder;
use flate2::write::DeflateEncoder;
use semver::Version;
use sha2::{Digest as _, Sha256};

use crate::made_for::MadeFor;
use crate::{hex, names, parse_version};

const MAGIC: &str = "PARTIES-PACKAGE 1";

/// The most files a package holds.
pub const MAX_FILES: usize = 32;

/// The largest file of a package, in bytes.
pub const MAX_FILE_LEN: u64 = 1024 * 1024 * 1024;

/// What is wrong with a package that has no files, or bytes behind them.
const NOT_AS_LONG: &str = "it is not as long as its list says";

/// The longest text in front of the files.
const MAX_HEADER_LEN: usize = 16 * 1024;

/// Why bytes are not a package.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum BundleError {
    /// The bytes are not a package of this version.
    #[error("the package is damaged: {0}")]
    Malformed(&'static str),
    /// A file came out other than it went in.
    #[error("the file {0} of the package is damaged")]
    Damaged(String),
    /// It cannot be made of these files.
    #[error("the package cannot be made: {0}")]
    Refused(String),
}

/// One file as the package lists it.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Entry {
    size: u64,
    sha256: [u8; 32],
    name: String,
    packed: core::ops::Range<usize>,
}

/// A package, read and not yet unpacked.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Bundle<'a> {
    bytes: &'a [u8],
    /// The version of the release.
    pub version: Version,
    /// The platform it is for.
    pub platform: String,
    /// What the client in it was made for.
    pub made_for: MadeFor,
    entries: Vec<Entry>,
}

/// Makes the package of a release.
///
/// # Errors
///
/// [`BundleError::Refused`] for a version, a name, or a number of files a
/// package cannot hold.
pub fn pack(
    version: &Version,
    platform: &str,
    made_for: &MadeFor,
    files: &[(&str, &[u8])],
) -> Result<Vec<u8>, BundleError> {
    let mut header =
        format!("{MAGIC}\nversion {version}\nplatform {platform}\nchannel {made_for}\n");
    let mut blobs = Vec::new();
    for (name, bytes) in files {
        let mut encoder = DeflateEncoder::new(Vec::new(), Compression::best());
        let packed = encoder
            .write_all(bytes)
            .and_then(|()| encoder.finish())
            .map_err(|error| BundleError::Refused(error.to_string()))?;
        header.push_str(&format!(
            "file {} {} {} {name}\n",
            bytes.len(),
            packed.len(),
            hex::encode(&<[u8; 32]>::from(Sha256::digest(bytes)))
        ));
        blobs.extend_from_slice(&packed);
    }
    header.push('\n');
    let mut package = header.into_bytes();
    package.extend_from_slice(&blobs);
    // What was made is what an installer will take.
    Bundle::read(&package).map_err(|error| BundleError::Refused(error.to_string()))?;
    Ok(package)
}

impl<'a> Bundle<'a> {
    /// Reads the list of a package.
    ///
    /// # Errors
    ///
    /// [`BundleError::Malformed`].
    pub fn read(bytes: &'a [u8]) -> Result<Self, BundleError> {
        let bundle = Self::at_start(bytes)?;
        if bundle.bytes.len() != bytes.len() {
            return Err(BundleError::Malformed(NOT_AS_LONG));
        }
        Ok(bundle)
    }

    /// The package in an installer, which has it somewhere in its
    /// executable. `None` for a file that has none.
    #[must_use]
    pub fn inside(installer: &'a [u8]) -> Option<Self> {
        installer
            .windows(MAGIC.len())
            .enumerate()
            .filter(|(_, bytes)| *bytes == MAGIC.as_bytes())
            // The code that reads packages has the word as well.
            .find_map(|(at, _)| Self::at_start(&installer[at..]).ok())
    }

    /// Reads the list of the package `bytes` begin with.
    fn at_start(bytes: &'a [u8]) -> Result<Self, BundleError> {
        let wrong = BundleError::Malformed;
        let end = bytes
            .windows(2)
            .take(MAX_HEADER_LEN)
            .position(|pair| pair == b"\n\n")
            .ok_or(wrong("it has no list of files"))?;
        let header =
            core::str::from_utf8(&bytes[..end]).map_err(|_| wrong("its list is not text"))?;
        let mut lines = header.split('\n');
        if lines.next() != Some(MAGIC) {
            return Err(wrong("it is not a package"));
        }
        let version = lines
            .next()
            .and_then(|line| parse_version(line.strip_prefix("version ")?))
            .ok_or(wrong("its version"))?;
        let platform = lines
            .next()
            .and_then(|line| line.strip_prefix("platform "))
            .filter(|platform| names::is_file_name(platform))
            .ok_or(wrong("its platform"))?
            .to_owned();
        let made_for = lines
            .next()
            .and_then(|line| MadeFor::parse(line.strip_prefix("channel ")?))
            .ok_or(wrong("its channel"))?;
        let mut entries: Vec<Entry> = Vec::new();
        let mut at = end + 2;
        for line in lines {
            let entry = read_entry(line, at).ok_or(wrong("a file in its list"))?;
            // Windows does not tell upper from lower case.
            if entries
                .iter()
                .any(|other| other.name.eq_ignore_ascii_case(&entry.name))
            {
                return Err(wrong("two files of one name"));
            }
            if entries.len() == MAX_FILES {
                return Err(wrong("too many files"));
            }
            at = entry.packed.end;
            if at > bytes.len() {
                return Err(wrong("it ends too early"));
            }
            entries.push(entry);
        }
        if entries.is_empty() || at > bytes.len() {
            return Err(wrong(NOT_AS_LONG));
        }
        Ok(Self {
            bytes: &bytes[..at],
            version,
            platform,
            made_for,
            entries,
        })
    }

    /// The names of the files, in the order of the list.
    pub fn names(&self) -> impl Iterator<Item = &str> {
        self.entries.iter().map(|entry| entry.name.as_str())
    }

    /// How much room the files take, in bytes.
    #[must_use]
    pub fn unpacked_len(&self) -> u64 {
        self.entries.iter().map(|entry| entry.size).sum()
    }

    /// Unpacks a file and checks it.
    ///
    /// # Errors
    ///
    /// [`BundleError::Damaged`] when it is not there or not what the list
    /// says.
    pub fn file(&self, name: &str) -> Result<Vec<u8>, BundleError> {
        let damaged = || BundleError::Damaged(name.to_owned());
        let entry = self
            .entries
            .iter()
            .find(|entry| entry.name == name)
            .ok_or_else(damaged)?;
        let mut bytes = Vec::new();
        // One byte more than the list says is enough to know that it lies.
        DeflateDecoder::new(&self.bytes[entry.packed.clone()])
            .take(entry.size + 1)
            .read_to_end(&mut bytes)
            .map_err(|_| damaged())?;
        if bytes.len() as u64 != entry.size
            || <[u8; 32]>::from(Sha256::digest(&bytes)) != entry.sha256
        {
            return Err(damaged());
        }
        Ok(bytes)
    }
}

fn read_entry(line: &str, at: usize) -> Option<Entry> {
    let mut parts = line.strip_prefix("file ")?.split(' ');
    let size: u64 = parts.next()?.parse().ok()?;
    let packed: usize = parts.next()?.parse().ok()?;
    let sha256 = hex::decode(parts.next()?)?;
    let name = parts.next()?;
    let whole = parts.next().is_none() && size <= MAX_FILE_LEN && names::is_file_name(name);
    whole.then_some(Entry {
        size,
        sha256,
        name: name.to_owned(),
        packed: at..at.checked_add(packed)?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::channel::Channel;

    fn version() -> Version {
        Version::new(2, 0, 1)
    }

    fn stable() -> MadeFor {
        MadeFor::Channel(Channel::Stable)
    }

    fn packed() -> Vec<u8> {
        pack(
            &version(),
            "windows-x86_64",
            &MadeFor::Channel(Channel::parse("video").expect("a channel")),
            &[
                ("LICENSE.txt", b"MIT"),
                ("parties.exe", &[9; 100_000]),
                ("empty", b""),
            ],
        )
        .expect("packed")
    }

    #[test]
    fn files_come_out_as_they_went_in() {
        let bytes = packed();
        assert!(bytes.len() < 10_000, "compressed: {}", bytes.len());
        let bundle = Bundle::read(&bytes).expect("read");
        assert_eq!(bundle.version, version());
        assert_eq!(bundle.platform, "windows-x86_64");
        assert_eq!(bundle.made_for.to_string(), "video");
        assert_eq!(
            bundle.names().collect::<Vec<_>>(),
            ["LICENSE.txt", "parties.exe", "empty"]
        );
        assert_eq!(bundle.unpacked_len(), 100_003);
        assert_eq!(bundle.file("LICENSE.txt").expect("there"), b"MIT");
        assert_eq!(bundle.file("parties.exe").expect("there"), [9; 100_000]);
        assert_eq!(bundle.file("empty").expect("there"), b"");
        assert!(bundle.file("other").is_err());
    }

    #[test]
    fn a_package_is_found_in_its_installer() {
        let package = packed();
        let code = format!("MZ code {MAGIC} and {MAGIC}\nversion x\n\n");
        let installer = [code.as_bytes(), &package, b"\0\0 resources"].concat();
        let bundle = Bundle::inside(&installer).expect("found");
        assert_eq!(bundle, Bundle::read(&package).expect("read"));
        assert_eq!(bundle.file("LICENSE.txt").expect("there"), b"MIT");
        // The program that removes the client is the same without a package.
        assert_eq!(Bundle::inside(code.as_bytes()), None);
        let cut = &installer[..code.len() + package.len() - 1];
        assert_eq!(Bundle::inside(cut), None);
    }

    #[test]
    fn a_damaged_package_gives_no_wrong_file() {
        let good = packed();
        let read = Bundle::read(&good).expect("read");
        for at in 0..good.len() {
            let mut bytes = good.clone();
            bytes[at] ^= 0x10;
            let Ok(bundle) = Bundle::read(&bytes) else {
                continue;
            };
            for name in read.names() {
                if let Ok(file) = bundle.file(name) {
                    assert_eq!(Ok(file), read.file(name), "byte {at}, {name}");
                }
            }
        }
        for length in 0..good.len() {
            assert!(Bundle::read(&good[..length]).is_err(), "{length}");
        }
        let mut longer = good.clone();
        longer.push(0);
        assert!(Bundle::read(&longer).is_err());
    }

    #[test]
    fn a_list_that_lies_is_refused() {
        let hash = hex::encode(&<[u8; 32]>::from(Sha256::digest(b"")));
        let packed = pack(&version(), "p", &stable(), &[("a", b"")]).expect("packed");
        let blob = &packed[packed.len() - 2..];
        let list = |channel: &str, lines: &str| {
            let mut bytes =
                format!("{MAGIC}\nversion 2.0.1\nplatform p\n{channel}{lines}\n\n").into_bytes();
            bytes.extend_from_slice(blob);
            bytes
        };
        let read = |lines: &str| Bundle::read(&list("channel -\n", lines)).map(|_| ());
        assert_eq!(read(&format!("file 0 2 {hash} a")), Ok(()));
        for lines in [
            String::new(),
            format!("file 0 3 {hash} a"),
            format!("file 0 1 {hash} a"),
            format!("file 0 {} {hash} a", usize::MAX),
            format!("file {} 2 {hash} a", MAX_FILE_LEN + 1),
            format!("file 0 2 {hash} ../a"),
            format!("file 0 2 {hash} ..\\a"),
            format!("file 0 2 {hash} C:a"),
            format!("file 0 2 {hash} a b"),
            format!("file 0 2 {} a", &hash[1..]),
            format!("file 0 0 {hash} a\nfile 0 2 {hash} A"),
        ] {
            assert!(read(&lines).is_err(), "{lines:?}");
        }
        for channel in ["", "channel \n", "channel Beta\n", "channel a/b\n"] {
            let bytes = list(channel, &format!("file 0 2 {hash} a"));
            assert!(Bundle::read(&bytes).is_err(), "{channel:?}");
        }
    }

    #[test]
    fn a_file_larger_than_its_line_says_is_not_unpacked_whole() {
        // A bomb: the line says ten bytes, the data holds a hundred
        // thousand.
        let bytes = packed();
        let text = String::from_utf8_lossy(&bytes).into_owned();
        assert!(text.contains("file 100000 "));
        let at = bytes
            .windows(12)
            .position(|part| part == b"file 100000 ")
            .expect("the line");
        let mut lying = bytes;
        lying.splice(at..at + 12, *b"file 10 ");
        let bundle = Bundle::read(&lying).expect("the list is well formed");
        assert_eq!(
            bundle.file("parties.exe"),
            Err(BundleError::Damaged("parties.exe".to_owned()))
        );
    }

    #[test]
    fn only_a_package_an_installer_takes_is_made() {
        assert!(pack(&version(), "p", &stable(), &[]).is_err());
        assert!(pack(&version(), "p", &stable(), &[("../a", b"")]).is_err());
        assert!(pack(&version(), "p", &stable(), &[("a", b""), ("A", b"")]).is_err());
        assert!(pack(&version(), "p q", &stable(), &[("a", b"")]).is_err());
        let names: Vec<String> = (0..=MAX_FILES).map(|index| format!("f{index}")).collect();
        let many: Vec<(&str, &[u8])> = names.iter().map(|name| (name.as_str(), &b""[..])).collect();
        assert!(pack(&version(), "p", &stable(), &many).is_err());
        assert!(pack(&version(), "p", &stable(), &many[1..]).is_ok());
    }
}
