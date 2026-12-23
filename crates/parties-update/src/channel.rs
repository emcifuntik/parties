//! Which releases an installation follows.
//!
//! | Channel | What it is |
//! |---|---|
//! | `stable` | The releases for everybody |
//! | `beta` | The same before they are for everybody |
//! | any other name | A feature: a build that has something the others do not have yet, for whoever asks for it |
//!
//! A channel is a folder of the feed ([`crate::feed::FeedFile`]). There is
//! no list of features in the client: whoever publishes one names it.

use core::fmt;

use crate::names;

/// The longest name of a feature, in bytes.
pub const MAX_FEATURE_NAME_LEN: usize = 32;

pub(crate) const STABLE: &str = "stable";
const BETA: &str = "beta";

/// Words that are something else in the addresses of the service the feed
/// is on: an address with one of them never means a feature.
const RESERVED: [&str; 8] = [
    "admin", "channels", "client", "features", "latest", "manifest", "releases", "server",
];

/// The name of a feature: 1 to [`MAX_FEATURE_NAME_LEN`] lower case letters,
/// digits and hyphens, with a letter or a digit at both ends. The names of
/// the two other channels are none, nor are a few words of the service, nor
/// what Windows keeps for a device: a channel is a folder there too.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct FeatureName(String);

impl FeatureName {
    /// The feature of that name, if it is a name.
    #[must_use]
    pub fn parse(name: &str) -> Option<Self> {
        let is_plain = |byte: u8| byte.is_ascii_lowercase() || byte.is_ascii_digit();
        let bytes = name.as_bytes();
        let good = bytes.len() <= MAX_FEATURE_NAME_LEN
            && bytes.first().copied().is_some_and(is_plain)
            && bytes.last().copied().is_some_and(is_plain)
            && bytes.iter().all(|byte| is_plain(*byte) || *byte == b'-')
            && name != STABLE
            && name != BETA
            && !RESERVED.contains(&name)
            && names::is_file_name(name);
        good.then(|| Self(name.to_owned()))
    }

    /// The name.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for FeatureName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// A channel of releases.
#[derive(Clone, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Channel {
    /// The releases for everybody.
    #[default]
    Stable,
    /// The releases before they are for everybody.
    Beta,
    /// The builds of one feature.
    Feature(FeatureName),
}

impl Channel {
    /// The channel of that name, if it is one.
    #[must_use]
    pub fn parse(name: &str) -> Option<Self> {
        match name {
            STABLE => Some(Self::Stable),
            BETA => Some(Self::Beta),
            other => FeatureName::parse(other).map(Self::Feature),
        }
    }

    /// The name, as a manifest and an address have it.
    #[must_use]
    pub fn as_str(&self) -> &str {
        match self {
            Self::Stable => STABLE,
            Self::Beta => BETA,
            Self::Feature(name) => name.as_str(),
        }
    }

    /// Whether it is a feature.
    #[must_use]
    pub const fn is_feature(&self) -> bool {
        matches!(self, Self::Feature(_))
    }

    /// Whether a client that was made for this channel is the client of
    /// `other` too, at another time at most. `stable` and `beta` are one
    /// client; every feature is a build of its own.
    #[must_use]
    pub fn is_same_build(&self, other: &Self) -> bool {
        self == other || !(self.is_feature() || other.is_feature())
    }
}

impl fmt::Display for Channel {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// What an installation follows: `stable` or `beta`, and at most one
/// feature, which goes first.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Follows {
    /// Never a feature.
    base: Channel,
    feature: Option<FeatureName>,
}

impl Follows {
    /// What follows from the choices of the user, `channel` and `feature`,
    /// and from `build`, the channel the client was made for. Whoever never
    /// chose follows that one.
    #[must_use]
    pub fn new(channel: Option<Channel>, feature: Option<FeatureName>, build: &Channel) -> Self {
        let ordinary = |channel: &Channel| !channel.is_feature();
        let chosen = channel.filter(ordinary);
        let feature = match (feature, &chosen, build) {
            (None, None, Channel::Feature(name)) => Some(name.clone()),
            (feature, ..) => feature,
        };
        let base = chosen
            .or_else(|| Some(build.clone()).filter(ordinary))
            .unwrap_or_default();
        Self { base, feature }
    }

    /// The channel updates come from now.
    #[must_use]
    pub fn channel(&self) -> Channel {
        let feature = self.feature.clone().map(Channel::Feature);
        feature.unwrap_or_else(|| self.base.clone())
    }

    /// `stable` or `beta`: what is left when there is no feature.
    #[must_use]
    pub const fn base(&self) -> &Channel {
        &self.base
    }

    /// The feature.
    #[must_use]
    pub const fn feature(&self) -> Option<&FeatureName> {
        self.feature.as_ref()
    }

    /// The same without a feature.
    #[must_use]
    pub fn without_feature(&self) -> Self {
        Self {
            base: self.base.clone(),
            feature: None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn feature(name: &str) -> FeatureName {
        FeatureName::parse(name).unwrap_or_else(|| panic!("{name}"))
    }

    #[test]
    fn a_plain_name_is_a_feature() {
        let longest = "a".repeat(MAX_FEATURE_NAME_LEN);
        for name in [
            "a",
            "7",
            "new-mixer",
            "2-1",
            "a--b",
            "console",
            "stable-2",
            "main",
            &longest,
        ] {
            assert_eq!(feature(name).as_str(), name);
            let channel = Channel::parse(name).expect("a channel");
            assert_eq!(channel, Channel::Feature(feature(name)));
            assert_eq!(channel.to_string(), name);
        }
    }

    #[test]
    fn anything_else_is_none() {
        let too_long = "a".repeat(MAX_FEATURE_NAME_LEN + 1);
        let far_too_long = "a".repeat(100_000);
        for name in [
            "",
            "-",
            "-a",
            "a-",
            "Stable",
            "BETA",
            "New-mixer",
            "new_mixer",
            "2.1",
            "new mixer",
            " stable",
            "stable ",
            "beta\n",
            "beta\0",
            ".",
            "..",
            "../stable",
            "a/b",
            r"a\b",
            "a%2fb",
            "a?b",
            "a#b",
            "a:b",
            "<b>",
            "st\u{430}ble",
            "\u{202e}beta",
            "\u{fffd}",
            &too_long,
            &far_too_long,
        ] {
            assert_eq!(Channel::parse(name), None, "{name:.40?}");
        }
        // Words of the service, and devices of Windows.
        for name in RESERVED.into_iter().chain(["con", "nul", "com1", "lpt9"]) {
            assert_eq!(Channel::parse(name), None, "{name}");
        }
    }

    #[test]
    fn the_two_ordinary_channels_are_no_features() {
        for (channel, name) in [(Channel::Stable, "stable"), (Channel::Beta, "beta")] {
            assert_eq!(Channel::parse(name), Some(channel.clone()));
            assert_eq!(channel.as_str(), name);
            assert!(!channel.is_feature());
            assert_eq!(FeatureName::parse(name), None);
        }
        assert_eq!(Channel::default(), Channel::Stable);
    }

    #[test]
    fn a_choice_goes_before_the_build_and_a_feature_before_both() {
        let mixer = || Channel::Feature(feature("mixer"));
        let (stable, beta) = (Channel::Stable, Channel::Beta);
        for (channel, chosen, build, follows, base) in [
            // Nobody chose: the channel of the build.
            (None, None, stable.clone(), stable.clone(), &stable),
            (None, None, beta.clone(), beta.clone(), &beta),
            (None, None, mixer(), mixer(), &stable),
            // One of the two, whatever was built.
            (Some(&stable), None, beta.clone(), stable.clone(), &stable),
            (Some(&beta), None, stable.clone(), beta.clone(), &beta),
            (Some(&beta), None, mixer(), beta.clone(), &beta),
            // A feature, with the way back beside it.
            (None, Some("mixer"), beta.clone(), mixer(), &beta),
            (Some(&beta), Some("mixer"), stable.clone(), mixer(), &beta),
            (Some(&stable), Some("mixer"), mixer(), mixer(), &stable),
        ] {
            let what = format!("{channel:?} {chosen:?} {build:?}");
            let read = Follows::new(channel.cloned(), chosen.map(feature), &build);
            assert_eq!(read.channel(), follows, "{what}");
            assert_eq!(read.base(), base, "{what}");
            assert_eq!(read.without_feature().channel(), *base, "{what}");
        }
        // A feature is no ordinary channel, whoever says so.
        let odd = Follows::new(Some(mixer()), None, &beta);
        assert_eq!(odd.channel(), beta);
    }
}
