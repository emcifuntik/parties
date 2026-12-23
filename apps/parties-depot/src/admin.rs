//! The page for managing channels: what it shows, for whoever came through
//! Cloudflare Access. [`page`] draws it.
//!
//! The numbers of files and bytes are counted from the list of R2 each time:
//! a count kept beside the files would be wrong after the first request that
//! was interrupted.

mod page;

use std::collections::{BTreeMap, BTreeSet};

use parties_update::Channel;
use parties_update::release_files::read_package_name;

use crate::answer::{Answer, Body, Keep, Refusal};
use crate::record::{FILES, Life, Part, Summary, read_file_key};
use crate::rules::AccessRules;
use crate::world::{Detail, MAX_LISTED, Trouble, World};
use crate::{Depot, Headers, Outcome};

/// The most parts of the list of files that are read for one page: forty
/// thousand objects. Beyond it the page says that it did not count all.
const MAX_PAGES: usize = 40;

/// What the page shows.
#[derive(Debug, Default)]
struct Overview {
    /// `stable` and `beta`, whether or not anything is there.
    everybody: Vec<Shown>,
    /// The features: the ones that are being deleted first, then the newest.
    features: Vec<Shown>,
    /// The names of deleted features.
    deleted: Vec<Channel>,
    /// Whether every file was counted.
    is_whole: bool,
}

/// A channel on the page.
#[derive(Debug)]
struct Shown {
    channel: Channel,
    /// `None` for one nothing was ever uploaded into.
    summary: Option<Summary>,
    contents: Contents,
}

/// What a channel holds.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Contents {
    versions: BTreeSet<String>,
    files: usize,
    bytes: u64,
}

impl<W: World> Depot<'_, W> {
    /// The page.
    pub(crate) async fn admin(&self, headers: &Headers) -> Outcome<W> {
        self.admit_person(headers).await?;
        let overview = self.look_around().await?;
        let nonce = self.world.new_name()?;
        let repository = self.config.github.as_ref();
        let repository = repository.map_or("", |rules| &rules.repository);
        let text = page::draw(&overview, repository, &nonce);
        let body = Body::Bytes(text.into_bytes());
        let policy = page::policy(&nonce);
        Ok(
            Answer::new(200, Keep::Private, "text/html; charset=utf-8", body)
                .with("Content-Security-Policy", policy)
                .with("X-Frame-Options", "DENY")
                .with("Referrer-Policy", "same-origin"),
        )
    }

    /// Lets in whoever comes with a token of Cloudflare Access.
    pub(crate) async fn admit_person(&self, headers: &Headers) -> Result<&AccessRules, Refusal> {
        let rules = self.needs(&self.config.access)?;
        let token = headers
            .access
            .as_deref()
            .ok_or_else(|| Refusal::unknown_sender("this is behind Cloudflare Access"))?;
        self.admit(token, rules).await?;
        Ok(rules)
    }

    async fn look_around(&self) -> Result<Overview, Trouble> {
        let channels = self.list_channels().await?;
        let (mut contents, is_whole) = self.count_files().await?;
        let mut overview = Overview {
            is_whole,
            ..Overview::default()
        };
        let mut found: BTreeMap<String, Summary> = channels
            .into_iter()
            .map(|(channel, summary)| (channel.to_string(), summary))
            .collect();
        for channel in [Channel::Stable, Channel::Beta] {
            overview.everybody.push(Shown {
                summary: found.remove(channel.as_str()),
                contents: contents.remove(channel.as_str()).unwrap_or_default(),
                channel,
            });
        }
        for (name, summary) in found {
            let Some(channel) = Channel::parse(&name) else {
                continue;
            };
            let contents = contents.remove(&name).unwrap_or_default();
            // Files under a deleted name: a release that is not published
            // yet, or never will be.
            let is_deleted = summary.life == Life::Deleted && !summary.is_half_deleted();
            if is_deleted && contents.files == 0 {
                overview.deleted.push(channel);
                continue;
            }
            overview.features.push(Shown {
                channel,
                summary: Some(summary),
                contents,
            });
        }
        overview.features.sort_by(|one, other| {
            let key = |shown: &Shown| {
                let summary = shown.summary.as_ref();
                let goes = summary.is_some_and(Summary::is_half_deleted);
                let release = summary.and_then(|summary| summary.release.as_ref());
                // `2026-12-22T10:20:30Z` is in the order of the time.
                (goes, release.map(|release| release.signed.clone()))
            };
            key(other).cmp(&key(one))
        });
        Ok(overview)
    }

    /// What each channel holds, by its name, and whether that is all.
    async fn count_files(&self) -> Result<(BTreeMap<String, Contents>, bool), Trouble> {
        let mut counted: BTreeMap<String, Contents> = BTreeMap::new();
        let mut from = None;
        for _ in 0..MAX_PAGES {
            let page = self
                .world
                .list(FILES, from.as_deref(), MAX_LISTED, Detail::Size)
                .await?;
            for object in &page.objects {
                let Some((channel, part, name)) = read_file_key(&object.key) else {
                    continue;
                };
                let contents = counted.entry(channel.to_owned()).or_default();
                match part {
                    Part::Bytes => contents.bytes += object.size,
                    Part::Name => {
                        contents.files += 1;
                        if let Some((version, _)) = read_package_name(name) {
                            contents.versions.insert(version.to_string());
                        }
                    }
                }
            }
            from = page.next;
            if from.is_none() {
                return Ok((counted, true));
            }
        }
        Ok((counted, false))
    }
}
