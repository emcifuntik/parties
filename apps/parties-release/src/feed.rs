//! The files of the feed: the signed manifests, beside the packages they
//! speak of.
//!
//! ```text
//! <feed>/stable.manifest
//! <feed>/beta.manifest
//! <feed>/Parties-2.0.1-macos-arm64.dmg
//! <feed>/Parties-2.0.1-windows-x86_64-setup.exe
//! ```
//!
//! This makes the folder on the disk; putting it on the server is the
//! operator's step. The packages go first and the manifests last: a
//! manifest is what makes a client look for a package.

use std::fs;
use std::io::Read as _;
use std::path::{Path, PathBuf};

use parties_update::manifest::{MAX_MANIFEST_LEN, MAX_PACKAGE_LEN};
use parties_update::{Channel, Manifest, Package, ReleaseKey, ReleaseSecret, SignedAt, Version};
use sha2::{Digest as _, Sha256};

use crate::{ReleaseError, file};

/// The start of the name of a package.
const NAME_START: &str = "Parties-";
/// How it ends for the platforms there are packages for: an installer, or a
/// disk image.
const NAME_ENDS: [(&str, &str); 4] = [
    ("macos-arm64", ".dmg"),
    ("macos-x86_64", ".dmg"),
    ("windows-aarch64", "-setup.exe"),
    ("windows-x86_64", "-setup.exe"),
];

/// The name of the package of `version` for `platform`. `None` for a
/// platform that has no packages.
#[must_use]
pub fn package_name(version: &Version, platform: &str) -> Option<String> {
    let (_, end) = NAME_ENDS.iter().find(|(known, _)| *known == platform)?;
    Some(format!("{NAME_START}{version}-{platform}{end}"))
}

/// Reads such a name: the version and the platform.
#[must_use]
pub fn read_package_name(name: &str) -> Option<(Version, String)> {
    let rest = name.strip_prefix(NAME_START)?;
    NAME_ENDS.iter().find_map(|(platform, end)| {
        let version = rest
            .strip_suffix(end)?
            .strip_suffix(platform)?
            .strip_suffix('-')?;
        Some((
            parties_update::parse_version(version)?,
            (*platform).to_owned(),
        ))
    })
}

/// The size and the digest of a file.
fn measure(path: &Path) -> Result<(u64, [u8; 32]), ReleaseError> {
    let mut source = fs::File::open(path).map_err(file(path))?;
    let mut hash = Sha256::new();
    let mut size = 0;
    let mut chunk = vec![0_u8; 64 * 1024];
    loop {
        let count = source.read(&mut chunk).map_err(file(path))?;
        if count == 0 {
            return Ok((size, hash.finalize().into()));
        }
        hash.update(&chunk[..count]);
        size += count as u64;
    }
}

/// Signs a release: writes the manifest of each of `channels` into the
/// folder `out`, with the packages beside it. Returns the manifests.
///
/// `signed` is now. Clients refuse a manifest that was signed before one
/// they know, so a manifest in `out` that is newer than now is refused
/// here: one of the two clocks was wrong.
///
/// # Errors
///
/// A [`ReleaseError`]; no manifest was written then.
pub fn sign(
    secret: &ReleaseSecret,
    channels: &[Channel],
    rollout: u8,
    signed: SignedAt,
    packages: &[PathBuf],
    out: &Path,
) -> Result<Vec<PathBuf>, ReleaseError> {
    let mut version = None;
    let mut listed = Vec::new();
    for path in packages {
        let name = path.file_name().and_then(|name| name.to_str());
        let Some((of_this, platform, name)) = name.and_then(|name| {
            let (version, platform) = read_package_name(name)?;
            Some((version, platform, name.to_owned()))
        }) else {
            return Err(ReleaseError::refused(format!(
                "{} is not named like a package of a release (Parties-<version>-windows-x86_64-setup.exe, \
                 Parties-<version>-macos-arm64.dmg)",
                path.display()
            )));
        };
        if *version.get_or_insert_with(|| of_this.clone()) != of_this {
            return Err(ReleaseError::refused("the packages are of two versions"));
        }
        let (size, sha256) = measure(path)?;
        listed.push(Package {
            platform,
            size,
            sha256,
            name,
        });
    }
    let Some(version) = version else {
        return Err(ReleaseError::refused("a release has a package"));
    };
    if channels.is_empty() {
        return Err(ReleaseError::refused("name a channel"));
    }
    if channels.contains(&Channel::Stable) && !version.pre.is_empty() {
        return Err(ReleaseError::refused(format!(
            "{version} is a test version: it does not go to the stable channel"
        )));
    }
    listed.sort_by(|one, other| one.platform.cmp(&other.platform));

    // Everything is made before anything is written.
    let mut sealed = Vec::new();
    for channel in channels {
        let path = out.join(channel.manifest_name());
        if let Some(earlier) = signed_before(&path, &secret.public())?
            && earlier > signed
        {
            return Err(ReleaseError::refused(format!(
                "{} was signed at {earlier}, and the clock of this machine says {signed}: \
                 clients would refuse the new one",
                path.display()
            )));
        }
        let manifest = Manifest {
            channel: *channel,
            signed,
            version: version.clone(),
            rollout,
            packages: listed.clone(),
        };
        let bytes = manifest
            .seal(secret)
            .map_err(|error| ReleaseError::refused(error.to_string()))?;
        sealed.push((path, bytes));
    }
    fs::create_dir_all(out).map_err(file(out))?;
    for (path, package) in packages.iter().zip(package_paths(packages, out)) {
        let same = package.exists()
            && path.canonicalize().map_err(file(path))?
                == package.canonicalize().map_err(file(&package))?;
        if !same {
            fs::copy(path, &package).map_err(file(&package))?;
        }
    }
    let mut written = Vec::new();
    for (path, bytes) in sealed {
        fs::write(&path, bytes).map_err(file(&path))?;
        written.push(path);
    }
    // What a client will be told, read the way a client reads it.
    verify(&secret.public(), out)?;
    Ok(written)
}

/// When the manifest at `path` was signed. `None` when there is none, or it
/// is not one of this key.
fn signed_before(path: &Path, key: &ReleaseKey) -> Result<Option<SignedAt>, ReleaseError> {
    let mut bytes = Vec::new();
    match fs::File::open(path) {
        Ok(source) => source
            .take(MAX_MANIFEST_LEN + 1)
            .read_to_end(&mut bytes)
            .map_err(file(path))?,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(file(path)(error)),
    };
    Ok(Manifest::open(&bytes, key)
        .ok()
        .map(|manifest| manifest.signed))
}

fn package_paths<'a>(packages: &'a [PathBuf], out: &'a Path) -> impl Iterator<Item = PathBuf> + 'a {
    packages
        .iter()
        .filter_map(|path| path.file_name())
        .map(|name| out.join(name))
}

/// Checks a feed on the disk as clients will: every manifest there is
/// signed by `key` and for its channel, and every package it names is
/// beside it with its size and its digest. Returns what it found, in
/// lines.
///
/// # Errors
///
/// A [`ReleaseError`] with the first thing that is wrong.
pub fn verify(key: &ReleaseKey, folder: &Path) -> Result<Vec<String>, ReleaseError> {
    let mut found = Vec::new();
    for channel in Channel::ALL {
        let path = folder.join(channel.manifest_name());
        if !path.exists() {
            continue;
        }
        let length = fs::metadata(&path).map_err(file(&path))?.len();
        if length > MAX_MANIFEST_LEN {
            return Err(ReleaseError::refused(format!(
                "{} is too long for a manifest",
                path.display()
            )));
        }
        let bytes = fs::read(&path).map_err(file(&path))?;
        let manifest = Manifest::open(&bytes, key)
            .map_err(|error| ReleaseError::refused(format!("{}: {error}", path.display())))?;
        if manifest.channel != channel {
            return Err(ReleaseError::refused(format!(
                "{} is the manifest of another channel",
                path.display()
            )));
        }
        for package in &manifest.packages {
            let path = folder.join(&package.name);
            let (size, sha256) = measure(&path)?;
            if size > MAX_PACKAGE_LEN || (size, sha256) != (package.size, package.sha256) {
                return Err(ReleaseError::refused(format!(
                    "{} is not the file the {} manifest was signed for",
                    path.display(),
                    channel.slug()
                )));
            }
            found.push(format!(
                "{}: {} for {} to {} % ({}, {size} bytes), signed {}",
                channel.slug(),
                manifest.version,
                package.platform,
                manifest.rollout,
                package.name,
                manifest.signed
            ));
        }
    }
    if found.is_empty() {
        return Err(ReleaseError::refused(format!(
            "{} holds no manifest",
            folder.display()
        )));
    }
    Ok(found)
}

#[cfg(test)]
mod tests {
    use super::*;

    struct World {
        temp: tempfile::TempDir,
        secret: ReleaseSecret,
    }

    impl World {
        fn new() -> Self {
            Self {
                temp: tempfile::tempdir().expect("a directory"),
                secret: ReleaseSecret::generate().expect("a key"),
            }
        }

        fn out(&self) -> PathBuf {
            self.temp.path().join("feed")
        }

        fn package(&self, name: &str) -> PathBuf {
            let path = self.temp.path().join(name);
            fs::write(&path, format!("the bytes of {name}")).expect("written");
            path
        }

        fn sign(
            &self,
            channels: &[Channel],
            rollout: u8,
            packages: &[PathBuf],
        ) -> Result<Vec<PathBuf>, ReleaseError> {
            self.sign_at("2026-12-22T10:20:30Z", channels, rollout, packages)
        }

        fn sign_at(
            &self,
            signed: &str,
            channels: &[Channel],
            rollout: u8,
            packages: &[PathBuf],
        ) -> Result<Vec<PathBuf>, ReleaseError> {
            let signed = SignedAt::parse(signed).expect("a moment");
            sign(
                &self.secret,
                channels,
                rollout,
                signed,
                packages,
                &self.out(),
            )
        }
    }

    #[test]
    fn the_name_of_a_package_says_what_it_is() {
        for (version, platform) in [
            ("2.0.1", "windows-x86_64"),
            ("2.1.0-beta.1", "windows-aarch64"),
            ("2.1.0-rc-2.x", "windows-x86_64"),
            ("2.0.1", "macos-arm64"),
            ("2.1.0-beta.1", "macos-x86_64"),
        ] {
            let version = parties_update::parse_version(version).expect("a version");
            let name = package_name(&version, platform).expect("a platform with packages");
            assert_eq!(
                read_package_name(&name),
                Some((version, platform.to_owned())),
                "{name}"
            );
        }
        let name = |platform| package_name(&Version::new(2, 0, 1), platform);
        assert_eq!(
            name("macos-arm64").as_deref(),
            Some("Parties-2.0.1-macos-arm64.dmg")
        );
        assert_eq!(
            name("windows-x86_64").as_deref(),
            Some("Parties-2.0.1-windows-x86_64-setup.exe")
        );
        assert_eq!(name("other"), None);
        for name in [
            // The ending of the other system.
            "Parties-2.0.1-macos-arm64-setup.exe",
            "Parties-2.0.1-windows-x86_64.dmg",
            // A platform no client asks for.
            "Parties-2.0.1-macos-aarch64.dmg",
            "Parties-2.0.1-linux-x86_64-setup.exe",
            // The name of the image before there were updates.
            "parties-2.0.1-macos-arm64.dmg",
            "Parties-2.0.1+1-macos-arm64.dmg",
            "Parties-2.0.1macos-arm64.dmg",
            "Parties-2.0.1-macos-arm64.dmg.exe",
            "Parties-macos-arm64.dmg",
            "Parties-windows-x86_64-setup.exe",
            "Parties-2.0-windows-x86_64-setup.exe",
            "Parties-2.0.1-setup.exe",
            "setup.exe",
        ] {
            assert_eq!(read_package_name(name), None, "{name}");
        }
    }

    #[test]
    fn a_release_is_signed_and_checked() {
        let world = World::new();
        let package = world.package("Parties-2.0.1-windows-x86_64-setup.exe");
        let written = world
            .sign(&[Channel::Stable, Channel::Beta], 10, &[package])
            .expect("signed");
        assert_eq!(written.len(), 2);
        let lines = verify(&world.secret.public(), &world.out()).expect("whole");
        assert_eq!(lines.len(), 2);
        assert!(lines[0].contains("2.0.1") && lines[0].contains("10 %"));

        // The same package again, from the feed itself: how the share of
        // the users is raised.
        let package = world.out().join("Parties-2.0.1-windows-x86_64-setup.exe");
        world
            .sign(&[Channel::Stable], 100, &[package])
            .expect("signed again");
        let lines = verify(&world.secret.public(), &world.out()).expect("whole");
        assert!(lines[0].contains("100 %") && lines[1].contains("10 %"));
    }

    #[test]
    fn one_release_is_for_windows_and_for_the_mac() {
        let world = World::new();
        let names = [
            "Parties-2.0.1-windows-x86_64-setup.exe",
            "Parties-2.0.1-macos-x86_64.dmg",
            "Parties-2.0.1-macos-arm64.dmg",
        ];
        let packages = names.map(|name| world.package(name));
        world
            .sign(&[Channel::Stable], 100, &packages)
            .expect("signed");
        let lines = verify(&world.secret.public(), &world.out()).expect("whole");
        assert_eq!(lines.len(), 3);
        // Every kind of client finds the file of its own system.
        let sealed = fs::read(world.out().join("stable.manifest")).expect("there");
        let manifest = Manifest::open(&sealed, &world.secret.public()).expect("signed");
        let listed: Vec<_> = manifest
            .packages
            .iter()
            .map(|package| (package.platform.as_str(), package.name.as_str()))
            .collect();
        assert_eq!(
            listed,
            [
                ("macos-arm64", names[2]),
                ("macos-x86_64", names[1]),
                ("windows-x86_64", names[0]),
            ]
        );
    }

    #[test]
    fn a_manifest_says_when_it_was_signed_and_never_goes_back() {
        let world = World::new();
        let package = world.package("Parties-2.0.1-windows-x86_64-setup.exe");
        let packages = std::slice::from_ref(&package);
        let stable = [Channel::Stable];
        world
            .sign_at("2026-12-22T10:20:30Z", &stable, 10, packages)
            .expect("signed");
        let lines = || verify(&world.secret.public(), &world.out()).expect("whole");
        assert!(lines()[0].contains("signed 2026-12-22T10:20:30Z"));
        // A clock that is behind: clients would refuse the result.
        let refused = world
            .sign_at("2026-12-22T10:20:29Z", &stable, 100, packages)
            .expect_err("refused");
        assert!(refused.to_string().contains("clock"), "{refused}");
        assert!(lines()[0].contains("10 %"), "nothing was written");
        world
            .sign_at("2026-12-23T00:00:00Z", &stable, 100, packages)
            .expect("signed");
        assert!(lines()[0].contains("100 %"));
    }

    #[test]
    fn a_feed_that_is_not_what_was_signed_is_found_out() {
        let world = World::new();
        let package = world.package("Parties-2.0.1-windows-x86_64-setup.exe");
        world
            .sign(&[Channel::Beta], 100, &[package])
            .expect("signed");
        let stranger = ReleaseSecret::generate().expect("a key").public();
        assert!(verify(&stranger, &world.out()).is_err(), "another key");

        // The manifest of one channel in the place of the other.
        let beta = world.out().join("beta.manifest");
        let stable = world.out().join("stable.manifest");
        fs::rename(&beta, &stable).expect("moved");
        let error = verify(&world.secret.public(), &world.out()).expect_err("found out");
        assert!(error.to_string().contains("another channel"), "{error}");
        fs::rename(&stable, &beta).expect("moved back");

        fs::write(
            world.out().join("Parties-2.0.1-windows-x86_64-setup.exe"),
            "something else",
        )
        .expect("written");
        assert!(verify(&world.secret.public(), &world.out()).is_err());
        assert!(
            verify(&world.secret.public(), world.temp.path()).is_err(),
            "no manifest at all"
        );
    }

    #[test]
    fn what_makes_no_release_is_refused_before_anything_is_written() {
        let world = World::new();
        let good = world.package("Parties-2.0.1-windows-x86_64-setup.exe");
        let newer = world.package("Parties-2.0.2-windows-aarch64-setup.exe");
        let test = world.package("Parties-2.1.0-beta.1-windows-x86_64-setup.exe");
        let other = world.package("setup.exe");
        let newer_image = world.package("Parties-2.0.2-macos-arm64.dmg");
        let wrong_ending = world.package("Parties-2.0.1-macos-arm64-setup.exe");
        let stable = [Channel::Stable];
        for (what, refused) in [
            ("no package", world.sign(&stable, 100, &[])),
            (
                "no channel",
                world.sign(&[], 100, std::slice::from_ref(&good)),
            ),
            (
                "more than everybody",
                world.sign(&stable, 101, std::slice::from_ref(&good)),
            ),
            (
                "two versions",
                world.sign(&stable, 100, &[good.clone(), newer]),
            ),
            (
                "an image of another version",
                world.sign(&stable, 100, &[good.clone(), newer_image]),
            ),
            (
                "an installer for a Mac",
                world.sign(&stable, 100, &[good.clone(), wrong_ending]),
            ),
            (
                "one platform twice",
                world.sign(&stable, 100, &[good.clone(), good]),
            ),
            (
                "a test version on stable",
                world.sign(&stable, 100, std::slice::from_ref(&test)),
            ),
            ("an unknown name", world.sign(&stable, 100, &[other])),
        ] {
            assert!(refused.is_err(), "{what}");
            assert!(!world.out().exists(), "{what}");
        }
        world
            .sign(&[Channel::Beta], 100, &[test])
            .expect("on beta it is right");
    }
}
