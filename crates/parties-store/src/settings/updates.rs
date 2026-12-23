//! What the client updates to.

use super::access::{Access, Group};
use crate::limits::MAX_SETTING_TEXT_CHARS;

choice! {
    /// Which of the releases for everybody the client updates to.
    UpdateChannel {
        /// The releases for everyone.
        Stable => "stable",
        /// Releases before they are for everyone.
        Beta => "beta",
    }
}

/// What the Updates card of the App and notifications page edits. Kept by
/// every build, and without effect in one that has no updater.
///
/// A row says that the user chose; without one the client follows the
/// channel it was built for.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct UpdateSettings {
    /// The channel the user chose, also while a feature goes before it.
    pub channel: Option<UpdateChannel>,
    /// The name of the feature the user chose. Whether it is one is for its
    /// reader to say.
    pub feature: Option<String>,
    /// The feature that was followed and was removed from the feed, until
    /// the user was told.
    pub removed_feature: Option<String>,
}

impl Group for UpdateSettings {
    const PREFIX: &'static str = "updates";

    fn fields(&mut self, access: &mut Access<'_>) {
        access.parsed(
            "channel",
            &mut self.channel,
            |channel| channel.map(|channel| channel.name().to_owned()),
            |text| UpdateChannel::from_name(text).map(Some),
        );
        access.text(
            "feature",
            &mut self.feature,
            "feature",
            MAX_SETTING_TEXT_CHARS,
        );
        access.text(
            "removed_feature",
            &mut self.removed_feature,
            "removed feature",
            MAX_SETTING_TEXT_CHARS,
        );
    }
}
