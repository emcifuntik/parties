//! What the window knows about updates: the Updates card of the App and
//! notifications page, and the dialog of features it opens.

use parties_update::FeatureName;

use crate::msg;

/// What the window knows about updates.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Updates {
    /// Which of the two ordinary channels the client updates to: while a
    /// feature is followed, the one it goes back to.
    pub channel: UpdateChannel,
    /// The feature the client follows, which goes before the channel.
    pub feature: Option<FeatureName>,
    /// The feature that was followed and is no more, while the card says so.
    pub removed: Option<FeatureName>,
    /// What the updater does or found.
    pub state: UpdateState,
    /// The dialog of features; `None` while it is closed.
    pub features: Option<FeatureList>,
}

/// What the dialog of features has.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FeatureList {
    /// The feed was asked.
    Looking,
    /// It came to no answer.
    Failed,
    /// The features with a build for this computer, in the order they are
    /// shown.
    Listed(Vec<FeatureRow>),
}

/// A feature of the dialog.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FeatureRow {
    pub name: FeatureName,
    /// The version that is there now, ready to show.
    pub version: String,
    /// How long ago it was published, ready to show: "3 hours ago".
    pub when: String,
}

/// Which of the releases for everybody the client updates to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UpdateChannel {
    Stable,
    /// Gets features earlier.
    Beta,
}

impl UpdateChannel {
    pub const ALL: [UpdateChannel; 2] = [Self::Stable, Self::Beta];

    pub fn label(self) -> &'static str {
        match self {
            Self::Stable => msg::app_channel_stable(),
            Self::Beta => msg::app_channel_beta(),
        }
    }

    pub const fn slug(self) -> &'static str {
        match self {
            Self::Stable => "stable",
            Self::Beta => "beta",
        }
    }
}

/// What the updater does or found. A version is ready to show: "0.8.1".
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum UpdateState {
    /// It asks the feed.
    Checking,
    /// There is nothing newer.
    UpToDate,
    /// There is a newer version, and its staged rollout has not reached
    /// this computer.
    HeldBack(String),
    /// A newer version is on its way.
    Downloading(String),
    /// A newer version is on the disk, verified: a restart installs it.
    Ready(String),
    /// The version of the channel could not read the data of this
    /// installation, so it is not offered.
    DataTooNew(String),
    /// The last check came to no answer.
    Failed,
}

impl UpdateState {
    /// The version a restart installs.
    pub fn ready(&self) -> Option<&str> {
        match self {
            Self::Ready(version) => Some(version),
            _ => None,
        }
    }

    /// What the Updates card says of it.
    pub fn sentence(&self) -> String {
        match self {
            Self::Checking => msg::update_checking().to_owned(),
            Self::UpToDate => msg::update_none().to_owned(),
            Self::HeldBack(version) => msg::update_held_back(version),
            Self::Downloading(version) => msg::update_downloading(version),
            Self::Ready(version) => msg::update_installs(version),
            Self::DataTooNew(version) => msg::update_data_too_new(version),
            Self::Failed => msg::update_failed().to_owned(),
        }
    }
}
