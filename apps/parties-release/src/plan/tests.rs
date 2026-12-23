use std::fs;

use parties_update::release_files::package_name;
use parties_update::{Package, ReleaseSecret, SignedAt};

use super::*;

/// The manifests that are out.
struct Out {
    feed: tempfile::TempDir,
    secret: ReleaseSecret,
}

const PLATFORMS: [&str; 3] = ["macos-arm64", "macos-x86_64", "windows-x86_64"];

impl Out {
    fn with(manifests: &[(&str, &str, u8)]) -> Self {
        let out = Self {
            feed: tempfile::tempdir().expect("a directory"),
            secret: ReleaseSecret::generate().expect("a key"),
        };
        for (channel, version, rollout) in manifests {
            let version = parse_version(version).expect("a version");
            let packages = PLATFORMS.map(|platform| Package {
                platform: platform.to_owned(),
                size: 1,
                sha256: [7; 32],
                name: package_name(&version, platform).expect("a name"),
            });
            let manifest = Manifest {
                channel: Channel::parse(channel).expect("a channel"),
                signed: SignedAt::parse("2026-12-22T10:20:30Z").expect("a moment"),
                version,
                data: 4,
                rollout: *rollout,
                packages: packages.to_vec(),
            };
            let folder = out.feed.path().join(channel);
            fs::create_dir_all(&folder).expect("made");
            let sealed = manifest.seal(&out.secret).expect("sealed");
            fs::write(folder.join("manifest"), sealed).expect("written");
        }
        out
    }

    fn plan(&self, version: &str, channel: &str, rollout: Option<&str>) -> Result<Plan, String> {
        let wish = Wish {
            version: version.to_owned(),
            channel: channel.to_owned(),
            rollout: rollout.map(str::to_owned),
        };
        let key = self.secret.public();
        plan(&wish, &key, self.feed.path()).map_err(|error| error.to_string())
    }

    /// The channels, whether it is built, and the share.
    fn comes_to(&self, version: &str, channel: &str, rollout: Option<&str>) -> (String, bool, u8) {
        let plan = self.plan(version, channel, rollout).expect("a plan");
        let channels: Vec<_> = plan.channels.iter().map(Channel::as_str).collect();
        (channels.join(" "), plan.out.is_none(), plan.rollout)
    }

    fn refusal(&self, version: &str, channel: &str, rollout: Option<&str>) -> String {
        self.plan(version, channel, rollout).expect_err("refused")
    }
}

#[test]
fn a_version_windows_cannot_carry_is_refused_before_it_is_built() {
    let out = Out::with(&[]);
    for version in [
        "2.1.65536",
        "2.1.70000",
        "2.1.20261223",
        "2.1.12345678901",
        "2.70000.0-beta.1",
        "70000.0.0",
    ] {
        let said = out.refusal(version, "beta", None);
        assert!(said.contains("a number above 65535"), "{version}: {said}");
    }
    let beta = ("beta".to_owned(), true, 100);
    assert_eq!(out.comes_to("2.65535.65535", "beta", None), beta);
    // The number of a test version is a text there.
    assert_eq!(out.comes_to("2.1.0-beta.70000", "beta", None), beta);
}

#[test]
fn what_was_typed_is_read_strictly_and_never_repeated() {
    let out = Out::with(&[]);
    for version in [
        "",
        "2.0",
        "v2.0.1",
        "2.0.1 ",
        " 2.0.1",
        "2.0.1+build",
        "2.0.1\n::set-env name=PATH::evil",
        "<b>2.0.1</b>",
        "2.0.1; rm -rf /",
        "$(id)",
        "`id`",
        "../2.0.1",
        "2.0.1'\"",
    ] {
        let said = out.refusal(version, "beta", None);
        assert!(said.contains("such as 2.1.0"), "{version}: {said}");
        assert!(version.is_empty() || !said.contains(version), "{said}");
    }
    for channel in [
        "",
        "Beta",
        "beta ",
        "features",
        "a/b",
        "../beta",
        "$(id)",
        "beta\nbuild=false",
        "<script>",
        "-x",
        "beta stable",
    ] {
        let said = out.refusal("2.0.1", channel, None);
        assert!(said.contains("such as new-mixer"), "{channel}: {said}");
        assert!(!said.contains('$') && !said.contains('<') && !said.contains('\n'));
    }
    for rollout in [
        "", "101", "-1", "00", "+5", "010", "10%", "1e1", "256", "$(id)", " 10",
    ] {
        let said = out.refusal("2.0.1", "beta", Some(rollout));
        assert!(said.contains("from 0 to 100"), "{rollout}: {said}");
    }
}

#[test]
fn a_new_version_is_built_and_goes_to_everybody() {
    let out = Out::with(&[("stable", "2.0.1", 100), ("beta", "2.0.1", 100)]);
    let plan = |version, channel, rollout| out.comes_to(version, channel, rollout);
    assert_eq!(
        plan("2.0.2", "stable", None),
        ("stable beta".to_owned(), true, 100)
    );
    assert_eq!(
        plan("2.1.0-beta.1", "beta", Some("10")),
        ("beta".to_owned(), true, 10)
    );
    // A feature is what it is, whatever the others have.
    assert_eq!(
        plan("2.0.1", "video", None),
        ("video".to_owned(), true, 100)
    );
    let lines = out.plan("2.0.2", "stable", None).expect("a plan").lines();
    assert_eq!(
        lines,
        "version=2.0.2\nchannels=stable beta\nbuild=true\nrollout=100\ndata=\nfiles="
    );
}

#[test]
fn a_version_may_not_go_everywhere() {
    let out = Out::with(&[("stable", "2.0.1", 100), ("beta", "2.1.0-beta.2", 100)]);
    for (version, channel, words) in [
        ("2.0.1-beta.1", "stable", "test version"),
        ("0.0.0", "beta", "begin with 2"),
        ("1.4.2", "stable", "begin with 2"),
        ("2.0.0", "stable", "2.0.1 is out on stable already"),
        ("2.0.5", "beta", "2.1.0-beta.2 is out on beta already"),
        ("2.1.0-beta.1", "beta", "2.1.0-beta.2 is out"),
    ] {
        let said = out.refusal(version, channel, None);
        assert!(said.contains(words), "{version} on {channel}: {said}");
    }
    // One build for each version: those who tried it on the one channel would
    // have another one under the same number.
    let out = Out::with(&[("beta", "2.0.1", 100)]);
    let said = out.refusal("2.0.1", "stable", None);
    assert!(said.contains("is out on beta already"), "{said}");
}

#[test]
fn a_version_that_is_out_is_not_built_again() {
    let out = Out::with(&[("stable", "2.0.1", 10), ("beta", "2.0.1", 10)]);
    let plan = |rollout| out.comes_to("2.0.1", "stable", rollout);
    // Without a number it stays as it is: whoever only starts it again does
    // not give it to everybody.
    assert_eq!(plan(None), ("stable beta".to_owned(), false, 10));
    assert_eq!(plan(Some("50")), ("stable beta".to_owned(), false, 50));
    let whole = out.plan("2.0.1", "stable", Some("50")).expect("a plan");
    assert_eq!(
        whole.files(),
        [
            "Parties-2.0.1-macos-arm64.dmg",
            "parties-2.0.1-aarch64-apple-darwin.cdx.json",
            "Parties-2.0.1-macos-x86_64.dmg",
            "parties-2.0.1-x86_64-apple-darwin.cdx.json",
            "Parties-2.0.1-windows-x86_64-setup.exe",
            "parties-2.0.1-x86_64-pc-windows-msvc.cdx.json",
            "parties-setup-2.0.1-x86_64-pc-windows-msvc.cdx.json",
        ]
    );
    assert!(
        whole
            .lines()
            .contains("\nbuild=false\nrollout=50\ndata=4\n")
    );

    // A try that got no further than the first channel is finished.
    let half = Out::with(&[("stable", "2.0.1", 100), ("beta", "2.0.1-beta.3", 100)]);
    assert_eq!(
        half.comes_to("2.0.1", "stable", None),
        ("stable beta".to_owned(), false, 100)
    );
}

#[test]
fn nothing_newer_goes_away_for_a_release_on_stable() {
    let out = Out::with(&[("stable", "2.0.1", 100), ("beta", "2.1.0-beta.1", 100)]);
    for (version, builds) in [("2.0.2", true), ("2.0.1", false)] {
        let (channels, is_built, _) = out.comes_to(version, "stable", None);
        assert_eq!((channels.as_str(), is_built), ("stable", builds));
    }
}

#[test]
fn a_release_is_taken_back_where_it_is() {
    let both = Out::with(&[("stable", "2.0.1", 100), ("beta", "2.0.1", 100)]);
    let plan = |out: &Out| out.comes_to("2.0.1", "stable", Some("0"));
    assert_eq!(plan(&both), ("stable beta".to_owned(), false, 0));
    for beta in ["2.0.1-beta.3", "2.1.0-beta.1"] {
        let other = Out::with(&[("stable", "2.0.1", 100), ("beta", beta, 100)]);
        assert_eq!(plan(&other), ("stable".to_owned(), false, 0), "{beta}");
    }
    let alone = Out::with(&[("stable", "2.0.1", 100)]);
    assert_eq!(plan(&alone), ("stable".to_owned(), false, 0));
    // Not what never was out.
    let said = both.refusal("2.0.2", "stable", Some("0"));
    assert!(said.contains("2.0.2 is not out on stable"), "{said}");
    // And started again without a number it does not come back.
    let taken = Out::with(&[("beta", "2.0.1", 0)]);
    assert_eq!(
        taken.comes_to("2.0.1", "beta", None),
        ("beta".to_owned(), false, 0)
    );
}

#[test]
fn only_what_the_release_key_signed_counts_as_out() {
    let out = Out::with(&[("beta", "2.0.1", 100)]);
    let strange = Out {
        feed: out.feed,
        secret: ReleaseSecret::generate().expect("a key"),
    };
    let said = strange.refusal("2.0.2", "beta", None);
    assert!(said.contains("not signed by the release key"), "{said}");
}
