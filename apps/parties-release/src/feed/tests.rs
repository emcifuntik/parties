use super::*;

struct World {
    temp: tempfile::TempDir,
    secret: ReleaseSecret,
}

impl World {
    fn new() -> Self {
        Self {
            temp: tempfile::tempdir().expect("a directory"),
            secret: ReleaseSecret::generate().expect("a key"),
        }
    }

    fn out(&self) -> PathBuf {
        self.temp.path().join("feed")
    }

    fn package(&self, name: &str) -> PathBuf {
        self.package_for("stable", name)
    }

    /// A package whose client was made for `made_for`.
    fn package_for(&self, made_for: &str, name: &str) -> PathBuf {
        let folder = self.temp.path().join("dist").join(made_for);
        fs::create_dir_all(&folder).expect("made");
        let path = folder.join(name);
        let bytes = crate::testing::package(name, &format!("the bytes of {name}"), made_for);
        fs::write(&path, bytes).expect("written");
        path
    }

    fn sign(
        &self,
        channels: &[&str],
        rollout: u8,
        packages: &[PathBuf],
    ) -> Result<Vec<PathBuf>, ReleaseError> {
        self.sign_at("2026-12-22T10:20:30Z", channels, rollout, packages)
    }

    fn sign_at(
        &self,
        signed: &str,
        channels: &[&str],
        rollout: u8,
        packages: &[PathBuf],
    ) -> Result<Vec<PathBuf>, ReleaseError> {
        let signed = SignedAt::parse(signed).expect("a moment");
        let channels = channels
            .iter()
            .map(|name| Channel::parse(name).expect("a channel"));
        let terms = Terms {
            channels: channels.collect(),
            data: 1,
            rollout,
        };
        sign(&self.secret, &terms, signed, packages, &self.out())
    }
}

#[test]
fn a_release_is_signed_and_checked() {
    let world = World::new();
    let package = world.package("Parties-2.0.1-windows-x86_64-setup.exe");
    let packages = std::slice::from_ref(&package);
    // Two channels of one feed, each in a folder of its own.
    let written = world.sign(&["stable", "beta"], 10, packages);
    let place = |channel| world.out().join(channel).join("manifest");
    assert_eq!(written.expect("signed"), ["stable", "beta"].map(place));
    let lines = || verify(&world.secret.public(), &world.out()).expect("whole");
    let said = lines();
    assert_eq!(said.len(), 2);
    assert!(said[0].starts_with("stable: 2.0.1 ") && said[0].contains(" 10 %"));
    assert!(said[1].starts_with("beta: 2.0.1 "));

    // The same package again, from the feed itself: how the share of
    // the users is raised.
    let package = package.file_name().expect("a name");
    let package = world.out().join("stable").join(package);
    world
        .sign(&["stable"], 100, &[package])
        .expect("signed again");
    let said = lines();
    assert!(said[0].contains(" 100 %") && said[1].contains(" 10 %"));
}

#[test]
fn one_release_is_for_windows_and_for_the_mac() {
    let world = World::new();
    let names = [
        "Parties-2.0.1-windows-x86_64-setup.exe",
        "Parties-2.0.1-macos-x86_64.dmg",
        "Parties-2.0.1-macos-arm64.dmg",
    ];
    let packages = names.map(|name| world.package(name));
    let written = world.sign(&["stable"], 100, &packages).expect("signed");
    let lines = verify(&world.secret.public(), &world.out()).expect("whole");
    assert_eq!(lines.len(), 3);
    // Every kind of client finds the file of its own system.
    let sealed = fs::read(&written[0]).expect("there");
    let manifest = Manifest::open(&sealed, &world.secret.public()).expect("signed");
    let listed: Vec<_> = manifest
        .packages
        .iter()
        .map(|package| (package.platform.as_str(), package.name.as_str()))
        .collect();
    assert_eq!(
        listed,
        [
            ("macos-arm64", names[2]),
            ("macos-x86_64", names[1]),
            ("windows-x86_64", names[0]),
        ]
    );
}

#[test]
fn a_manifest_says_when_it_was_signed_and_never_goes_back() {
    let world = World::new();
    let package = world.package("Parties-2.0.1-windows-x86_64-setup.exe");
    let packages = std::slice::from_ref(&package);
    world
        .sign_at("2026-12-22T10:20:30Z", &["stable"], 10, packages)
        .expect("signed");
    let lines = || verify(&world.secret.public(), &world.out()).expect("whole");
    assert!(lines()[0].contains("signed 2026-12-22T10:20:30Z"));
    // A clock that is behind: clients would refuse the result.
    let refused = world
        .sign_at("2026-12-22T10:20:29Z", &["stable"], 100, packages)
        .expect_err("refused");
    assert!(refused.to_string().contains("clock"), "{refused}");
    assert!(lines()[0].contains("10 %"), "nothing was written");
    world
        .sign_at("2026-12-23T00:00:00Z", &["stable"], 100, packages)
        .expect("signed");
    assert!(lines()[0].contains("100 %"));
}

#[test]
fn a_feed_that_is_not_what_was_signed_is_found_out() {
    let world = World::new();
    let package = world.package_for("mixer", "Parties-2.0.1-windows-x86_64-setup.exe");
    world.sign(&["mixer"], 100, &[package]).expect("signed");
    let stranger = ReleaseSecret::generate().expect("a key").public();
    assert!(verify(&stranger, &world.out()).is_err(), "another key");

    // The folder of one channel in the place of another, and in one of
    // none.
    let mixer = world.out().join("mixer");
    let stable = world.out().join("stable");
    fs::rename(&mixer, &stable).expect("moved");
    let error = verify(&world.secret.public(), &world.out()).expect_err("found out");
    assert!(error.to_string().contains("another channel"), "{error}");
    let none = world.out().join("Mixer 2");
    fs::rename(&stable, &none).expect("moved");
    let error = verify(&world.secret.public(), &world.out()).expect_err("found out");
    assert!(error.to_string().contains("not named like"), "{error}");
    fs::rename(&none, &mixer).expect("moved back");
    // A folder without a manifest is no channel.
    fs::create_dir(world.out().join("notes")).expect("made");
    verify(&world.secret.public(), &world.out()).expect("whole");

    fs::write(
        mixer.join("Parties-2.0.1-windows-x86_64-setup.exe"),
        "something else",
    )
    .expect("written");
    assert!(verify(&world.secret.public(), &world.out()).is_err());
    assert!(
        verify(&world.secret.public(), world.temp.path()).is_err(),
        "no manifest at all"
    );
}

#[test]
fn what_makes_no_release_is_refused_before_anything_is_written() {
    let world = World::new();
    let good = world.package("Parties-2.0.1-windows-x86_64-setup.exe");
    let newer = world.package("Parties-2.0.2-windows-aarch64-setup.exe");
    let other = world.package("setup.exe");
    let newer_image = world.package("Parties-2.0.2-macos-arm64.dmg");
    let wrong_ending = world.package("Parties-2.0.1-macos-arm64-setup.exe");
    let test = world.package("Parties-2.1.0-rc.1-windows-x86_64-setup.exe");
    let one = good.clone();
    for (what, refused) in [
        ("no package", world.sign(&["stable"], 100, &[])),
        (
            "more than everybody",
            world.sign(&["stable"], 101, std::slice::from_ref(&good)),
        ),
        (
            "two versions",
            world.sign(&["stable"], 100, &[good.clone(), newer]),
        ),
        (
            "an image of another version",
            world.sign(&["stable"], 100, &[good.clone(), newer_image]),
        ),
        (
            "an installer for a Mac",
            world.sign(&["stable"], 100, &[good.clone(), wrong_ending]),
        ),
        (
            "one platform twice",
            world.sign(&["stable"], 100, &[good.clone(), good]),
        ),
        (
            "no channel",
            world.sign(&[], 100, std::slice::from_ref(&one)),
        ),
        (
            "a feature for everybody",
            world.sign(&["beta", "mixer"], 100, std::slice::from_ref(&one)),
        ),
        (
            "a test version on stable",
            world.sign(&["stable"], 100, std::slice::from_ref(&test)),
        ),
        (
            "a test version on stable and beta",
            world.sign(&["beta", "stable"], 100, std::slice::from_ref(&test)),
        ),
        ("an unknown name", world.sign(&["stable"], 100, &[other])),
    ] {
        assert!(refused.is_err(), "{what}");
        assert!(!world.out().exists(), "{what}");
    }
    let signed = world.sign(&["beta"], 100, std::slice::from_ref(&test));
    signed.expect("there it is right");
}

const SETUP: &str = "Parties-2.1.0-video.3-windows-x86_64-setup.exe";
const IMAGE: &str = "Parties-2.1.0-video.3-macos-arm64.dmg";

#[test]
fn a_package_goes_only_where_its_client_was_made_for() {
    for name in [SETUP, IMAGE] {
        for (made_for, channels, goes) in [
            ("video", &["video"][..], true),
            ("stable", &["beta"], true),
            ("beta", &["beta"], true),
            // The channel was forgotten when the client was built: everybody
            // on `video` would be offered the version they run, for ever.
            ("stable", &["video"], false),
            ("beta", &["video"], false),
            // The package of a feature for everybody: who never chose would
            // follow the feature from then on.
            ("video", &["beta"], false),
            ("video", &["video", "beta"], false),
            ("video", &["mixer"], false),
            // The last update of whoever takes it.
            ("-", &["beta"], false),
            ("-", &["video"], false),
        ] {
            let world = World::new();
            let package = world.package_for(made_for, name);
            let signed = world.sign(channels, 100, &[package]);
            let what = format!("{name} of {made_for} to {channels:?}");
            assert_eq!(signed.is_ok(), goes, "{what}");
            assert_eq!(world.out().exists(), goes, "{what}");
        }
    }
    // One wrong package among right ones.
    let world = World::new();
    let packages = [
        world.package_for("video", SETUP),
        world.package_for("stable", IMAGE),
    ];
    let error = world.sign(&["video"], 100, &packages).expect_err("refused");
    let said = error.to_string();
    assert!(
        said.contains(IMAGE) && said.contains("made for stable"),
        "{said}"
    );
    // And one that says nothing: whatever has the right name.
    for name in [SETUP, IMAGE] {
        let silent = world.temp.path().join(name);
        fs::write(&silent, "MZ").expect("written");
        let error = world.sign(&["video"], 100, &[silent]).expect_err("refused");
        assert!(error.to_string().contains("does not say"), "{error}");
    }
    assert!(!world.out().exists());
}

/// Puts a package whose client was made for `made_for` on `channel`, for
/// everybody: the manifest is whole and signed by the right key, by another
/// release command or by hand.
fn slip_in(world: &World, made_for: &str, channel: &str) -> PathBuf {
    let package = world.package_for(made_for, SETUP);
    let (version, packages) = list(std::slice::from_ref(&package)).expect("named right");
    let folder = world.out().join(channel);
    put_beside(std::slice::from_ref(&package), &folder).expect("copied");
    let manifest = Manifest {
        channel: Channel::parse(channel).expect("a channel"),
        signed: SignedAt::parse("2026-12-22T10:20:30Z").expect("a moment"),
        version,
        data: 1,
        rollout: 100,
        packages,
    };
    let sealed = manifest.seal(&world.secret).expect("sealed");
    fs::write(folder.join("manifest"), sealed).expect("written");
    package
}

#[test]
fn a_package_on_a_channel_it_was_not_made_for_is_found_out() {
    for (made_for, channel) in [("stable", "video"), ("video", "beta"), ("-", "beta")] {
        let world = World::new();
        slip_in(&world, made_for, channel);
        let error = verify(&world.secret.public(), &world.out()).expect_err("found out");
        let said = if made_for == "-" {
            "without an updater"
        } else {
            "was made for"
        };
        assert!(error.to_string().contains(said), "{error}");
    }
}

#[test]
fn whatever_got_out_can_be_taken_back() {
    for (made_for, channel) in [("stable", "video"), ("video", "beta"), ("-", "beta")] {
        let world = World::new();
        let package = slip_in(&world, made_for, channel);
        let packages = std::slice::from_ref(&package);
        let offered = || {
            let manifest = fs::read(world.out().join(channel).join("manifest")).expect("there");
            Manifest::open(&manifest, &world.secret.public())
                .expect("signed")
                .rollout
        };
        // One percent of the users is as wrong as all of them.
        world.sign(&[channel], 1, packages).expect_err("refused");
        assert_eq!(offered(), 100);
        world.sign(&[channel], 0, packages).expect("taken back");
        assert_eq!(offered(), 0);
        // It is still there, and still wrong.
        verify(&world.secret.public(), &world.out()).expect_err("found out");
        // And it keeps no other channel from its release.
        let right = world.package_for("mixer", SETUP);
        world.sign(&["mixer"], 100, &[right]).expect("signed");
    }
}

#[test]
fn a_release_is_taken_back_without_its_packages() {
    let world = World::new();
    let package = world.package("Parties-2.0.1-windows-x86_64-setup.exe");
    let written = world
        .sign(&["stable", "beta"], 100, &[package])
        .expect("signed");
    for channel in ["stable", "beta"] {
        let folder = world.out().join(channel);
        fs::remove_file(folder.join("Parties-2.0.1-windows-x86_64-setup.exe")).expect("gone");
    }
    let read = |path: &PathBuf| {
        let sealed = fs::read(path).expect("there");
        Manifest::open(&sealed, &world.secret.public()).expect("signed")
    };
    let before: Vec<Manifest> = written.iter().map(read).collect();
    let at = |signed| SignedAt::parse(signed).expect("a moment");

    // A clock that is behind: clients would not hear of it.
    let refused = take_back(&world.secret, at("2026-12-22T10:20:29Z"), &world.out());
    let refused = refused.expect_err("refused").to_string();
    assert!(refused.contains("clock"), "{refused}");
    assert_eq!(written.iter().map(read).collect::<Vec<_>>(), before);

    let signed = at("2026-12-23T08:00:00Z");
    let again = take_back(&world.secret, signed, &world.out()).expect("taken back");
    assert_eq!(again.len(), 2);
    for (path, before) in written.iter().zip(before) {
        let expected = Manifest {
            signed,
            rollout: 0,
            ..before
        };
        assert_eq!(read(path), expected);
    }
}

#[test]
fn nothing_is_taken_back_that_is_not_ours() {
    let world = World::new();
    let signed = SignedAt::parse("2026-12-23T08:00:00Z").expect("a moment");
    fs::create_dir_all(world.out()).expect("made");
    assert!(take_back(&world.secret, signed, &world.out()).is_err());
    let package = world.package("Parties-2.0.1-windows-x86_64-setup.exe");
    let written = world.sign(&["beta"], 100, &[package]).expect("signed");
    let before = fs::read(&written[0]).expect("there");
    let other = ReleaseSecret::generate().expect("a key");
    assert!(take_back(&other, signed, &world.out()).is_err());
    assert_eq!(fs::read(&written[0]).expect("there"), before);
}
