//! The copies in KV: the manifest of each channel and the list of features.
//! They are there to be read quickly everywhere, are made from R2 and may be
//! lost at any time.
//!
//! KV has no conditions, so a slow request could put an old copy in the
//! place of a new one. Therefore whoever writes a copy looks at R2 again
//! afterwards, and writes once more when it is not what the copy was made
//! from: the last one to write saw the newest state.

use parties_update::Channel;
use parties_update::features::{self, Feature, MAX_FEATURES};

use crate::record::{CHANNELS, Life, Summary};
use crate::world::{MAX_LISTED, Trouble, World};
use crate::{Depot, ReadChannel};

/// The copy of the list of features.
pub const FEATURES_COPY: &str = "features";

/// How often a copy is written anew when R2 changes meanwhile. Whoever
/// changes it writes the copy as well, so more only makes work.
const RENEWALS: usize = 4;

/// The most parts of a list that are read: there are at most
/// [`MAX_FEATURES`] features and [`MAX_DELETED`] marks, and R2 may put less
/// than a thousand into a part.
const MAX_PAGES: usize = 20;

/// The most names of deleted features that are kept. At the bound no other
/// feature can be deleted until the operator removes marks by hand: to
/// forget one by itself would turn "gone" into "not found", and whoever is
/// still on that feature would wait for ever.
pub const MAX_DELETED: usize = 500;

/// The key of the copy of a manifest.
#[must_use]
pub fn manifest_copy(channel: &Channel) -> String {
    format!("manifest/{channel}")
}

fn etag(read: &Option<ReadChannel>) -> Option<&str> {
    read.as_ref().map(|read| &*read.etag)
}

/// The paths of what a published manifest changes.
#[must_use]
pub fn changed_by_a_release(channel: &Channel) -> Vec<String> {
    let names = ["manifest", "releases.json", "latest/"];
    let paths = names.map(|name| format!("/client/{channel}/{name}"));
    let list = "/client/features".to_owned();
    paths.into_iter().chain([list]).collect()
}

impl<W: World> Depot<'_, W> {
    /// Makes the copy of a manifest anew. `false` when it did not work: the
    /// copy may be an old one then, until it runs out.
    pub(crate) async fn renew_manifest(&self, channel: &Channel) -> bool {
        self.try_renew_manifest(channel).await == Ok(true)
    }

    async fn try_renew_manifest(&self, channel: &Channel) -> Result<bool, Trouble> {
        let key = manifest_copy(channel);
        let mut read = self.read_channel(channel).await?;
        for _ in 0..RENEWALS {
            // A channel that goes has no manifest any more.
            let manifest = read.as_ref().and_then(|read| read.record.manifest.as_ref());
            match manifest {
                Some(manifest) => self.world.put_copy(&key, manifest.as_bytes()).await?,
                None => self.world.remove_copy(&key).await?,
            }
            let now = self.read_channel(channel).await?;
            if etag(&now) == etag(&read) {
                return Ok(true);
            }
            read = now;
        }
        Ok(false)
    }

    /// Makes the copy of the list of features anew. As
    /// [`Self::renew_manifest`].
    pub(crate) async fn renew_features(&self) -> bool {
        self.try_renew_features().await == Ok(true)
    }

    async fn try_renew_features(&self) -> Result<bool, Trouble> {
        let mut list = self.list_features().await?;
        for _ in 0..RENEWALS {
            self.world.put_copy(FEATURES_COPY, list.as_bytes()).await?;
            let now = self.list_features().await?;
            if now == list {
                return Ok(true);
            }
            list = now;
        }
        Ok(false)
    }

    /// The text of the list of features, from R2.
    pub(crate) async fn list_features(&self) -> Result<String, Trouble> {
        let channels = self.list_channels().await?;
        let mut features: Vec<Feature> = channels
            .iter()
            .filter_map(|(channel, summary)| match channel {
                Channel::Feature(name) => summary.as_feature(name),
                _ => None,
            })
            .collect();
        // Two uploads at once may have made one more than there may be: the
        // newest ones are listed.
        features.sort_by_key(|feature| core::cmp::Reverse(feature.signed));
        features.truncate(MAX_FEATURES);
        features::write(&features).map_err(|error| {
            self.world.log(&format!("no list of features: {error}"));
            Trouble
        })
    }

    /// Every channel there is a record of, with its summary, in the order of
    /// the names.
    pub(crate) async fn list_channels(&self) -> Result<Vec<(Channel, Summary)>, Trouble> {
        let mut channels = Vec::new();
        let mut from = None;
        for _ in 0..MAX_PAGES {
            let page = self
                .world
                .list(CHANNELS, from.as_deref(), MAX_LISTED)
                .await?;
            for listed in page.objects {
                let name = listed.key.strip_prefix(CHANNELS).unwrap_or_default();
                let Some(channel) = Channel::parse(name) else {
                    self.world.log(&format!("{} is no channel", listed.key));
                    continue;
                };
                // One that cannot be read is in the log, and does not take
                // the others away.
                let summary = listed.summary.unwrap_or_default();
                if let Ok(summary) = self.parse(&listed.key, summary.as_bytes()) {
                    channels.push((channel, summary));
                }
            }
            from = page.next;
            if from.is_none() {
                return Ok(channels);
            }
        }
        self.world.log("there are more channels than there may be");
        Err(Trouble)
    }

    /// Whether one more feature can be made.
    pub(crate) async fn has_room_for_a_feature(&self) -> Result<bool, Trouble> {
        Ok(self.count_features(|life| life == Life::Live).await? < MAX_FEATURES)
    }

    /// Whether the mark of one more deleted feature can be kept.
    pub(crate) async fn has_room_for_a_mark(&self) -> Result<bool, Trouble> {
        Ok(self.count_features(|life| life != Life::Live).await? < MAX_DELETED)
    }

    async fn count_features(&self, counts: impl Fn(Life) -> bool) -> Result<usize, Trouble> {
        let channels = self.list_channels().await?;
        let counted = channels
            .iter()
            .filter(|(channel, summary)| channel.is_feature() && counts(summary.life));
        Ok(counted.count())
    }
}
