//! What follows a change of a channel: the copies in KV and the cache.
//!
//! KV holds the last manifest of each channel and the last list of features.
//! They are read **only when R2 does not answer**: another place on the
//! network may see the copy before the last one for a while, and nothing old
//! may come back in this way while all is well.
//!
//! KV has no conditions, so a slow request could put an old copy in the
//! place of a new one. Therefore whoever writes a copy looks at R2 again
//! afterwards, and writes once more when it is not what the copy was made
//! from: the last one to write saw the newest state.

use parties_update::Channel;
use parties_update::features::{self, Feature, MAX_FEATURES};

use crate::Depot;
use crate::record::{CHANNELS, ChannelRecord, Life, Owed, Summary};
use crate::world::{Detail, MAX_LISTED, Trouble, When, World};

/// The copy of the list of features.
pub const FEATURES_COPY: &str = "features";

/// How often a copy is written anew when R2 changes meanwhile. Whoever
/// changes it writes the copy as well, so more only makes work.
const RENEWALS: usize = 4;

/// The most parts of a list that are read: there are at most
/// [`MAX_FEATURES`] features and [`MAX_DELETED`] marks, and with their
/// summaries R2 may put less than a thousand into a part.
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

/// The paths of everything that was answered about a channel. All of it goes
/// with every change: a package that was not there a moment ago is "not
/// found" for a minute, and one of a deleted feature may have had the same
/// name and other bytes.
#[must_use]
pub fn everything_of(channel: &Channel) -> Vec<String> {
    vec![format!("/client/{channel}/"), "/client/features".to_owned()]
}

impl<W: World> Depot<'_, W> {
    /// Does what `record` owes, which was just written or read with this
    /// ETag, and writes down what is done. Returns what is still owed.
    pub(crate) async fn settle(
        &self,
        channel: &Channel,
        record: ChannelRecord,
        etag: String,
    ) -> Owed {
        let owed = self.follow(channel, record.owed).await;
        if owed != record.owed {
            let settled = ChannelRecord { owed, ..record };
            let when = When::Unchanged(etag);
            // Where that does not work, or the channel has changed since, the
            // next one who may does it once more.
            let _ = self.write_channel(channel, &settled, &when).await;
        }
        owed
    }

    /// Does what is owed, and returns what still is.
    pub(crate) async fn follow(&self, channel: &Channel, owed: Owed) -> Owed {
        Owed {
            copies: owed.copies && self.renew_copies(channel).await != Ok(true),
            cache: owed.cache && !self.world.purge(&everything_of(channel)).await,
        }
    }

    /// Makes the copies anew that a channel is in. `false` when R2 changed
    /// again and again.
    async fn renew_copies(&self, channel: &Channel) -> Result<bool, Trouble> {
        let is_renewed = self.renew_manifest(channel).await?;
        Ok(is_renewed && (!channel.is_feature() || self.renew_features().await?))
    }

    async fn renew_manifest(&self, channel: &Channel) -> Result<bool, Trouble> {
        let key = manifest_copy(channel);
        // A channel that goes has no manifest any more.
        let read = async || {
            let read = self.read_channel(channel).await?;
            Ok(read.and_then(|read| read.record.manifest))
        };
        let mut manifest = read().await?;
        for _ in 0..RENEWALS {
            match &manifest {
                Some(manifest) => self.world.put_copy(&key, manifest.as_bytes()).await?,
                None => self.world.remove_copy(&key).await?,
            }
            let now = read().await?;
            if now == manifest {
                return Ok(true);
            }
            manifest = now;
        }
        Ok(false)
    }

    async fn renew_features(&self) -> Result<bool, Trouble> {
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
                .list(CHANNELS, from.as_deref(), MAX_LISTED, Detail::Summary)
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
