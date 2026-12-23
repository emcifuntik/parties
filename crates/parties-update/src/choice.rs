//! Whether a manifest offers this installation anything.

use sha2::{Digest as _, Sha256};

use semver::Version;

use crate::channel::Channel;
use crate::manifest::{Manifest, Package};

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
    /// The channel the client that runs was made for.
    pub build: Channel,
    /// The version of the user's data here.
    pub data: u32,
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
    /// It could not open the data that is here.
    DataTooNew,
    /// There is a newer version, and its rollout has not reached this
    /// installation.
    HeldBack,
    /// There is a newer version, and none of its packages is for this
    /// platform.
    NoPackage,
    /// Install this.
    Update(&'a Package),
}

/// Whether a client made for `build` that takes a release of `channel`
/// becomes another build, and not only a newer one: into a feature, out of
/// one, or from one to another. `stable` and `beta` are the same client at
/// two times.
fn changes_build(build: &Channel, channel: &Channel) -> bool {
    build != channel && (build.is_feature() || channel.is_feature())
}

/// Decides what `manifest` means for `installation`, which follows the
/// channel of the manifest.
///
/// | The step | Offered |
/// |---|---|
/// | Within a channel, or between `stable` and `beta` | Only a newer version, whoever signed an older one |
/// | Into a feature, or out of one | What is there now, whatever its version: the user asked for that build |
///
/// In both, nothing that could not open the data that is here.
#[must_use]
pub fn decide<'a>(manifest: &'a Manifest, installation: &Installation) -> Decision<'a> {
    let changes_build = changes_build(&installation.build, &manifest.channel);
    if manifest.version <= installation.version && !changes_build {
        return Decision::NotNewer;
    }
    let Some(package) = manifest
        .packages
        .iter()
        .find(|package| package.platform == installation.platform)
    else {
        return Decision::NoPackage;
    };
    if manifest.data < installation.data {
        return Decision::DataTooNew;
    }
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
            data: 3,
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
            build: Channel::Stable,
            data: 3,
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
    fn an_older_version_is_offered_only_with_a_change_of_build() {
        let (stable, beta) = ("stable", "beta");
        for (build, channel, any_version) in [
            (stable, stable, false),
            (beta, beta, false),
            ("mixer", "mixer", false),
            (stable, beta, false),
            (beta, stable, false),
            (stable, "mixer", true),
            (beta, "mixer", true),
            ("mixer", stable, true),
            ("mixer", beta, true),
            ("mixer", "tabs", true),
        ] {
            for (offered, higher) in [("2.0.9", false), ("2.1.0", false), ("2.1.1", true)] {
                let channel = Channel::parse(channel).expect("a channel");
                let manifest = Manifest {
                    channel,
                    ..manifest(offered, 100)
                };
                let runs = Installation {
                    build: Channel::parse(build).expect("a channel"),
                    ..installation("2.1.0", 1)
                };
                let expected = if higher || any_version {
                    Decision::Update(&manifest.packages[0])
                } else {
                    Decision::NotNewer
                };
                let what = format!("{build} -> {} {offered}", manifest.channel);
                assert_eq!(decide(&manifest, &runs), expected, "{what}");
            }
        }
    }

    #[test]
    fn what_cannot_open_the_data_is_never_offered() {
        for build in ["stable", "beta", "mixer"] {
            for channel in ["stable", "beta", "mixer", "tabs"] {
                for offered in ["2.0.9", "2.1.0", "2.1.1"] {
                    let manifest = |data| Manifest {
                        channel: Channel::parse(channel).expect("a channel"),
                        data,
                        ..manifest(offered, 100)
                    };
                    let runs = Installation {
                        build: Channel::parse(build).expect("a channel"),
                        ..installation("2.1.0", 1)
                    };
                    let what = format!("{build} -> {channel} {offered}");
                    // The data here is of version 3.
                    let older = manifest(2);
                    let decision = decide(&older, &runs);
                    assert!(
                        matches!(decision, Decision::DataTooNew | Decision::NotNewer),
                        "{what}: {decision:?}"
                    );
                    // What opens newer data opens this, and is as good as
                    // one that opens just this.
                    let (same, newer) = (manifest(3), manifest(4));
                    let offers = |manifest| matches!(decide(manifest, &runs), Decision::Update(_));
                    assert_eq!(offers(&same), offers(&newer), "{what}");
                    assert_eq!(offers(&same), decision == Decision::DataTooNew, "{what}");
                }
            }
        }
    }

    #[test]
    fn a_change_of_build_waits_for_its_rollout_and_its_platform() {
        let runs = Installation {
            build: Channel::parse("mixer").expect("a channel"),
            ..installation("2.1.0", 1)
        };
        assert_eq!(decide(&manifest("2.0.9", 0), &runs), Decision::HeldBack);
        let other = Installation {
            platform: "macos-arm64".to_owned(),
            ..runs
        };
        assert_eq!(decide(&manifest("2.0.9", 100), &other), Decision::NoPackage);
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
}
