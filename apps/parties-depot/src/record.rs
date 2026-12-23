//! What is kept in R2, and under which keys.
//!
//! ```text
//! channels/<channel>                      ChannelRecord: the manifest, the releases, whether it was deleted
//! files/<channel>/<n>/names/<name>        FileRecord: which bytes a name stands for, and whether it was published
//! files/<channel>/<n>/bytes/<name>/<new>  the bytes of an upload, never written twice
//! ```
//!
//! `<n>` is how often the channel was deleted. Files that come after a
//! deletion are in another folder than the ones it removes, so a deletion
//! that is late can never take them.
//!
//! Both records are written on the condition that they are still what was
//! read. That one rule closes the races ([`crate::publish`],
//! [`crate::upload`], [`crate::delete`]). The ETag of R2 is a digest of the
//! bytes, so whoever wants another request to notice has to change some.

use parties_update::features::Feature;
use parties_update::{Channel, FeatureName, Manifest, SignedAt, Version, hex, parse_version};
use serde::{Deserialize, Serialize};

use crate::rules::Run;

/// The most releases of a channel that are remembered, and that
/// `releases.json` lists. The packages of older ones stay where they are.
pub const MAX_RELEASES: usize = 30;

/// Where the records of the channels are.
pub const CHANNELS: &str = "channels/";

/// Where the files of the channels are.
pub const FILES: &str = "files/";

/// The key of the record of a channel.
#[must_use]
pub fn channel_key(channel: &Channel) -> String {
    format!("{CHANNELS}{channel}")
}

/// Where the files of a channel are.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Folder {
    channel: String,
    /// How often the channel was deleted before these files came.
    number: u32,
}

impl Folder {
    /// The key of the record of a file.
    #[must_use]
    pub fn file_key(&self, name: &str) -> String {
        format!("{}{}/names/{name}", self.all(), self.number)
    }

    /// The key of the bytes of an upload. `new_name` is one nobody had
    /// before.
    #[must_use]
    pub fn bytes_key(&self, name: &str, new_name: &str) -> String {
        format!("{}{}/bytes/{name}/{new_name}", self.all(), self.number)
    }

    /// What the keys of this folder and of every other one of the channel
    /// start with.
    #[must_use]
    pub fn all(&self) -> String {
        format!("{FILES}{}/", self.channel)
    }

    /// Whether `key` is in this folder or in one from before it.
    #[must_use]
    pub fn reaches(&self, key: &str) -> bool {
        let rest = key.strip_prefix(&self.all());
        let number = rest.and_then(|rest| rest.split('/').next()?.parse::<u32>().ok());
        number.is_some_and(|number| number <= self.number)
    }
}

/// What an object among the files of a channel is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Part {
    /// The record of a file.
    Name,
    /// The bytes of one.
    Bytes,
}

/// Reads the key of such an object: the channel, what it is, and the name of
/// the file.
#[must_use]
pub fn read_file_key(key: &str) -> Option<(&str, Part, &str)> {
    let mut parts = key.strip_prefix(FILES)?.split('/');
    let (channel, _, part, name) = (parts.next()?, parts.next()?, parts.next()?, parts.next()?);
    let part = match part {
        "names" => Part::Name,
        "bytes" => Part::Bytes,
        _ => return None,
    };
    Some((channel, part, name))
}

/// Whether a channel is there.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Life {
    /// It is.
    Live,
    /// It is being deleted: some of its files may be there still.
    Deleting,
    /// It was deleted. The record is the mark that says so.
    Deleted,
}

/// What has to follow a change of a channel and is not done yet. The next try
/// of the release workflow, or of the person who deletes, does this and
/// nothing else.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Owed {
    /// The copies in KV are to be made anew.
    pub copies: bool,
    /// The cache is to be emptied.
    pub cache: bool,
}

impl Owed {
    /// Everything: right after a change.
    pub const ALL: Self = Self {
        copies: true,
        cache: true,
    };

    /// Whether all of it is done.
    #[must_use]
    pub const fn is_nothing(self) -> bool {
        !self.copies && !self.cache
    }
}

/// A package of a release.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReleasedPackage {
    /// The platform it is for.
    pub platform: String,
    /// The name of the file.
    pub name: String,
    /// Its size, in bytes.
    pub size: u64,
    /// Its SHA-256, in hexadecimal.
    pub sha256: String,
}

/// A release that was published, as its last manifest has it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Release {
    /// The version.
    pub version: String,
    /// When the manifest was signed.
    pub signed: String,
    /// The share of the installations it is offered to, in percent.
    pub rollout: u8,
    /// The commit it was built from.
    pub commit: String,
    /// The number of the run that uploaded it.
    pub run: String,
    /// Its packages.
    pub packages: Vec<ReleasedPackage>,
}

/// What is known about a channel.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChannelRecord {
    /// Whether it is there.
    pub life: Life,
    /// How often it was deleted.
    pub deletions: u32,
    /// The manifest that is published, byte for byte: it is ASCII.
    pub manifest: Option<String>,
    /// When the newest manifest there ever was here was signed. It outlives
    /// the channel: a manifest that was replaced does not come back with a
    /// new channel of the old name.
    pub signed: Option<String>,
    /// The releases, the one whose manifest was signed last first.
    pub releases: Vec<Release>,
    /// What this state of the channel still needs.
    pub owed: Owed,
    /// The name the last upload gave itself that took the place of a file a
    /// publication had claimed. It makes the record another one than every
    /// one before it, and than the one of an upload that comes at the same
    /// time: [`crate::upload`].
    pub replaced: Option<String>,
}

impl ChannelRecord {
    /// A channel something was uploaded into, and nothing published.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            life: Life::Live,
            deletions: 0,
            manifest: None,
            signed: None,
            releases: Vec::new(),
            owed: Owed {
                copies: false,
                cache: false,
            },
            replaced: None,
        }
    }

    /// The mark of a channel that goes, or went.
    #[must_use]
    pub fn mark(&self, life: Life) -> Self {
        Self {
            life,
            deletions: self.deletions + u32::from(life == Life::Deleted),
            signed: self.signed.clone(),
            owed: Owed::ALL,
            replaced: self.replaced.clone(),
            ..Self::new()
        }
    }

    /// Where the files of `channel`, whose record this is, are now.
    #[must_use]
    pub fn folder(&self, channel: &Channel) -> Folder {
        Folder {
            channel: channel.to_string(),
            number: self.deletions,
        }
    }

    /// When the newest manifest was signed.
    #[must_use]
    pub fn signed(&self) -> Option<SignedAt> {
        self.signed.as_deref().and_then(SignedAt::parse)
    }

    /// The channel after `manifest` was published, whose bytes are `text`
    /// and whose packages `run` uploaded.
    #[must_use]
    pub fn published(&self, manifest: &Manifest, text: &str, run: &Run) -> Self {
        let version = manifest.version.to_string();
        let packages = manifest.packages.iter().map(|package| ReleasedPackage {
            platform: package.platform.clone(),
            name: package.name.clone(),
            size: package.size,
            sha256: hex::encode(&package.sha256),
        });
        let release = Release {
            version: version.clone(),
            signed: manifest.signed.to_string(),
            rollout: manifest.rollout,
            commit: run.commit.clone(),
            run: run.number.clone(),
            packages: packages.collect(),
        };
        let earlier = self.releases.iter().filter(|one| one.version != version);
        Self {
            life: Life::Live,
            deletions: self.deletions,
            manifest: Some(text.to_owned()),
            signed: Some(manifest.signed.to_string()),
            releases: core::iter::once(release)
                .chain(earlier.cloned())
                .take(MAX_RELEASES)
                .collect(),
            owed: Owed::ALL,
            replaced: self.replaced.clone(),
        }
    }

    /// Whether a file is a package of one of the [`Self::releases`].
    #[must_use]
    pub fn names(&self, file: &str) -> bool {
        self.packages().any(|package| package.name == file)
    }

    /// The packages of the [`Self::releases`].
    pub fn packages(&self) -> impl Iterator<Item = &ReleasedPackage> {
        self.releases.iter().flat_map(|release| &release.packages)
    }

    /// Whether `file`, which has the name `name` here, was published. That
    /// is said by this record, and by the file's own only when its release
    /// is not among the [`Self::releases`] any more: a publication that ended
    /// half way published nothing.
    #[must_use]
    pub fn has_published(&self, name: &str, file: &FileRecord) -> bool {
        file.published || self.names(name)
    }

    /// The package for `platform` of the newest release that is offered to
    /// anybody.
    #[must_use]
    pub fn latest(&self, platform: &str) -> Option<&ReleasedPackage> {
        let offered = self.releases.iter().filter(|release| release.rollout > 0);
        offered
            .flat_map(|release| &release.packages)
            .find(|package| package.platform == platform)
    }

    /// What the list of all channels says about this one.
    #[must_use]
    pub fn summary(&self) -> Summary {
        Summary {
            life: self.life,
            owed: self.owed,
            release: self.releases.first().map(|release| ReleaseSummary {
                version: release.version.clone(),
                signed: release.signed.clone(),
                rollout: release.rollout,
                commit: release.commit.clone(),
                platforms: release
                    .packages
                    .iter()
                    .map(|package| package.platform.clone())
                    .collect(),
            }),
        }
    }
}

impl Default for ChannelRecord {
    fn default() -> Self {
        Self::new()
    }
}

/// What the list of all channels says about one. It is written with the
/// record, so that one request to R2 answers for all of them.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Summary {
    /// Whether it is there.
    pub life: Life,
    /// What it still needs.
    pub owed: Owed,
    /// The release whose manifest is published.
    pub release: Option<ReleaseSummary>,
}

/// The release of a [`Summary`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReleaseSummary {
    /// The version.
    pub version: String,
    /// When its manifest was signed.
    pub signed: String,
    /// The share of the installations it is offered to, in percent.
    pub rollout: u8,
    /// The commit it was built from.
    pub commit: String,
    /// The platforms it has a package for.
    pub platforms: Vec<String>,
}

impl Summary {
    /// Whether the deletion of the channel was begun and is not done, up to
    /// the copies and the cache.
    #[must_use]
    pub fn is_half_deleted(&self) -> bool {
        match self.life {
            Life::Live => false,
            Life::Deleting => true,
            Life::Deleted => !self.owed.is_nothing(),
        }
    }

    /// What the list of features says about the feature `name`: `None` when
    /// it has nothing for whoever chooses it now. A feature whose release
    /// was taken back is left out: a client that chose it would wait for a
    /// build that is offered to nobody. Whoever is on it already stays on
    /// it, by its manifest.
    #[must_use]
    pub fn as_feature(&self, name: &FeatureName) -> Option<Feature> {
        let release = self.release.as_ref()?;
        let is_offered = self.life == Life::Live && release.rollout > 0;
        let version: Version = parse_version(&release.version)?;
        is_offered.then_some(Feature {
            name: name.clone(),
            version,
            signed: SignedAt::parse(&release.signed)?,
            platforms: release.platforms.clone(),
        })
    }
}

/// What is known about a file.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileRecord {
    /// Its SHA-256, in hexadecimal. R2 checked it.
    pub sha256: String,
    /// Its size, in bytes.
    pub size: u64,
    /// The commit it was built from.
    pub commit: String,
    /// The number of the run that uploaded it.
    pub run: String,
    /// Whether it was published with a release that is not among the ones
    /// of the channel's record any more: [`ChannelRecord::has_published`].
    pub published: bool,
    /// The last publication that was about to name it, by a name nobody else
    /// has. It is there to be another record then: [`crate::upload`].
    pub claimed: Option<String>,
    /// The key of the bytes.
    pub bytes: String,
}
