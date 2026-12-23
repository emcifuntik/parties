//! The files of the feed: a folder for each channel, with its signed
//! manifest beside the packages it speaks of.
//!
//! ```text
//! <feed>/stable/manifest
//! <feed>/stable/Parties-2.0.1-macos-arm64.dmg
//! <feed>/stable/Parties-2.0.1-windows-x86_64-setup.exe
//! <feed>/new-mixer/manifest
//! ```
//!
//! `stable` and `beta` are for everybody; any other name is a feature
//! ([`parties_update::channel`]).
//!
//! This makes the folder on the disk; putting it on the server is the
//! operator's step. The packages go first and the manifest last: a
//! manifest is what makes a client look for a package.

use std::fs;
use std::io::Read as _;
use std::path::{Path, PathBuf};

use parties_update::feed::FeedFile;
use parties_update::manifest::{MAX_MANIFEST_LEN, MAX_PACKAGE_LEN};
use parties_update::release_files::read_package_name;
use parties_update::{Channel, Manifest, Package, ReleaseKey, ReleaseSecret, SignedAt, Version};
use sha2::{Digest as _, Sha256};

use crate::{ReleaseError, file, made_for};

/// What there is to say about a release beside its packages.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Terms {
    /// The channels it goes to.
    pub channels: Vec<Channel>,
    /// The newest version of the user's data its client can open.
    pub data: u32,
    /// The share of the users it is offered to, in percent.
    pub rollout: u8,
}

impl Terms {
    /// Whether the release is offered to nobody. That is how a release that
    /// is out is taken back.
    #[must_use]
    pub const fn offers_nothing(&self) -> bool {
        self.rollout == 0
    }

    /// Whether `version` may go where it is to go.
    fn check(&self, version: &Version) -> Result<(), ReleaseError> {
        if self.channels.is_empty() {
            return Err(ReleaseError::refused("name a channel"));
        }
        self.channels
            .iter()
            .try_for_each(|channel| check_channel(channel, version))
    }
}

/// Whether `version` may go to `channel` at all.
pub(crate) fn check_channel(channel: &Channel, version: &Version) -> Result<(), ReleaseError> {
    if *channel == Channel::Stable && !version.pre.is_empty() {
        return Err(ReleaseError::refused(format!(
            "{version} is a test version: it does not go to the stable channel"
        )));
    }
    Ok(())
}

/// Reads a share of the users in percent. There is one way to write each: the
/// release workflow knows a taking back by the text `0`.
pub(crate) fn parse_rollout(text: &str) -> Option<u8> {
    let percent = text.parse::<u8>().ok()?;
    (percent <= 100 && percent.to_string() == text).then_some(percent)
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

/// What the names and the bytes of `packages` say: the version they are of,
/// and what a manifest says about each, in the order of the platforms.
fn list(packages: &[PathBuf]) -> Result<(Version, Vec<Package>), ReleaseError> {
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
    listed.sort_by(|one, other| one.platform.cmp(&other.platform));
    Ok((version, listed))
}

/// Signs a release: writes the manifest of each channel into its folder in
/// `out`, with the packages beside it. Returns the manifests.
///
/// `signed` is now. Clients refuse a manifest that was signed before one
/// they know, so a manifest that is there already and is newer than now is
/// refused here: one of the two clocks was wrong.
///
/// # Errors
///
/// A [`ReleaseError`]; no manifest was written then.
pub fn sign(
    secret: &ReleaseSecret,
    terms: &Terms,
    signed: SignedAt,
    packages: &[PathBuf],
    out: &Path,
) -> Result<Vec<PathBuf>, ReleaseError> {
    let (version, listed) = list(packages)?;
    terms.check(&version)?;
    // Whatever got out can be taken back, a package that should never have
    // been signed above all.
    if !terms.offers_nothing() {
        for package in packages {
            made_for::check_package(package, &terms.channels)?;
        }
    }
    // Everything is made before anything is written.
    let mut sealed = Vec::new();
    for channel in &terms.channels {
        let path = manifest_path(out, channel)?;
        if let Some(earlier) = signed_before(&path, &secret.public())? {
            check_order(&path, earlier, signed)?;
        }
        let manifest = Manifest {
            channel: channel.clone(),
            signed,
            version: version.clone(),
            data: terms.data,
            rollout: terms.rollout,
            packages: listed.clone(),
        };
        let bytes = manifest
            .seal(secret)
            .map_err(|error| ReleaseError::refused(error.to_string()))?;
        sealed.push((path, bytes));
    }
    for channel in &terms.channels {
        put_beside(packages, &out.join(channel.as_str()))?;
    }
    let mut written = Vec::new();
    for (path, bytes) in sealed {
        fs::write(&path, bytes).map_err(file(&path))?;
        written.push(path);
    }
    // What a client will be told, read the way a client reads it.
    signed_packages(&secret.public(), out)?;
    Ok(written)
}

/// Takes back what is out: signs every manifest in the feed at `folder` again,
/// so that its release is offered to nobody. That needs the manifests alone:
/// whatever became of the packages, it can be done. Returns the manifests.
///
/// # Errors
///
/// A [`ReleaseError`]; no manifest was changed then.
pub fn take_back(
    secret: &ReleaseSecret,
    signed: SignedAt,
    folder: &Path,
) -> Result<Vec<PathBuf>, ReleaseError> {
    let mut sealed = Vec::new();
    for channel in channels_in(folder)? {
        let path = manifest_path(folder, &channel)?;
        let Some(manifest) = read_manifest(folder, &channel, &secret.public())? else {
            continue;
        };
        check_order(&path, manifest.signed, signed)?;
        let manifest = Manifest {
            signed,
            rollout: 0,
            ..manifest
        };
        let bytes = manifest
            .seal(secret)
            .map_err(|error| ReleaseError::refused(error.to_string()))?;
        sealed.push((path, bytes));
    }
    if sealed.is_empty() {
        return Err(no_manifest(folder));
    }
    let mut written = Vec::new();
    for (path, bytes) in sealed {
        fs::write(&path, bytes).map_err(file(&path))?;
        written.push(path);
    }
    Ok(written)
}

/// Refuses to sign at `signed` over the manifest at `path`, which was signed
/// at `earlier`, when that is later.
fn check_order(path: &Path, earlier: SignedAt, signed: SignedAt) -> Result<(), ReleaseError> {
    if earlier > signed {
        return Err(ReleaseError::refused(format!(
            "{} was signed at {earlier}, and the clock of this machine says {signed}: \
             clients would refuse the new one",
            path.display()
        )));
    }
    Ok(())
}

/// Where the manifest of `channel` is in the feed at `folder`.
fn manifest_path(folder: &Path, channel: &Channel) -> Result<PathBuf, ReleaseError> {
    place(folder, FeedFile::Manifest(channel))
}

/// Where `file` of the feed at `folder` is on the disk.
fn place(folder: &Path, file: FeedFile<'_>) -> Result<PathBuf, ReleaseError> {
    let path = file.path();
    let path = path.ok_or_else(|| ReleaseError::refused(format!("{file:?} has no place")))?;
    Ok(folder.join(path))
}

/// Copies `packages` into the folder of a channel, but for those that are
/// there: the share of the users is raised with the packages of the feed.
fn put_beside(packages: &[PathBuf], folder: &Path) -> Result<(), ReleaseError> {
    fs::create_dir_all(folder).map_err(file(folder))?;
    for path in packages {
        let Some(name) = path.file_name() else {
            continue;
        };
        let package = folder.join(name);
        let same = package.exists()
            && path.canonicalize().map_err(file(path))?
                == package.canonicalize().map_err(file(&package))?;
        if !same {
            fs::copy(path, &package).map_err(file(&package))?;
        }
    }
    Ok(())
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

/// The manifest of `channel` in the feed at `folder`, checked as a client
/// checks it. `None` when there is none.
pub(crate) fn read_manifest(
    folder: &Path,
    channel: &Channel,
    key: &ReleaseKey,
) -> Result<Option<Manifest>, ReleaseError> {
    let path = manifest_path(folder, channel)?;
    let length = match fs::metadata(&path) {
        Ok(known) => known.len(),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(file(&path)(error)),
    };
    if length > MAX_MANIFEST_LEN {
        return Err(ReleaseError::refused(format!(
            "{} is too long for a manifest",
            path.display()
        )));
    }
    let bytes = fs::read(&path).map_err(file(&path))?;
    let manifest = Manifest::open(&bytes, key)
        .map_err(|error| ReleaseError::refused(format!("{}: {error}", path.display())))?;
    if manifest.channel != *channel {
        return Err(ReleaseError::refused(format!(
            "{} is the manifest of another channel",
            path.display()
        )));
    }
    Ok(Some(manifest))
}

fn no_manifest(folder: &Path) -> ReleaseError {
    ReleaseError::refused(format!(
        "{} holds no folder of a channel with a manifest",
        folder.display()
    ))
}

/// The channels of the feed in `folder`: its folders with a manifest, in
/// the order of their names.
fn channels_in(folder: &Path) -> Result<Vec<Channel>, ReleaseError> {
    let mut channels = Vec::new();
    for entry in fs::read_dir(folder).map_err(file(folder))? {
        let path = entry.map_err(file(folder))?.path();
        if !path.is_dir() {
            continue;
        }
        let name = path.file_name().and_then(|name| name.to_str());
        let Some(channel) = name.and_then(Channel::parse) else {
            return Err(ReleaseError::refused(format!(
                "{} is not named like a channel",
                path.display()
            )));
        };
        if manifest_path(folder, &channel)?.exists() {
            channels.push(channel);
        }
    }
    channels.sort();
    Ok(channels)
}

/// Checks a feed on the disk as clients will: the manifests, and the packages
/// they name. And what no client can know: that each package was made for the
/// channel it is on. Returns what it found, in lines.
///
/// # Errors
///
/// A [`ReleaseError`] with the first thing that is wrong.
pub fn verify(key: &ReleaseKey, folder: &Path) -> Result<Vec<String>, ReleaseError> {
    let mut lines = Vec::new();
    for found in signed_packages(key, folder)? {
        made_for::check_package(&found.path, &[found.channel])?;
        lines.push(found.line);
    }
    Ok(lines)
}

/// A package of a feed on the disk.
struct SignedPackage {
    channel: Channel,
    path: PathBuf,
    /// What there is to say about it.
    line: String,
}

/// The packages of a feed on the disk, as clients find them: the manifest of
/// every channel there is signed by `key` and for that channel, and every
/// package it names is beside it with its size and its digest.
fn signed_packages(key: &ReleaseKey, folder: &Path) -> Result<Vec<SignedPackage>, ReleaseError> {
    let mut found = Vec::new();
    for channel in channels_in(folder)? {
        let Some(manifest) = read_manifest(folder, &channel, key)? else {
            continue;
        };
        for package in &manifest.packages {
            let path = place(folder, FeedFile::Package(&channel, &package.name))?;
            let (size, sha256) = measure(&path)?;
            if size > MAX_PACKAGE_LEN || (size, sha256) != (package.size, package.sha256) {
                return Err(ReleaseError::refused(format!(
                    "{} is not the file the manifest beside it was signed for",
                    path.display()
                )));
            }
            let line = format!(
                "{}: {} for {} to {} % ({}, {size} bytes), opens data {}, signed {}",
                channel,
                manifest.version,
                package.platform,
                manifest.rollout,
                package.name,
                manifest.data,
                manifest.signed
            );
            found.push(SignedPackage {
                channel: channel.clone(),
                path,
                line,
            });
        }
    }
    if found.is_empty() {
        return Err(no_manifest(folder));
    }
    Ok(found)
}

#[cfg(test)]
mod tests;
