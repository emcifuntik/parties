//! One check for an update, from the manifest to a verified file. Blocks:
//! the client runs it on a thread that may.

use semver::Version;

use crate::channel::{Channel, FeatureName};
use crate::choice::{Decision, Installation, decide};
use crate::feed::{Feed, FeedError, FeedFile, read_small};
use crate::key::ReleaseKey;
use crate::manifest::{MAX_MANIFEST_LEN, Manifest, ManifestError};
use crate::signed_at::SignedAt;
use crate::staging::{StageError, Staged, Staging};

/// Why a check came to no answer. What was staged before stays.
#[derive(Debug, thiserror::Error)]
pub enum CheckError {
    /// The feed.
    #[error(transparent)]
    Feed(#[from] FeedError),
    /// The feed says that the feature that was asked for was there and is
    /// gone: it was deleted. Its users go back to `stable` or `beta`
    /// ([`crate::channel::Follows::without_feature`]).
    #[error("the feature {0} is not on the feed any more")]
    FeatureGone(FeatureName),
    /// The manifest.
    #[error(transparent)]
    Manifest(#[from] ManifestError),
    /// The manifest is the one of another channel.
    #[error("the update manifest is of another channel")]
    WrongChannel,
    /// It was signed before one this installation took already: the feed
    /// hands out what was replaced.
    #[error("the update manifest of {offered} is older than the one of {newest} seen before")]
    Replayed {
        /// When the refused one was signed.
        offered: SignedAt,
        /// When the newest one that was taken was signed.
        newest: SignedAt,
    },
    /// The package.
    #[error(transparent)]
    Stage(#[from] StageError),
}

/// What a check found.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Found {
    /// Nothing newer for this platform.
    UpToDate,
    /// A version whose rollout has not reached this installation.
    HeldBack(Version),
    /// A version that could not open the data that is here.
    DataTooNew(Version),
    /// A version to install, verified and on the disk.
    Ready(Staged),
}

/// Who checks, and where.
pub struct Checker<'a> {
    /// The feed.
    pub feed: &'a dyn Feed,
    /// Whose manifests count.
    pub key: &'a ReleaseKey,
    /// Where a download goes.
    pub staging: &'a Staging,
    /// The installation the check is for.
    pub installation: &'a Installation,
}

impl Checker<'_> {
    /// Looks at the manifest of `channel` and fetches what it offers.
    /// `downloading` is told the version that is being fetched, again and
    /// again while its bytes arrive; when it says `false` the check stops.
    ///
    /// Only the word that a feature is gone makes it so
    /// ([`FeedError::is_gone`]). `stable` and `beta` never are: a feed that
    /// does not have them is in trouble, as with every other failure.
    ///
    /// A version that was offered before and is no longer (the release was
    /// taken back) leaves the disk.
    ///
    /// # Errors
    ///
    /// A [`CheckError`]; what an earlier check staged is still there then.
    pub fn check(
        &self,
        channel: &Channel,
        downloading: &dyn Fn(&Version) -> bool,
    ) -> Result<Found, CheckError> {
        let file = match read_small(self.feed, FeedFile::Manifest(channel), MAX_MANIFEST_LEN) {
            Ok(file) => file,
            Err(error) => {
                return Err(match channel {
                    Channel::Feature(name) if error.is_gone() => {
                        CheckError::FeatureGone(name.clone())
                    }
                    _ => error.into(),
                });
            }
        };
        let manifest = Manifest::open(&file, self.key)?;
        if manifest.channel != *channel {
            return Err(CheckError::WrongChannel);
        }
        // Not after the decision: one that offers nothing (a release that
        // was taken back) counts as well.
        self.staging
            .accept(channel, manifest.signed)
            .map_err(StageError::Disk)?
            .map_err(|newest| CheckError::Replayed {
                offered: manifest.signed,
                newest,
            })?;
        let package = match decide(&manifest, self.installation) {
            Decision::Update(package) => package,
            Decision::HeldBack => {
                self.staging.keep_only(None);
                return Ok(Found::HeldBack(manifest.version));
            }
            Decision::DataTooNew => {
                self.staging.keep_only(None);
                return Ok(Found::DataTooNew(manifest.version));
            }
            Decision::NotNewer | Decision::NoPackage => {
                self.staging.keep_only(None);
                return Ok(Found::UpToDate);
            }
        };
        self.staging.keep_only(Some(&manifest.version));
        if let Some(staged) = self.staging.find(&manifest.version, package) {
            return Ok(Found::Ready(staged));
        }
        let mut source = self.feed.open(FeedFile::Package(channel, &package.name))?;
        let staged = self
            .staging
            .receive(&manifest.version, package, &mut *source, &|| {
                downloading(&manifest.version)
            })?;
        Ok(Found::Ready(staged))
    }
}

#[cfg(test)]
mod tests;
