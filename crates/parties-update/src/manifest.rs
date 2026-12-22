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

use ed25519_dalek::{Signature, Signer as _, SigningKey, VerifyingKey};
use semver::Version;
use zeroize::Zeroizing;

use crate::choice::Channel;
use crate::{SignedAt, hex, names, parse_version};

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

/// The longest name of a platform.
const MAX_PLATFORM_LEN: usize = 32;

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
    /// The channel it is published on. It is signed, so that a manifest of
    /// the beta channel cannot be served as one of the stable channel.
    pub channel: Channel,
    /// When it was signed. A client takes no manifest that is older than
    /// one it took before ([`crate::staging::Staging::accept`]).
    pub signed: SignedAt,
    /// The version of the release.
    pub version: Version,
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
        if self.rollout > 100 {
            return wrong("the rollout is more than everybody");
        }
        if self.packages.is_empty() || self.packages.len() > MAX_PACKAGES {
            return wrong("the number of packages");
        }
        for package in &self.packages {
            let platform = package.platform.as_bytes();
            if platform.is_empty()
                || platform.len() > MAX_PLATFORM_LEN
                || !platform
                    .iter()
                    .all(|byte| matches!(byte, b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_'))
            {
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
            "channel {}\nsigned {}\nversion {}\nrollout {}\n",
            self.channel.slug(),
            self.signed,
            self.version,
            self.rollout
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
            Channel::from_slug(field("channel")?).ok_or(ManifestError::Malformed("the channel"))?;
        let signed =
            SignedAt::parse(field("signed")?).ok_or(ManifestError::Malformed("the date"))?;
        let version =
            parse_version(field("version")?).ok_or(ManifestError::Malformed("the version"))?;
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

/// The public half of the release key: whose manifests a build takes.
#[derive(Clone, PartialEq, Eq)]
pub struct ReleaseKey(VerifyingKey);

impl core::fmt::Debug for ReleaseKey {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(f, "ReleaseKey({self})")
    }
}

/// The key as 64 hexadecimal digits, as a build is given it.
impl core::fmt::Display for ReleaseKey {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str(&hex::encode(self.0.as_bytes()))
    }
}

impl ReleaseKey {
    /// Reads the 64 hexadecimal digits of a public key. A key a signature
    /// can be made up for (one of small order) is none.
    #[must_use]
    pub fn parse(text: &str) -> Option<Self> {
        VerifyingKey::from_bytes(&hex::decode(text)?)
            .ok()
            .filter(|key| !key.is_weak())
            .map(Self)
    }
}

/// The first line of the file that holds a release key.
const SECRET_MAGIC: &str = "PARTIES-RELEASE-KEY 1";

/// The secret half of the release key. It is never printed: `Debug` shows
/// the public half.
pub struct ReleaseSecret(SigningKey);

impl core::fmt::Debug for ReleaseSecret {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(f, "ReleaseSecret(of {})", self.public())
    }
}

impl ReleaseSecret {
    /// A new key from the random-number generator of the system.
    ///
    /// # Errors
    ///
    /// What the generator reports.
    pub fn generate() -> Result<Self, getrandom::Error> {
        let mut seed = Zeroizing::new([0_u8; 32]);
        getrandom::fill(&mut *seed)?;
        Ok(Self(SigningKey::from_bytes(&seed)))
    }

    /// The public half.
    #[must_use]
    pub fn public(&self) -> ReleaseKey {
        ReleaseKey(self.0.verifying_key())
    }

    /// The text of the file that holds the key.
    #[must_use]
    pub fn to_file(&self) -> Zeroizing<String> {
        let seed = Zeroizing::new(self.0.to_bytes());
        let digits = Zeroizing::new(hex::encode(&*seed));
        Zeroizing::new(format!("{SECRET_MAGIC}\n{}\n", *digits))
    }

    /// Reads the text of such a file.
    #[must_use]
    pub fn from_file(text: &str) -> Option<Self> {
        let mut lines = text.lines();
        if lines.next()? != SECRET_MAGIC {
            return None;
        }
        let seed = Zeroizing::new(hex::decode(lines.next()?)?);
        lines
            .next()
            .is_none()
            .then(|| Self(SigningKey::from_bytes(&seed)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn secret(seed: u8) -> ReleaseSecret {
        ReleaseSecret(SigningKey::from_bytes(&[seed; 32]))
    }

    const SIGNED: &str = "2026-12-22T10:20:30Z";

    fn manifest() -> Manifest {
        Manifest {
            channel: Channel::Stable,
            signed: SignedAt::parse(SIGNED).expect("a moment"),
            version: Version::new(2, 0, 1),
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
        let head = format!("{start}version 2.0.1\nrollout 25\n");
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
            format!("{start}version 2.0.1\nrollout 025\n{line}"),
            format!("channel  stable\nsigned {SIGNED}\nversion 2.0.1\nrollout 25\n{line}"),
            format!("{head}{line}").replace('\n', "\r\n"),
            format!("{head}{}", line.trim_end()),
            format!("{head}\n{line}"),
            format!("{head}{line}\n"),
            format!("rollout 25\n{head}{line}"),
            // Without a date, and with one that is none.
            format!("channel stable\nversion 2.0.1\nrollout 25\n{line}"),
            format!("channel stable\nsigned 2026-12-22\nversion 2.0.1\nrollout 25\n{line}"),
            // Values out of bounds.
            format!("channel nightly\nsigned {SIGNED}\nversion 2.0.1\nrollout 25\n{line}"),
            format!("{start}version 2.0\nrollout 25\n{line}"),
            format!("{start}version 2.0.1+x\nrollout 25\n{line}"),
            format!("{start}version 2.0.1\nrollout 101\n{line}"),
            format!("{start}version 2.0.1\nrollout -1\n{line}"),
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

    #[test]
    fn keys_read_back_and_the_secret_is_not_printed() {
        let secret = secret(9);
        let file = secret.to_file();
        let again = ReleaseSecret::from_file(&file).expect("read");
        assert_eq!(again.public(), secret.public());
        let digits = "09".repeat(32);
        assert!(file.contains(&digits));
        assert!(!format!("{secret:?}").contains(&digits));
        assert_eq!(
            ReleaseKey::parse(&secret.public().to_string()),
            Some(secret.public())
        );
        assert!(ReleaseSecret::from_file("").is_none());
        assert!(ReleaseSecret::from_file(&digits).is_none());
        assert!(ReleaseSecret::from_file(&format!("{SECRET_MAGIC}\n{digits}\nmore\n")).is_none());
        let (one, two) = (ReleaseSecret::generate(), ReleaseSecret::generate());
        assert_ne!(one.expect("a key").public(), two.expect("a key").public());
    }

    #[test]
    fn a_key_everybody_can_sign_for_is_none() {
        // The neutral element: the public key of small order.
        let mut neutral = [0_u8; 32];
        neutral[0] = 1;
        assert_eq!(ReleaseKey::parse(&hex::encode(&neutral)), None);
        assert_eq!(ReleaseKey::parse(&"0".repeat(64)), None);
        assert_eq!(ReleaseKey::parse(""), None);
        assert_eq!(ReleaseKey::parse(&"f".repeat(63)), None);
    }
}
