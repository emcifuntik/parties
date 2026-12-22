//! What a build is given so that it can update itself.
//!
//! | Setting | Environment of the build | Example |
//! |---|---|---|
//! | Where the feed is | [`FEED_VARIABLE`] | `https://updates.example.org/parties` |
//! | Whose signature counts | [`KEY_VARIABLE`] | 64 hexadecimal digits |
//! | Who must have signed the client | [`PUBLISHER_VARIABLE`] | On Windows the name in the certificate, on a Mac the identifier of the developer team (`AB12CD34EF`); optional |
//!
//! A build that is given none of them has no updater, and its interface
//! says nothing about updates. A build that is given a part of them or
//! something that is not one is a mistake: the release command refuses to
//! make it, and such a client logs it and has no updater.

use crate::manifest::ReleaseKey;

/// The variable of the address of the feed.
pub const FEED_VARIABLE: &str = "PARTIES_UPDATE_FEED";
/// The variable of the public release key.
pub const KEY_VARIABLE: &str = "PARTIES_UPDATE_KEY";
/// The variable of the expected publisher.
pub const PUBLISHER_VARIABLE: &str = "PARTIES_UPDATE_PUBLISHER";

/// The longest address of a feed.
const MAX_FEED_LEN: usize = 512;

/// Where the files of the feed are: an `https://` address of a folder.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FeedUrl(String);

impl FeedUrl {
    /// Reads the address of a feed: `https`, a host, maybe a port and a
    /// path; no user, no query, no fragment. A slash at the end is dropped.
    #[must_use]
    pub fn parse(text: &str) -> Option<Self> {
        let rest = text.strip_prefix("https://")?;
        let rest = rest.strip_suffix('/').unwrap_or(rest);
        if text.len() > MAX_FEED_LEN {
            return None;
        }
        let (authority, path) = match rest.split_once('/') {
            Some((authority, path)) => (authority, Some(path)),
            None => (rest, None),
        };
        let (host, port) = match authority.split_once(':') {
            Some((host, port)) => (host, Some(port)),
            None => (authority, None),
        };
        let host_is_good = !host.is_empty()
            && host.split('.').all(|label| {
                !label.is_empty()
                    && !label.starts_with('-')
                    && !label.ends_with('-')
                    && label
                        .bytes()
                        .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
            });
        let port_is_good = port.is_none_or(|port| {
            port.bytes().all(|byte| byte.is_ascii_digit())
                && port.parse::<u16>().is_ok_and(|port| port != 0)
        });
        let path_is_good = path.is_none_or(|path| {
            path.split('/').all(|part| {
                !part.is_empty()
                    && part != "."
                    && part != ".."
                    && part.bytes().all(|byte| {
                        byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'-' | b'_' | b'~')
                    })
            })
        });
        (host_is_good && port_is_good && path_is_good).then(|| Self(format!("https://{rest}")))
    }

    /// The address of a file of the feed. `name` must be a plain file name
    /// ([`crate::names::is_file_name`]).
    #[must_use]
    pub fn file(&self, name: &str) -> String {
        debug_assert!(crate::names::is_file_name(name), "{name:?}");
        format!("{}/{name}", self.0)
    }
}

/// The settings of a build that updates itself.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UpdateConfig {
    /// Where the feed is.
    pub feed: FeedUrl,
    /// Whose manifests count.
    pub key: ReleaseKey,
    /// Who must have signed an update: the name in the certificate, or on a
    /// Mac the identifier of the developer team. `None` in a build that
    /// names nobody: the signature of the manifest is then the only check.
    pub publisher: Option<String>,
}

/// Why the settings of a build are not ones.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum ConfigError {
    /// One of the two that belong together is missing.
    #[error("PARTIES_UPDATE_FEED and PARTIES_UPDATE_KEY belong together: one of them is missing")]
    Half,
    /// A publisher without a feed.
    #[error("PARTIES_UPDATE_PUBLISHER is set and there is no update feed")]
    PublisherAlone,
    /// Not the address of a folder on an HTTPS server.
    #[error("PARTIES_UPDATE_FEED is not an https:// address of a folder")]
    Feed,
    /// Not a public key.
    #[error("PARTIES_UPDATE_KEY is not a public release key of 64 hexadecimal digits")]
    Key,
}

impl UpdateConfig {
    /// The settings from the values a build was given. An empty value is a
    /// missing one: that is how a build script writes "none".
    ///
    /// # Errors
    ///
    /// A [`ConfigError`] when they are not complete or not readable.
    pub fn read(
        feed: Option<&str>,
        key: Option<&str>,
        publisher: Option<&str>,
    ) -> Result<Option<Self>, ConfigError> {
        let given = |value: Option<&str>| {
            value
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .map(str::to_owned)
        };
        let publisher = given(publisher);
        match (given(feed), given(key)) {
            (None, None) if publisher.is_some() => Err(ConfigError::PublisherAlone),
            (None, None) => Ok(None),
            (Some(feed), Some(key)) => Ok(Some(Self {
                feed: FeedUrl::parse(&feed).ok_or(ConfigError::Feed)?,
                key: ReleaseKey::parse(&key).ok_or(ConfigError::Key)?,
                publisher,
            })),
            _ => Err(ConfigError::Half),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::manifest::ReleaseSecret;

    #[test]
    fn a_feed_is_a_folder_behind_https() {
        for (text, file) in [
            ("https://a.example.org", "https://a.example.org/x"),
            ("https://a.example.org/", "https://a.example.org/x"),
            (
                "https://a.example.org:8443/parties/v2/",
                "https://a.example.org:8443/parties/v2/x",
            ),
        ] {
            assert_eq!(FeedUrl::parse(text).expect("a feed").file("x"), file);
        }
        for text in [
            "",
            "http://a.example.org",
            "HTTPS://a.example.org",
            "https://",
            "https:///x",
            "https://user@a.example.org",
            "https://a.example.org@evil.example",
            "https://a.example.org:0",
            "https://a.example.org:x",
            "https://a.example.org:70000",
            "https://a..example.org",
            "https://a.example.org/x?y",
            "https://a.example.org/x#y",
            "https://a.example.org/../x",
            "https://a.example.org//x",
            "https://a.example.org/a b",
            r"https://a.example.org\@evil.example",
            "https://a.example.org\n",
        ] {
            assert_eq!(FeedUrl::parse(text), None, "{text:?}");
        }
    }

    #[test]
    fn a_build_has_all_of_the_settings_or_none() {
        let key = ReleaseSecret::generate()
            .expect("a key")
            .public()
            .to_string();
        let feed = "https://updates.example.org/parties";
        assert_eq!(UpdateConfig::read(None, None, None), Ok(None));
        assert_eq!(UpdateConfig::read(Some(""), Some(" "), Some("")), Ok(None));
        let config = UpdateConfig::read(Some(feed), Some(&key), None)
            .expect("complete")
            .expect("settings");
        assert_eq!(config.key.to_string(), key);
        assert_eq!(config.publisher, None);
        let config = UpdateConfig::read(Some(feed), Some(&key), Some("Someone")).expect("complete");
        assert_eq!(
            config.and_then(|config| config.publisher).as_deref(),
            Some("Someone")
        );
        for (feed, key, publisher, error) in [
            (Some(feed), None, None, ConfigError::Half),
            (None, Some(key.as_str()), None, ConfigError::Half),
            (None, None, Some("Someone"), ConfigError::PublisherAlone),
            (Some("http://x"), Some(&key), None, ConfigError::Feed),
            (Some(feed), Some("abc"), None, ConfigError::Key),
        ] {
            assert_eq!(UpdateConfig::read(feed, key, publisher), Err(error));
        }
    }
}
