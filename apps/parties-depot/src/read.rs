//! The feed: what clients and people read.

use parties_update::Channel;
use serde::Serialize;

use crate::answer::{Answer, Body, Keep, Refusal};
use crate::copies::{FEATURES_COPY, manifest_copy};
use crate::record::{ChannelRecord, FileRecord, Folder, Life, Release, ReleasedPackage};
use crate::world::{Trouble, World};
use crate::{Depot, Outcome, ReadChannel, SHA256_HEADER};

/// The type of what a program reads or a person saves.
const BYTES: &str = "application/octet-stream";
const TEXT: &str = "text/plain; charset=utf-8";
const JSON: &str = "application/json";

/// The form of `releases.json`. It changes when a reader of the one before
/// could not read the new one.
pub const RELEASES_FORM: u32 = 1;

/// `releases.json`: what was published on a channel, the release whose
/// manifest was signed last first, at most
/// [`MAX_RELEASES`](crate::record::MAX_RELEASES).
#[derive(Debug, Serialize)]
pub struct Releases<'r> {
    /// [`RELEASES_FORM`].
    pub form: u32,
    /// The channel.
    pub channel: &'r str,
    /// The releases.
    pub releases: Vec<ListedRelease<'r>>,
}

/// A release in `releases.json`.
#[derive(Debug, Serialize)]
pub struct ListedRelease<'r> {
    /// The version.
    pub version: &'r str,
    /// When its last manifest was signed: `2026-12-22T10:20:30Z`.
    pub signed: &'r str,
    /// The share of the installations it is offered to, in percent. 0: it
    /// was taken back.
    pub rollout: u8,
    /// The commit it was built from.
    pub commit: &'r str,
    /// Its packages, in the order of the platforms.
    pub packages: Vec<ListedPackage<'r>>,
}

/// A package in `releases.json`.
#[derive(Debug, Serialize)]
pub struct ListedPackage<'r> {
    /// The platform, as [`parties_update::manifest::PLATFORM`] names it.
    pub platform: &'r str,
    /// The name of the file.
    pub name: &'r str,
    /// Its size, in bytes.
    pub size: u64,
    /// Its SHA-256, in hexadecimal.
    pub sha256: &'r str,
    /// Where it is, on this Depot.
    pub path: String,
}

impl<'r> Releases<'r> {
    fn new(channel: &'r Channel, releases: &'r [Release]) -> Self {
        let package = |package: &'r ReleasedPackage| ListedPackage {
            platform: &package.platform,
            name: &package.name,
            size: package.size,
            sha256: &package.sha256,
            path: file_path(channel, &package.name),
        };
        let release = |release: &'r Release| ListedRelease {
            version: &release.version,
            signed: &release.signed,
            rollout: release.rollout,
            commit: &release.commit,
            packages: release.packages.iter().map(package).collect(),
        };
        Self {
            form: RELEASES_FORM,
            channel: channel.as_str(),
            releases: releases.iter().map(release).collect(),
        }
    }
}

fn file_path(channel: &Channel, name: &str) -> String {
    format!("/client/{channel}/{name}")
}

/// The record of a channel that is there: 404 for one that never was, 410
/// for one that was deleted or is being deleted.
fn live(read: Option<ReadChannel>) -> Result<ChannelRecord, Refusal> {
    let record = read.ok_or_else(Refusal::not_found)?.record;
    match record.life {
        Life::Live => Ok(record),
        Life::Deleting | Life::Deleted => Err(Refusal::gone()),
    }
}

impl<W: World> Depot<'_, W> {
    /// The list of features: always there, if only with its first line.
    pub(crate) async fn features(&self) -> Outcome<W> {
        match self.list_features().await {
            Ok(list) => {
                let body = Body::Bytes(list.into_bytes());
                Ok(Answer::new(200, Keep::QuarterHour, TEXT, body))
            }
            Err(Trouble) => self.stand_by(FEATURES_COPY).await,
        }
    }

    /// Answers with a copy, because R2 does not answer. For a moment only:
    /// it may be an old one.
    async fn stand_by(&self, key: &str) -> Outcome<W> {
        self.world.log("R2 did not answer: the copy is read");
        let copy = self.world.copy(key).await?.ok_or(Trouble)?;
        Ok(Answer::new(200, Keep::Briefly, TEXT, Body::Bytes(copy)))
    }

    /// The manifest of a channel, byte for byte.
    pub(crate) async fn manifest(&self, channel: &Channel) -> Outcome<W> {
        let Ok(read) = self.read_channel(channel).await else {
            return self.stand_by(&manifest_copy(channel)).await;
        };
        let manifest = live(read)?.manifest.ok_or_else(Refusal::not_found)?;
        let body = Body::Bytes(manifest.into_bytes());
        Ok(Answer::new(200, Keep::QuarterHour, TEXT, body))
    }

    /// A file of a channel. `only_its_size`: the bytes are not wanted.
    pub(crate) async fn file(
        &self,
        channel: &Channel,
        name: &str,
        only_its_size: bool,
    ) -> Outcome<W> {
        let record = self.channel(channel).await?;
        let read = self.read_file(&record.folder(channel), name).await?;
        let (file, _) = read.ok_or_else(Refusal::not_found)?;
        let body = if only_its_size {
            Body::Empty
        } else {
            let opened = self.world.open(&file.bytes).await?;
            Body::File(opened.ok_or_else(Refusal::not_found)?)
        };
        let keep = if record.has_published(name, &file) {
            Keep::Day
        } else {
            Keep::Never
        };
        Ok(Answer::new(200, keep, BYTES, body)
            .with("Content-Length", file.size.to_string())
            .with("Content-Disposition", "attachment")
            .with("ETag", format!("\"{}\"", file.sha256))
            .with(SHA256_HEADER, file.sha256))
    }

    /// What was published on a channel.
    pub(crate) async fn releases(&self, channel: &Channel) -> Outcome<W> {
        let record = self.channel(channel).await?;
        let releases = Releases::new(channel, &record.releases);
        let text = self.write_out(&releases)?;
        let body = Body::Bytes(text.into_bytes());
        Ok(Answer::new(200, Keep::QuarterHour, JSON, body))
    }

    /// Leads to the newest package for a platform. For people and the
    /// website; the updater follows no redirect and goes by the manifest.
    pub(crate) async fn latest(&self, channel: &Channel, platform: &str) -> Outcome<W> {
        let record = self.channel(channel).await?;
        let package = record.latest(platform).ok_or_else(Refusal::not_found)?;
        let path = file_path(channel, &package.name);
        Ok(Answer::new(302, Keep::QuarterHour, TEXT, Body::Empty).with("Location", path))
    }

    /// The record of a channel for whoever reads.
    async fn channel(&self, channel: &Channel) -> Result<ChannelRecord, Refusal> {
        live(self.read_channel(channel).await?)
    }

    /// Reads the record of a file, with its ETag.
    pub(crate) async fn read_file(
        &self,
        folder: &Folder,
        name: &str,
    ) -> Result<Option<(FileRecord, String)>, Trouble> {
        let key = folder.file_key(name);
        let Some(small) = self.world.read(&key).await? else {
            return Ok(None);
        };
        Ok(Some((self.parse(&key, &small.bytes)?, small.etag)))
    }
}
