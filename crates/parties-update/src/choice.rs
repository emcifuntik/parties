//! Whether a manifest offers this installation anything.

use sha2::{Digest as _, Sha256};

use semver::Version;

use crate::manifest::{Manifest, Package};

/// The releases an installation follows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Channel {
    /// The releases for everybody.
    #[default]
    Stable,
    /// The releases before they are for everybody.
    Beta,
}

impl Channel {
    /// Every channel.
    pub const ALL: [Self; 2] = [Self::Stable, Self::Beta];

    /// The name in a manifest and in the address of one.
    #[must_use]
    pub const fn slug(self) -> &'static str {
        match self {
            Self::Stable => "stable",
            Self::Beta => "beta",
        }
    }

    /// The channel of that name.
    #[must_use]
    pub fn from_slug(slug: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|channel| channel.slug() == slug)
    }

    /// The file of its manifest on the feed: "stable.manifest".
    #[must_use]
    pub fn manifest_name(self) -> String {
        format!("{}.manifest", self.slug())
    }
}

/// The number that places an installation in every staged rollout. It is
/// random, made once, kept beside the downloads, and never sent anywhere:
/// the client decides for itself.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RolloutId(pub [u8; 16]);

impl RolloutId {
    /// Where this installation stands among a hundred for `version`: it
    /// gets the release while the rollout is above that. Another version
    /// draws anew, so the same people are not always the first.
    #[must_use]
    pub fn place(&self, version: &Version) -> u8 {
        let mut hash = Sha256::new();
        hash.update(b"parties.update.rollout.v1\0");
        hash.update(self.0);
        hash.update(version.to_string().as_bytes());
        let digest: [u8; 32] = hash.finalize().into();
        let mut head = [0_u8; 8];
        head.copy_from_slice(&digest[..8]);
        // Below one hundred: it fits. The bias of the remainder is far
        // below one installation in a billion.
        (u64::from_be_bytes(head) % 100) as u8
    }
}

/// The installation that asks.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Installation {
    /// The version that runs.
    pub version: Version,
    /// The platform it runs on ([`crate::manifest::PLATFORM`]).
    pub platform: String,
    /// Its place in rollouts.
    pub rollout: RolloutId,
}

/// What a manifest means for an installation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Decision<'a> {
    /// The version is the one that runs, or an older one.
    NotNewer,
    /// There is a newer version, and its rollout has not reached this
    /// installation.
    HeldBack,
    /// There is a newer version, and none of its packages is for this
    /// platform.
    NoPackage,
    /// Install this.
    Update(&'a Package),
}

/// Decides what `manifest` means for `installation`.
#[must_use]
pub fn decide<'a>(manifest: &'a Manifest, installation: &Installation) -> Decision<'a> {
    // Before anything else: whoever signed it, an older version is never
    // installed over a newer one.
    if manifest.version <= installation.version {
        return Decision::NotNewer;
    }
    let Some(package) = manifest
        .packages
        .iter()
        .find(|package| package.platform == installation.platform)
    else {
        return Decision::NoPackage;
    };
    if installation.rollout.place(&manifest.version) >= manifest.rollout {
        return Decision::HeldBack;
    }
    Decision::Update(package)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn version(text: &str) -> Version {
        crate::parse_version(text).expect("a version")
    }

    fn manifest(offered: &str, rollout: u8) -> Manifest {
        Manifest {
            channel: Channel::Stable,
            signed: crate::SignedAt::parse("2026-12-22T10:20:30Z").expect("a moment"),
            version: version(offered),
            rollout,
            packages: vec![Package {
                platform: "windows-x86_64".to_owned(),
                size: 1,
                sha256: [0; 32],
                name: "setup.exe".to_owned(),
            }],
        }
    }

    fn installation(runs: &str, id: u8) -> Installation {
        Installation {
            version: version(runs),
            platform: "windows-x86_64".to_owned(),
            rollout: RolloutId([id; 16]),
        }
    }

    #[test]
    fn only_a_newer_version_is_an_update() {
        for (runs, offered, newer) in [
            ("2.0.0", "2.0.1", true),
            ("2.0.9", "2.0.10", true),
            ("2.0.1", "2.0.1", false),
            ("2.0.1", "2.0.0", false),
            ("2.1.0", "2.0.9", false),
            ("2.1.0-beta.1", "2.1.0", true),
            ("2.1.0-beta.2", "2.1.0-beta.10", true),
            ("2.1.0", "2.1.0-beta.9", false),
            // Back from the beta channel: no way down.
            ("2.1.0-beta.1", "2.0.7", false),
        ] {
            let manifest = manifest(offered, 100);
            let decision = decide(&manifest, &installation(runs, 1));
            assert_eq!(
                matches!(decision, Decision::Update(_)),
                newer,
                "{runs} -> {offered}: {decision:?}"
            );
            assert_eq!(decision == Decision::NotNewer, !newer);
        }
    }

    #[test]
    fn another_platform_gets_nothing() {
        let mut other = installation("2.0.0", 1);
        other.platform = "windows-aarch64".to_owned();
        assert_eq!(decide(&manifest("2.0.1", 100), &other), Decision::NoPackage);
    }

    #[test]
    fn a_rollout_reaches_its_share_and_only_grows() {
        let ids: Vec<RolloutId> = (0..4000_u32)
            .map(|index| {
                let mut id = [0_u8; 16];
                id[..4].copy_from_slice(&index.to_be_bytes());
                RolloutId(id)
            })
            .collect();
        let reached = |offered: &str, rollout: u8| -> Vec<bool> {
            let manifest = manifest(offered, rollout);
            ids.iter()
                .map(|id| {
                    let mut one = installation("2.0.0", 0);
                    one.rollout = *id;
                    matches!(decide(&manifest, &one), Decision::Update(_))
                })
                .collect()
        };
        let count = |reached: &[bool]| reached.iter().filter(|got| **got).count();
        assert_eq!(count(&reached("2.0.1", 0)), 0, "a rollout of 0 is a stop");
        assert_eq!(count(&reached("2.0.1", 100)), ids.len());
        let (ten, half) = (reached("2.0.1", 10), reached("2.0.1", 50));
        assert!((300..500).contains(&count(&ten)), "{}", count(&ten));
        assert!((1850..2150).contains(&count(&half)), "{}", count(&half));
        assert!(
            ten.iter().zip(&half).all(|(ten, half)| !ten || *half),
            "who had it keeps it when the rollout grows"
        );
        assert_ne!(ten, reached("2.0.2", 10), "another version, other people");
    }

    #[test]
    fn a_channel_has_one_name() {
        for channel in Channel::ALL {
            assert_eq!(Channel::from_slug(channel.slug()), Some(channel));
            assert!(crate::names::is_file_name(&channel.manifest_name()));
        }
        assert_eq!(Channel::from_slug("Stable"), None);
        assert_eq!(Channel::default(), Channel::Stable);
    }
}
