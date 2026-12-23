//! The manifest: what a release is, and the signature over it.
//!
//! One file for each channel, in ASCII:
//!
//! ```text
//! PARTIES-UPDATE 1
//! <the signature: 128 hexadecimal digits>
//! channel stable
//! signed 2026-12-22T10:20:30Z
//! version 2.0.1
//! data 1
//! rollout 25
//! package windows-x86_64 48211968 <SHA-256: 64 digits> Parties-2.0.1-windows-x86_64-setup.exe
//! ```
//!
//! The signature is Ed25519 over [`SIGNING_CONTEXT`] and every byte after
//! the line of the signature. There is one way to write a manifest
//! ([`Manifest::body`]): a signed text that is written any other way is
//! refused, so two readers cannot take the same bytes for two releases.
//!
//! [`Manifest::open`] checks the signature before it looks at the text.

use ed25519_dalek::{Signature, Signer as _};
use semver::Version;

use crate::key::{ReleaseKey, ReleaseSecret};
use crate::{Channel, SignedAt, hex, names, parse_version};

/// The first line of a manifest.
const MAGIC: &str = "PARTIES-UPDATE 1";

/// What is signed in front of the text, so that a signature of the release
/// key over anything else is never one over a manifest.
pub const SIGNING_CONTEXT: &[u8] = b"parties.update.manifest.v1\0";

/// The largest manifest that is read, in bytes.
pub const MAX_MANIFEST_LEN: u64 = 16 * 1024;

/// The most packages a manifest lists.
pub const MAX_PACKAGES: usize = 16;

/// The largest package, in bytes.
pub const MAX_PACKAGE_LEN: u64 = 512 * 1024 * 1024;

/// The file of one platform.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Package {
    /// The platform it is for: "windows-x86_64" ([`PLATFORM`]).
    pub platform: String,
    /// How large it is, in bytes.
    pub size: u64,
    /// The SHA-256 of all of it.
    pub sha256: [u8; 32],
    /// The name of the file, beside the manifest on the feed.
    pub name: String,
}

/// The platform this crate was compiled for, as a manifest names it.
pub const PLATFORM: &str = if cfg!(all(windows, target_arch = "x86_64")) {
    "windows-x86_64"
} else if cfg!(all(windows, target_arch = "aarch64")) {
    "windows-aarch64"
} else if cfg!(all(target_os = "macos", target_arch = "aarch64")) {
    "macos-arm64"
} else if cfg!(all(target_os = "macos", target_arch = "x86_64")) {
    "macos-x86_64"
} else {
    "other"
};

/// A release on a channel.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Manifest {
    /// The channel it is published on. It is signed, so that the
    /// manifest of one channel cannot be served as the one of another.
    pub channel: Channel,
    /// When it was signed. A client takes no manifest that is older than
    /// one it took before ([`crate::staging::Staging::accept`]).
    pub signed: SignedAt,
    /// The version of the release.
    pub version: Version,
    /// The newest version of the user's data this release can open. A client
    /// whose data is newer is not offered it ([`crate::choice::decide`]).
    pub data: u32,
    /// The percentage of installations it is offered to.
    pub rollout: u8,
    /// Its files, one for each platform.
    pub packages: Vec<Package>,
}

/// Why a file is not a manifest of this project.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum ManifestError {
    /// Larger than [`MAX_MANIFEST_LEN`].
    #[error("the update manifest is too large")]
    TooLarge,
    /// Not the two lines a manifest starts with.
    #[error("the file is not an update manifest")]
    NotAManifest,
    /// The signature is not one of the release key over this text.
    #[error("the update manifest is not signed by the release key")]
    BadSignature,
    /// The text is signed and is not a manifest as [`Manifest::body`]
    /// writes one.
    #[error("the update manifest is signed but malformed: {0}")]
    Malformed(&'static str),
}

impl Manifest {
    /// Checks that the values are ones a manifest may hold.
    ///
    /// # Errors
    ///
    /// [`ManifestError::Malformed`] with what is wrong.
    pub fn validate(&self) -> Result<(), ManifestError> {
        let wrong = |what| Err(ManifestError::Malformed(what));
        if parse_version(&self.version.to_string()).is_none() {
            return wrong("the version");
        }
        if self.data == 0 {
            return wrong("the version of the data");
        }
        if self.rollout > 100 {
            return wrong("the rollout is more than everybody");
        }
        if self.packages.is_empty() || self.packages.len() > MAX_PACKAGES {
            return wrong("the number of packages");
        }
        for package in &self.packages {
            if !names::is_platform(&package.platform) {
                return wrong("the name of a platform");
            }
            if package.size == 0 || package.size > MAX_PACKAGE_LEN {
                return wrong("the size of a package");
            }
            if !names::is_file_name(&package.name) {
                return wrong("the file name of a package");
            }
        }
        if !self
            .packages
            .windows(2)
            .all(|pair| pair[0].platform < pair[1].platform)
        {
            return wrong("the order of the platforms");
        }
        Ok(())
    }

    /// The text of the manifest: the one way to write it.
    #[must_use]
    pub fn body(&self) -> String {
        let mut text = format!(
            "channel {}\nsigned {}\nversion {}\ndata {}\nrollout {}\n",
            self.channel, self.signed, self.version, self.data, self.rollout
        );
        for package in &self.packages {
            text.push_str(&format!(
                "package {} {} {} {}\n",
                package.platform,
                package.size,
                hex::encode(&package.sha256),
                package.name
            ));
        }
        text
    }

    fn read_body(text: &str) -> Result<Self, ManifestError> {
        let mut lines = text.split_terminator('\n');
        let mut field = |name: &'static str| {
            lines
                .next()
                .and_then(|line| line.strip_prefix(name)?.strip_prefix(' '))
                .ok_or(ManifestError::Malformed(name))
        };
        let channel =
            Channel::parse(field("channel")?).ok_or(ManifestError::Malformed("the channel"))?;
        let signed =
            SignedAt::parse(field("signed")?).ok_or(ManifestError::Malformed("the date"))?;
        let version =
            parse_version(field("version")?).ok_or(ManifestError::Malformed("the version"))?;
        let data = field("data")?
            .parse()
            .map_err(|_| ManifestError::Malformed("the version of the data"))?;
        let rollout = field("rollout")?
            .parse()
            .map_err(|_| ManifestError::Malformed("the rollout"))?;
        let mut packages = Vec::new();
        for line in lines {
            if packages.len() == MAX_PACKAGES {
                return Err(ManifestError::Malformed("the number of packages"));
            }
            packages.push(read_package(line).ok_or(ManifestError::Malformed("a package"))?);
        }
        let manifest = Self {
            channel,
            signed,
            version,
            data,
            rollout,
            packages,
        };
        manifest.validate()?;
        if manifest.body() != text {
            return Err(ManifestError::Malformed("not written the one way"));
        }
        Ok(manifest)
    }

    /// The manifest as the file that goes onto the feed, signed with the
    /// release key.
    ///
    /// # Errors
    ///
    /// [`ManifestError::Malformed`] when no client would take it, and
    /// [`ManifestError::TooLarge`].
    pub fn seal(&self, secret: &ReleaseSecret) -> Result<Vec<u8>, ManifestError> {
        self.validate()?;
        let body = self.body();
        let signature = secret.0.sign(&signed_bytes(body.as_bytes()));
        let file = format!("{MAGIC}\n{}\n{body}", hex::encode(&signature.to_bytes()));
        if file.len() as u64 > MAX_MANIFEST_LEN {
            return Err(ManifestError::TooLarge);
        }
        Ok(file.into_bytes())
    }

    /// Reads a manifest that arrived: its signature first, then its text.
    ///
    /// # Errors
    ///
    /// A [`ManifestError`]; nothing of the file is to be used then.
    pub fn open(file: &[u8], key: &ReleaseKey) -> Result<Self, ManifestError> {
        if file.len() as u64 > MAX_MANIFEST_LEN {
            return Err(ManifestError::TooLarge);
        }
        let rest = file
            .strip_prefix(MAGIC.as_bytes())
            .and_then(|rest| rest.strip_prefix(b"\n"))
            .ok_or(ManifestError::NotAManifest)?;
        let (signature, body) = rest
            .split_at_checked(2 * Signature::BYTE_SIZE)
            .and_then(|(signature, rest)| Some((signature, rest.strip_prefix(b"\n")?)))
            .ok_or(ManifestError::NotAManifest)?;
        let signature = core::str::from_utf8(signature)
            .ok()
            .and_then(hex::decode)
            .map(|bytes| Signature::from_bytes(&bytes))
            .ok_or(ManifestError::NotAManifest)?;
        key.0
            .verify_strict(&signed_bytes(body), &signature)
            .map_err(|_| ManifestError::BadSignature)?;
        let body = core::str::from_utf8(body)
            .map_err(|_| ManifestError::Malformed("not written in ASCII"))?;
        Self::read_body(body)
    }
}

fn read_package(line: &str) -> Option<Package> {
    let mut parts = line.strip_prefix("package ")?.split(' ');
    let package = Package {
        platform: parts.next()?.to_owned(),
        size: parts.next()?.parse().ok()?,
        sha256: hex::decode(parts.next()?)?,
        name: parts.next()?.to_owned(),
    };
    parts.next().is_none().then_some(package)
}

fn signed_bytes(body: &[u8]) -> Vec<u8> {
    [SIGNING_CONTEXT, body].concat()
}

#[cfg(test)]
mod tests {
    use ed25519_dalek::SigningKey;

    use super::*;

    fn secret(seed: u8) -> ReleaseSecret {
        ReleaseSecret(SigningKey::from_bytes(&[seed; 32]))
    }

    const SIGNED: &str = "2026-12-22T10:20:30Z";

    fn manifest() -> Manifest {
        Manifest {
            channel: Channel::default(),
            signed: SignedAt::parse(SIGNED).expect("a moment"),
            version: Version::new(2, 0, 1),
            data: 1,
            rollout: 25,
            packages: vec![Package {
                platform: "windows-x86_64".to_owned(),
                size: 1234,
                sha256: [7; 32],
                name: "Parties-2.0.1-windows-x86_64-setup.exe".to_owned(),
            }],
        }
    }

    /// Signs a text that no release tool would write.
    fn sign(body: &[u8], secret: &ReleaseSecret) -> Vec<u8> {
        let signature = secret.0.sign(&signed_bytes(body));
        let mut file = format!("{MAGIC}\n{}\n", hex::encode(&signature.to_bytes())).into_bytes();
        file.extend_from_slice(body);
        file
    }

    #[test]
    fn a_manifest_reads_back() {
        let file = manifest().seal(&secret(1)).expect("sealed");
        assert_eq!(Manifest::open(&file, &secret(1).public()), Ok(manifest()));
        let text = String::from_utf8(file).expect("ASCII");
        assert!(text.is_ascii());
        assert!(text.ends_with("setup.exe\n"));
    }

    #[test]
    fn every_system_with_updates_has_a_platform() {
        let expected = match (std::env::consts::OS, std::env::consts::ARCH) {
            ("macos", "aarch64") => "macos-arm64",
            ("macos", "x86_64") => "macos-x86_64",
            ("windows", "aarch64") => "windows-aarch64",
            ("windows", "x86_64") => "windows-x86_64",
            _ => "other",
        };
        assert_eq!(PLATFORM, expected);
    }

    #[test]
    fn another_key_is_refused() {
        let file = manifest().seal(&secret(2)).expect("sealed");
        assert_eq!(
            Manifest::open(&file, &secret(1).public()),
            Err(ManifestError::BadSignature)
        );
    }

    #[test]
    fn every_changed_byte_is_refused() {
        let good = manifest().seal(&secret(1)).expect("sealed");
        let key = secret(1).public();
        for at in 0..good.len() {
            for flip in [0x01, 0x20, 0x80] {
                let mut file = good.clone();
                file[at] ^= flip;
                assert!(Manifest::open(&file, &key).is_err(), "byte {at} ^ {flip}");
            }
        }
        for length in 0..good.len() {
            assert!(Manifest::open(&good[..length], &key).is_err(), "{length}");
        }
        let mut longer = good;
        longer.push(b'\n');
        assert_eq!(
            Manifest::open(&longer, &key),
            Err(ManifestError::BadSignature)
        );
    }

    #[test]
    fn a_signature_over_the_bare_text_does_not_count() {
        // The release key signed the same bytes for another purpose.
        let body = manifest().body();
        let signature = secret(1).0.sign(body.as_bytes());
        let file = format!("{MAGIC}\n{}\n{body}", hex::encode(&signature.to_bytes()));
        assert_eq!(
            Manifest::open(file.as_bytes(), &secret(1).public()),
            Err(ManifestError::BadSignature)
        );
    }

    #[test]
    fn a_signed_text_is_still_checked() {
        let hash = "07".repeat(32);
        let start = format!("channel stable\nsigned {SIGNED}\n");
        let head = format!("{start}version 2.0.1\ndata 1\nrollout 25\n");
        let line = format!("package windows-x86_64 1234 {hash} a.exe\n");
        let key = secret(1).public();
        assert!(
            Manifest::open(&sign(format!("{head}{line}").as_bytes(), &secret(1)), &key).is_ok()
        );
        for body in [
            String::new(),
            head.clone(),
            line.clone(),
            // Written another way: a leading zero, two spaces, CRLF, no
            // line end, an empty line, a field twice.
            format!("{start}version 2.0.1\ndata 1\nrollout 025\n{line}"),
            format!("channel  stable\nsigned {SIGNED}\nversion 2.0.1\ndata 1\nrollout 25\n{line}"),
            format!("{head}{line}").replace('\n', "\r\n"),
            format!("{head}{}", line.trim_end()),
            format!("{head}\n{line}"),
            format!("{head}{line}\n"),
            format!("rollout 25\n{head}{line}"),
            // Without a date, and with one that is none.
            format!("channel stable\nversion 2.0.1\ndata 1\nrollout 25\n{line}"),
            format!("channel stable\nsigned 2026-12-22\nversion 2.0.1\ndata 1\nrollout 25\n{line}"),
            // Without the version of the data, and with one that is none.
            format!("{start}version 2.0.1\nrollout 25\n{line}"),
            format!("{start}version 2.0.1\ndata 0\nrollout 25\n{line}"),
            format!("{start}version 2.0.1\ndata 01\nrollout 25\n{line}"),
            format!("{start}version 2.0.1\ndata 4294967296\nrollout 25\n{line}"),
            // Values out of bounds.
            format!("channel Beta\nsigned {SIGNED}\nversion 2.0.1\ndata 1\nrollout 25\n{line}"),
            format!("{start}version 2.0\ndata 1\nrollout 25\n{line}"),
            format!("{start}version 2.0.1+x\ndata 1\nrollout 25\n{line}"),
            format!("{start}version 2.0.1\ndata 1\nrollout 101\n{line}"),
            format!("{start}version 2.0.1\ndata 1\nrollout -1\n{line}"),
            format!("{head}package windows-x86_64 0 {hash} a.exe\n"),
            format!("{head}package windows-x86_64 99999999999999999999 {hash} a.exe\n"),
            format!(
                "{head}package windows-x86_64 {} {hash} a.exe\n",
                MAX_PACKAGE_LEN + 1
            ),
            format!("{head}package windows-x86_64 1234 {} a.exe\n", &hash[2..]),
            format!("{head}package WINDOWS 1234 {hash} a.exe\n"),
            // Two files for one platform, and out of order.
            format!("{head}{line}{line}"),
            format!("{head}{line}package a 1234 {hash} b.exe\n"),
            // A name that leads out of the directory.
            format!("{head}package windows-x86_64 1234 {hash} ../a.exe\n"),
            format!("{head}package windows-x86_64 1234 {hash} ..\\a.exe\n"),
            format!("{head}package windows-x86_64 1234 {hash} C:a.exe\n"),
            format!("{head}package windows-x86_64 1234 {hash} a.exe b\n"),
        ] {
            let opened = Manifest::open(&sign(body.as_bytes(), &secret(1)), &key);
            assert!(
                matches!(opened, Err(ManifestError::Malformed(_))),
                "{body:?} gave {opened:?}"
            );
        }
        assert!(matches!(
            Manifest::open(&sign(b"channel \xff\n", &secret(1)), &key),
            Err(ManifestError::Malformed(_))
        ));
    }

    #[test]
    fn a_manifest_is_bounded() {
        let mut huge = manifest();
        huge.packages = (0..=MAX_PACKAGES)
            .map(|index| Package {
                platform: format!("p{index:03}"),
                ..manifest().packages[0].clone()
            })
            .collect();
        assert!(huge.seal(&secret(1)).is_err());
        huge.packages.pop();
        assert!(huge.seal(&secret(1)).is_ok());
        let padding = vec![b' '; usize::try_from(MAX_MANIFEST_LEN).expect("small") + 1];
        assert_eq!(
            Manifest::open(&padding, &secret(1).public()),
            Err(ManifestError::TooLarge)
        );
    }

    #[test]
    fn nothing_a_client_would_refuse_is_signed() {
        for spoil in [
            |manifest: &mut Manifest| manifest.data = 0,
            |manifest: &mut Manifest| manifest.rollout = 101,
            |manifest: &mut Manifest| manifest.packages.clear(),
            |manifest: &mut Manifest| manifest.packages[0].name = "../a".to_owned(),
            |manifest: &mut Manifest| manifest.packages[0].size = 0,
        ] {
            let mut manifest = manifest();
            spoil(&mut manifest);
            assert!(manifest.seal(&secret(1)).is_err());
        }
    }
}
