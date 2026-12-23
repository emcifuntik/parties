//! The updater of the shell and the window: what each tells the other.
//!
//! The updater itself is the shell's. The core keeps what the user chose,
//! says what follows from it, and shows what the updater found.

use parties_store::settings as stored;
use parties_update::features::Feature;
use parties_update::{Channel, FeatureName, Follows};

use crate::model::{FeatureList, UpdateState};

/// What the core asks of the updater of the shell. Called from a thread of
/// the runtime; none of it may wait.
pub trait Updater: Send + Sync {
    /// Closes the client and starts the update that is ready: the user
    /// pressed "Restart to update", and in a voice room they said a second
    /// time that they mean it. The core calls it for no other reason.
    fn restart(&self);

    /// What the client follows from now on. Called when a choice of the
    /// user or a feature that was removed changed it, in the order of the
    /// changes.
    fn follow(&self, follows: Follows);

    /// The dialog of features is open and wants them: the answer is
    /// [`LiveCore::set_features`](super::LiveCore::set_features), and there
    /// is always one.
    fn list_features(&self);
}

/// What the core has to ask of the updater, as the effect of a turn.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum UpdaterAsk {
    /// [`Updater::restart`].
    Restart,
    /// [`Updater::follow`].
    Follow(Follows),
    /// [`Updater::list_features`].
    ListFeatures,
}

impl UpdaterAsk {
    /// Whether it keeps its place among what was asked before and after: the
    /// last choice of what to follow is the one that counts.
    pub(super) const fn in_order(&self) -> bool {
        matches!(self, Self::Follow(_))
    }
}

/// What the updater of the shell says.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Told {
    /// The client has an updater, and was built for this channel.
    Built(Channel),
    /// What it does or found.
    State(UpdateState),
    /// The feature the client followed is not on the feed any more.
    FeatureRemoved(FeatureName),
    /// The features with a build for this computer. `None` when the feed
    /// came to no answer.
    Features(Option<Vec<Feature>>),
}

/// What the window has of a client with an updater.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UpdatesView {
    /// The channel the client was built for.
    pub build: Channel,
    pub state: UpdateState,
    /// The feature the card says was removed.
    pub removed: Option<FeatureName>,
    /// The dialog of features, while it is open.
    pub features: Option<FeatureList>,
}

impl UpdatesView {
    /// Of a client that was built for `build` and has not looked yet.
    #[must_use]
    pub const fn new(build: Channel) -> Self {
        Self {
            build,
            state: UpdateState::Checking,
            removed: None,
            features: None,
        }
    }
}

/// What a client that was built for `build` follows with these settings. A
/// name in them that is no name of a feature chooses none.
#[must_use]
pub fn follows(settings: &stored::UpdateSettings, build: &Channel) -> Follows {
    let channel = settings.channel.map(|channel| match channel {
        stored::UpdateChannel::Stable => Channel::Stable,
        stored::UpdateChannel::Beta => Channel::Beta,
    });
    let feature = settings.feature.as_deref().and_then(FeatureName::parse);
    Follows::new(channel, feature, build)
}
