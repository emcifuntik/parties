//! Which channel a client was made for, readable in what is shipped.
//!
//! A client follows the channel it was made for until its user chooses, and
//! takes a build of another feature for another build ([`crate::choice`]). A
//! package that is offered on a channel it was not made for is therefore
//! offered again after it was installed, and takes whoever never chose
//! somewhere else. No client can undo that, so the release command refuses
//! to sign such a package.
//!
//! It is not told what a package was made for, it reads it:
//!
//! 1. The build script of the client reads the settings of the updater the
//!    way the client does, fails when they are wrong, and otherwise puts what
//!    they say into the executable, in the clear ([`MadeFor::of_build`],
//!    [`mark`]). Nobody writes it a second time.
//! 2. Whoever packs the client reads it there ([`read_mark`]) and puts it
//!    into the package: into the list of files on Windows
//!    ([`crate::bundle::Bundle::made_for`]), into the signature of the disk
//!    image on a Mac ([`crate::mac::image_identifier`]). Both can be read on
//!    every system, without starting or opening anything.

use core::fmt;

use crate::channel::{Channel, MAX_FEATURE_NAME_LEN};
use crate::config::{ConfigError, UpdateConfig};

/// What a client was made for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MadeFor {
    /// This channel.
    Channel(Channel),
    /// To be replaced by hand: it has no updater.
    NoUpdates,
}

/// How a client without an updater is written.
const NO_UPDATES: &str = "-";

impl MadeFor {
    /// What a build makes of the values it was given, those of
    /// [`UpdateConfig::read`]: without any, a client without an updater.
    ///
    /// # Errors
    ///
    /// As [`UpdateConfig::read`]. The build has to fail then: a client that
    /// cannot read its own settings has no updater, and nobody would know.
    pub fn of_build(
        feed: Option<&str>,
        key: Option<&str>,
        channel: Option<&str>,
        publisher: Option<&str>,
    ) -> Result<Self, ConfigError> {
        let updater = UpdateConfig::read(feed, key, channel, publisher)?;
        Ok(updater.map_or(Self::NoUpdates, |updater| Self::Channel(updater.channel)))
    }

    /// Reads what [`fmt::Display`] writes.
    #[must_use]
    pub fn parse(text: &str) -> Option<Self> {
        if text == NO_UPDATES {
            return Some(Self::NoUpdates);
        }
        Channel::parse(text).map(Self::Channel)
    }

    /// Whether it may be offered on `channel`.
    #[must_use]
    pub fn goes_to(&self, channel: &Channel) -> bool {
        matches!(self, Self::Channel(own) if own.is_same_build(channel))
    }
}

impl fmt::Display for MadeFor {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Channel(channel) => channel.fmt(f),
            Self::NoUpdates => f.write_str(NO_UPDATES),
        }
    }
}

/// What is in front of the name in an executable.
const START: &str = "PARTIES-MADE-FOR ";
/// What is behind it.
const END: u8 = b'\n';

/// The length of a mark: zeros follow a shorter name.
pub const MARK_LEN: usize = START.len() + MAX_FEATURE_NAME_LEN + 1;

/// What the executable of a client has in it, from the text of its
/// [`MadeFor`].
///
/// # Panics
///
/// When the text is longer than one can be. In a constant that is an error of
/// the build.
#[must_use]
pub const fn mark(made_for: &str) -> [u8; MARK_LEN] {
    assert!(
        made_for.len() <= MAX_FEATURE_NAME_LEN,
        "no channel has so long a name"
    );
    let mut mark = [0; MARK_LEN];
    let (start, rest) = mark.split_at_mut(START.len());
    start.copy_from_slice(START.as_bytes());
    let (place, rest) = rest.split_at_mut(made_for.len());
    place.copy_from_slice(made_for.as_bytes());
    rest[0] = END;
    mark
}

/// Finds the [`mark`] in an executable. `None` when there is none, or two
/// that say different things.
#[must_use]
pub fn read_mark(executable: &[u8]) -> Option<MadeFor> {
    let mut found = None;
    for (at, _) in executable
        .windows(START.len())
        .enumerate()
        .filter(|(_, bytes)| *bytes == START.as_bytes())
    {
        let rest = &executable[at + START.len()..];
        let made_for = rest
            .iter()
            .take(MAX_FEATURE_NAME_LEN + 1)
            .position(|byte| *byte == END)
            .and_then(|end| core::str::from_utf8(&rest[..end]).ok())
            .and_then(MadeFor::parse);
        // The words alone, without a name: the ones of this module.
        let Some(made_for) = made_for else { continue };
        if found.as_ref().is_some_and(|other| *other != made_for) {
            return None;
        }
        found = Some(made_for);
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::key::ReleaseSecret;

    const FEED: Option<&str> = Some("https://updates.example.org/parties");

    fn made_for(channel: &str) -> MadeFor {
        MadeFor::Channel(Channel::parse(channel).expect("a channel"))
    }

    #[test]
    fn an_executable_says_what_its_updater_was_given() {
        let key = ReleaseSecret::generate()
            .expect("a key")
            .public()
            .to_string();
        let key = Some(key.as_str());
        let longest = "a".repeat(MAX_FEATURE_NAME_LEN);
        for (feed, key, channel, expected) in [
            (FEED, key, None, "stable"),
            (FEED, key, Some(""), "stable"),
            (FEED, key, Some(" beta\n"), "beta"),
            (FEED, key, Some("new-mixer"), "new-mixer"),
            (FEED, key, Some(longest.as_str()), longest.as_str()),
            // Nothing at all is a client without an updater.
            (None, None, None, NO_UPDATES),
            (Some(" "), Some(""), Some(""), NO_UPDATES),
        ] {
            let made_for = MadeFor::of_build(feed, key, channel, None).expect("settings");
            assert_eq!(made_for.to_string(), expected);
            let executable = [b"MZ code", &mark(expected)[..], b"more code"].concat();
            assert_eq!(read_mark(&executable), Some(made_for), "{channel:?}");
        }
    }

    /// Such a client would have no updater, and say that it has one.
    #[test]
    fn wrong_settings_make_no_client() {
        let key = ReleaseSecret::generate()
            .expect("a key")
            .public()
            .to_string();
        let key = Some(key.as_str());
        let too_long = "a".repeat(MAX_FEATURE_NAME_LEN + 1);
        let refused = |feed, key, channel, publisher| {
            MadeFor::of_build(feed, key, channel, publisher).expect_err("refused")
        };
        for feed in [
            "http://u.example.org/p",
            "https://u.example.org/p?channel=beta",
            "u.example.org/p",
            "https://",
        ] {
            assert_eq!(refused(Some(feed), key, None, None), ConfigError::Feed);
        }
        // The last one is a point any signature can be made up for.
        let (short, no_digits, weak) = ("0".repeat(63), "g".repeat(64), "0".repeat(64));
        for key in ["abc", &short, &no_digits, &weak] {
            assert_eq!(refused(FEED, Some(key), None, None), ConfigError::Key);
        }
        for channel in [
            "Beta",
            "a/b",
            "admin",
            "new mixer",
            "\u{e9}",
            "-",
            &too_long,
        ] {
            let error = refused(FEED, key, Some(channel), None);
            assert_eq!(error, ConfigError::Channel, "{channel}");
        }
        assert_eq!(refused(FEED, None, None, None), ConfigError::Half);
        assert_eq!(refused(None, key, None, None), ConfigError::Half);
        let alone = refused(None, None, Some("beta"), None);
        assert_eq!(alone, ConfigError::ChannelAlone);
        let alone = refused(None, None, None, Some("Parties"));
        assert_eq!(alone, ConfigError::PublisherAlone);
    }

    #[test]
    fn what_says_nothing_or_two_things_is_not_taken() {
        let of = |name: &str| format!("{START}{name}\n").into_bytes();
        assert_eq!(read_mark(b""), None);
        assert_eq!(read_mark(START.as_bytes()), None);
        assert_eq!(read_mark(format!("{START}beta").as_bytes()), None);
        assert_eq!(read_mark(&of(&"a".repeat(33))), None);
        // The words of this module beside the mark, and the mark twice, as in
        // an executable for two processors.
        let twice = [START.as_bytes(), b"\0", &of("beta"), &of("beta")].concat();
        assert_eq!(read_mark(&twice), Some(made_for("beta")));
        assert_eq!(read_mark(&[of("beta"), of("stable")].concat()), None);
    }

    #[test]
    fn stable_and_beta_are_one_build_and_a_feature_is_its_own() {
        for (made_for_this, goes_to) in [
            ("stable", &["stable", "beta"][..]),
            ("beta", &["stable", "beta"]),
            ("video", &["video"]),
            (NO_UPDATES, &[]),
        ] {
            let made_for = MadeFor::parse(made_for_this).expect("said");
            assert_eq!(made_for.to_string(), made_for_this);
            for channel in ["stable", "beta", "video", "mixer"] {
                let goes = made_for.goes_to(&Channel::parse(channel).expect("a channel"));
                assert_eq!(
                    goes,
                    goes_to.contains(&channel),
                    "{made_for_this} to {channel}"
                );
            }
        }
    }
}
