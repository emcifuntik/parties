//! The list of features on the feed: what a user can choose from.
//!
//! ```text
//! PARTIES-FEATURES 1
//! feature new-mixer 2.1.0-rc.1 2026-12-22T10:20:30Z macos-arm64,windows-x86_64
//! feature vertical-tabs 2.0.9 2026-12-20T08:00:00Z windows-x86_64
//! ```
//!
//! A line has the name, the version that is there now, when its manifest
//! was signed, and the platforms the manifest has a package for, by the
//! names it gives them and in the order of those. The lines are in the order of the names. There is
//! one way to write a list ([`write()`]), and a list that is written any
//! other way is refused.
//!
//! **Nobody signed it.** Whoever holds the feed can leave a feature out or
//! name one that is not there. What is installed is decided by the signed
//! manifest of the channel alone ([`crate::check`]).

use semver::Version;

use crate::channel::FeatureName;
use crate::feed::{Feed, FeedError, FeedFile, read_small};
use crate::manifest::MAX_PACKAGES;
use crate::{SignedAt, names, parse_version};

/// The first line of a list.
const MAGIC: &str = "PARTIES-FEATURES 1\n";

/// The largest list that is read, in bytes: [`MAX_FEATURES`] of the longest
/// lines fit.
pub const MAX_FEATURES_LEN: u64 = 128 * 1024;

/// The most features a list has.
pub const MAX_FEATURES: usize = 200;

/// One feature.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Feature {
    /// Its name.
    pub name: FeatureName,
    /// The version that is there now.
    pub version: Version,
    /// When its manifest was signed.
    pub signed: SignedAt,
    /// The platforms it has a package for ([`crate::manifest::PLATFORM`]).
    pub platforms: Vec<String>,
}

impl Feature {
    /// Whether a client on `platform` can install it.
    #[must_use]
    pub fn runs_on(&self, platform: &str) -> bool {
        self.platforms.iter().any(|known| known == platform)
    }
}

/// Why there is no list.
#[derive(Debug, thiserror::Error)]
pub enum FeaturesError {
    /// The feed.
    #[error(transparent)]
    Feed(#[from] FeedError),
    /// The file is no list as [`write()`] writes one.
    #[error("the list of features is malformed: {0}")]
    Malformed(&'static str),
}

/// The text of the list of `features`: the one way to write it, whatever
/// their order.
///
/// # Errors
///
/// [`FeaturesError::Malformed`] when no client would take it: too many, two
/// of one name, or a version or platforms no manifest has.
pub fn write(features: &[Feature]) -> Result<String, FeaturesError> {
    let mut sorted: Vec<&Feature> = features.iter().collect();
    sorted.sort_by(|one, other| one.name.cmp(&other.name));
    let mut text = MAGIC.to_owned();
    for feature in sorted {
        text.push_str(&format!(
            "feature {} {} {} {}\n",
            feature.name,
            feature.version,
            feature.signed,
            feature.platforms.join(",")
        ));
    }
    read(text.as_bytes())?;
    Ok(text)
}

/// Reads a list that arrived.
///
/// # Errors
///
/// [`FeaturesError::Malformed`]; nothing of it is to be shown then.
pub fn read(file: &[u8]) -> Result<Vec<Feature>, FeaturesError> {
    let wrong = |what| Err(FeaturesError::Malformed(what));
    if file.len() as u64 > MAX_FEATURES_LEN {
        return wrong("it is too large");
    }
    let Some(lines) = core::str::from_utf8(file)
        .ok()
        .and_then(|text| text.strip_prefix(MAGIC))
    else {
        return wrong("the first line");
    };
    let mut features: Vec<Feature> = Vec::new();
    for line in lines.split_inclusive('\n') {
        if features.len() == MAX_FEATURES {
            return wrong("the number of features");
        }
        let Some(feature) = line.strip_suffix('\n').and_then(read_line) else {
            return wrong("a feature");
        };
        if features
            .last()
            .is_some_and(|last| last.name >= feature.name)
        {
            return wrong("the order of the names");
        }
        features.push(feature);
    }
    Ok(features)
}

fn read_line(line: &str) -> Option<Feature> {
    let mut parts = line.strip_prefix("feature ")?.split(' ');
    let feature = Feature {
        name: FeatureName::parse(parts.next()?)?,
        version: parse_version(parts.next()?)?,
        signed: SignedAt::parse(parts.next()?)?,
        platforms: read_platforms(parts.next()?)?,
    };
    parts.next().is_none().then_some(feature)
}

/// Reads the platforms of a feature: at least one, in order.
fn read_platforms(text: &str) -> Option<Vec<String>> {
    let platforms: Vec<&str> = text.split(',').take(MAX_PACKAGES + 1).collect();
    let good = platforms.len() <= MAX_PACKAGES
        && platforms.iter().all(|name| names::is_platform(name))
        && platforms.windows(2).all(|pair| pair[0] < pair[1]);
    good.then(|| platforms.into_iter().map(str::to_owned).collect())
}

/// Fetches the list of `feed`. A feed without one has no features. Blocks.
///
/// # Errors
///
/// A [`FeaturesError`].
pub fn fetch(feed: &dyn Feed) -> Result<Vec<Feature>, FeaturesError> {
    match read_small(feed, FeedFile::Features, MAX_FEATURES_LEN) {
        Ok(file) => read(&file),
        Err(error) if error.is_missing() => Ok(Vec::new()),
        Err(error) => Err(error.into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DATE: &str = "2026-12-22T10:20:30Z";
    const BOTH: &str = "macos-arm64,windows-x86_64";

    fn feature(name: &str, version: &str) -> Feature {
        Feature {
            name: FeatureName::parse(name).expect("a name"),
            version: parse_version(version).expect("a version"),
            signed: SignedAt::parse(DATE).expect("a moment"),
            platforms: vec!["macos-arm64".to_owned(), "windows-x86_64".to_owned()],
        }
    }

    #[test]
    fn a_list_reads_back_in_the_order_of_the_names() {
        let (mixer, tabs) = (feature("mixer", "2.1.0-rc.1"), feature("tabs", "2.0.9"));
        let text = write(&[tabs.clone(), mixer.clone()]).expect("a list");
        assert_eq!(
            text,
            format!(
                "PARTIES-FEATURES 1\nfeature mixer 2.1.0-rc.1 {DATE} {BOTH}\n\
                 feature tabs 2.0.9 {DATE} {BOTH}\n"
            )
        );
        assert_eq!(read(text.as_bytes()).expect("read"), [mixer, tabs]);
        let none = write(&[]).expect("a list");
        assert_eq!(read(none.as_bytes()).expect("read"), []);
    }

    #[test]
    fn a_feature_says_whom_it_has_a_build_for() {
        let mixer = feature("mixer", "2.1.0");
        assert!(mixer.runs_on("windows-x86_64") && mixer.runs_on("macos-arm64"));
        for other in ["windows-aarch64", "windows", "other", ""] {
            assert!(!mixer.runs_on(other), "{other}");
        }
    }

    #[test]
    fn a_list_is_bounded() {
        let longest = |index: usize| {
            let version = format!("10.10.10-{}", "a".repeat(crate::MAX_VERSION_LEN - 9));
            let platforms = (0..MAX_PACKAGES).map(|platform| format!("{platform:032}"));
            Feature {
                platforms: platforms.collect(),
                ..feature(&format!("{index:032}"), &version)
            }
        };
        let mut features: Vec<Feature> = (0..MAX_FEATURES).map(longest).collect();
        let text = write(&features).expect("as many as there may be");
        assert_eq!(read(text.as_bytes()).expect("read").len(), MAX_FEATURES);
        // A feature has as many platforms as a manifest has packages.
        let mut crowded = longest(0);
        crowded.platforms.push("z".to_owned());
        assert!(write(&[crowded]).is_err());
        features.push(longest(MAX_FEATURES));
        assert!(write(&features).is_err());
        let more = format!("{text}feature {:032} 2.0.0 {DATE} {BOTH}\n", MAX_FEATURES);
        assert!(read(more.as_bytes()).is_err());
        let endless = [MAGIC.as_bytes(), &vec![b'\n'; 1_000_000]].concat();
        assert!(read(&endless).is_err());
    }

    #[test]
    fn garbage_is_no_list() {
        let good = format!("feature mixer 2.1.0 {DATE} {BOTH}\n");
        assert_eq!(
            read(format!("{MAGIC}{good}").as_bytes())
                .expect("one")
                .len(),
            1
        );
        for body in [
            // Another start, and none.
            good.clone(),
            String::new(),
            format!("PARTIES-FEATURES 2\n{good}"),
            format!("\u{feff}{MAGIC}{good}"),
            MAGIC.trim_end().to_owned(),
            "<!DOCTYPE html><title>Sign in</title>".to_owned(),
            // Written another way: no end, an empty line, CRLF, two
            // spaces, more on the line.
            format!("{MAGIC}{}", good.trim_end()),
            format!("{MAGIC}\n{good}"),
            format!("{MAGIC}{good}\n"),
            format!("{MAGIC}{good}").replace('\n', "\r\n"),
            format!("{MAGIC}feature  mixer 2.1.0 {DATE} {BOTH}\n"),
            format!("{MAGIC}feature mixer 2.1.0 {DATE} {BOTH} more\n"),
            // Twice, and out of order.
            format!("{MAGIC}{good}{good}"),
            format!("{MAGIC}{good}feature a 2.1.0 {DATE} {BOTH}\n"),
            // What is no name, no version, no date.
            format!("{MAGIC}feature stable 2.1.0 {DATE} {BOTH}\n"),
            format!("{MAGIC}feature ../mixer 2.1.0 {DATE} {BOTH}\n"),
            format!("{MAGIC}feature Mixer 2.1.0 {DATE} {BOTH}\n"),
            format!("{MAGIC}feature mixer 2.1 {DATE} {BOTH}\n"),
            format!("{MAGIC}feature mixer 2.1.0+x {DATE} {BOTH}\n"),
            format!("{MAGIC}feature mixer 2.1.0 2026-02-30T00:00:00Z {BOTH}\n"),
            format!("{MAGIC}feature mixer 2.1.0\n"),
            // No platform, one that is no name, two of one, out of order.
            format!("{MAGIC}feature mixer 2.1.0 {DATE}\n"),
            format!("{MAGIC}feature mixer 2.1.0 {DATE} \n"),
            format!("{MAGIC}feature mixer 2.1.0 {DATE} macos-arm64,\n"),
            format!("{MAGIC}feature mixer 2.1.0 {DATE} Windows\n"),
            format!("{MAGIC}feature mixer 2.1.0 {DATE} {}\n", "a".repeat(33)),
            format!("{MAGIC}feature mixer 2.1.0 {DATE} macos-arm64,macos-arm64\n"),
            format!("{MAGIC}feature mixer 2.1.0 {DATE} windows-x86_64,macos-arm64\n"),
        ] {
            assert!(read(body.as_bytes()).is_err(), "{body:?}");
        }
        assert!(read(b"PARTIES-FEATURES 1\nfeature \xff 2.1.0 x\n").is_err());
        // Every cut of a good one is a shorter list or none, and no panic.
        let whole = format!("{MAGIC}{good}");
        for length in 0..whole.len() {
            let read = read(&whole.as_bytes()[..length]);
            assert_eq!(read.is_ok(), length == MAGIC.len(), "{length}");
        }
        // Two of one name are not written either.
        assert!(write(&[feature("a", "2.0.0"), feature("a", "2.0.1")]).is_err());
    }

    #[test]
    fn a_feed_without_a_list_has_no_features_and_a_broken_one_says_so() {
        struct Says(u16);
        impl Feed for Says {
            fn open(&self, file: FeedFile<'_>) -> Result<Box<dyn std::io::Read + Send>, FeedError> {
                assert_eq!(file.path().as_deref(), Some("features"));
                match self.0 {
                    200 => Ok(Box::new(&b"nonsense"[..])),
                    status => Err(FeedError::Status(status)),
                }
            }
        }
        for status in [404, 410] {
            assert_eq!(fetch(&Says(status)).expect("none"), []);
        }
        for status in [302, 403, 500, 503] {
            let failed = fetch(&Says(status));
            assert!(
                matches!(failed, Err(FeaturesError::Feed(FeedError::Status(said))) if said == status)
            );
        }
        assert!(matches!(
            fetch(&Says(200)),
            Err(FeaturesError::Malformed(_))
        ));
    }
}
