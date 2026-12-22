//! Images that hold something else than the client of the manifest.

use super::*;

/// How the log says that a client does not start on this macOS.
const FOR_ANOTHER_SYSTEM: &str = "not for this version of the system";

/// What an image that is refused holds, and what the log says about it.
struct Wrong {
    what: &'static str,
    fill: Box<dyn Fn(&Path) + Send>,
    reason: &'static str,
}

impl Wrong {
    fn new(
        what: &'static str,
        reason: &'static str,
        fill: impl Fn(&Path) + Send + 'static,
    ) -> Self {
        let fill = Box::new(fill);
        Self { what, fill, reason }
    }

    /// An image with a client that `spoil` changes after it was signed.
    fn spoiled(
        what: &'static str,
        reason: &'static str,
        client: StandIn<'static>,
        spoil: impl Fn(&Path) + Send + 'static,
    ) -> Self {
        Self::new(what, reason, move |shown| {
            let app = shown.join(mac::APP);
            client.put(&app);
            spoil(&app);
        })
    }

    fn all(world: &World) -> Vec<Self> {
        let good = StandIn::of("2.0.1");
        let (no_app, not_met) = ("has no Parties.app", "failed to satisfy specified code");
        let (too_new, says_none) = (Some("99.0"), None);
        let needs =
            move |system| move |shown: &Path| StandIn { system, ..good }.put(&shown.join(mac::APP));
        let old = world.app.clone();
        let program = writes_into(&world.temp.path().join("diary"));
        vec![
            Self::new("nothing", no_app, |_| ()),
            Self::new("a link to a client", no_app, move |shown| {
                std::os::unix::fs::symlink(&old, shown.join(mac::APP)).expect("linked");
            }),
            Self::new("another name", no_app, move |shown| {
                good.put(&shown.join("Client.app"));
            }),
            Self::new("another program", not_met, move |shown| {
                let identifier = "org.parties.other";
                StandIn { identifier, ..good }.put(&shown.join(mac::APP));
            }),
            Self::new("another version", not_met, |shown| {
                StandIn::of("2.0.2").put(&shown.join(mac::APP));
            }),
            Self::new("a newer macOS", FOR_ANOTHER_SYSTEM, needs(too_new)),
            Self::new("no word of the macOS", FOR_ANOTHER_SYSTEM, needs(says_none)),
            Self::new("no signature", "not signed at all", move |shown| {
                let signed = false;
                StandIn { signed, ..good }.put(&shown.join(mac::APP));
            }),
            Self::spoiled("a new file", "sealed resource", good, |app| {
                fs::create_dir(app.join("Contents/Resources")).expect("made");
                fs::write(app.join("Contents/Resources/more"), b"more").expect("written");
            }),
            Self::spoiled(
                "a new version",
                "Info.plist",
                StandIn::of("2.0.0"),
                move |app| {
                    fs::write(app.join("Contents/Info.plist"), good.info()).expect("written");
                },
            ),
            Self::new(
                "another program inside",
                "invalid signature",
                move |shown| {
                    let app = shown.join(mac::APP);
                    StandIn {
                        runs: &program,
                        ..good
                    }
                    .put(&app);
                    let mut signed = fs::read(executable_of(&app)).expect("read");
                    let line = signed
                        .windows(LINE.len())
                        .position(|bytes| bytes == LINE.as_bytes())
                        .expect("in the program");
                    signed[line] ^= 1;
                    fs::write(executable_of(&app), signed).expect("written");
                },
            ),
        ]
    }
}

#[test]
fn what_is_not_the_client_of_the_manifest_changes_nothing() {
    let world = World::new();
    // Making an image takes seconds: all of them at once.
    let images: Vec<_> = std::thread::scope(|scope| {
        let made: Vec<_> = Wrong::all(&world)
            .into_iter()
            .map(|Wrong { what, fill, reason }| {
                let world = &world;
                scope.spawn(move || (what, world.image(|shown| fill(shown)), reason))
            })
            .collect();
        made.into_iter()
            .map(|image| image.join().expect("made"))
            .collect()
    });
    for (what, image, reason) in images {
        let error = world.install(&image, None).expect_err(what);
        assert!(error.to_string().contains(reason), "{what}: {error}");
        // The user is told about the one they can do something about.
        assert_eq!(
            matches!(error, StartError::System(_)),
            reason == FOR_ANOTHER_SYSTEM,
            "{what}: {error:?}"
        );
        world.is_untouched();
    }
    let no_image = world.temp.path().join("no.dmg");
    fs::write(&no_image, "the bytes of no image").expect("written");
    assert!(world.install(&no_image, None).is_err());
    world.is_untouched();
}

#[test]
fn a_client_for_the_macos_that_runs_is_taken_and_for_the_next_one_not() {
    let system = system_version();
    let [major, minor, patch] = system;
    assert!(major >= 13, "what the client itself needs: {system:?}");
    let world = World::new();
    let app = world.temp.path().join("New.app");
    let fits = |needs: &str| {
        let system_needed = Some(needs);
        let _ = fs::remove_dir_all(&app);
        StandIn {
            system: system_needed,
            ..StandIn::of("2.0.1")
        }
        .put(&app);
        let image = Path::new("no image");
        check(&app, &world.update(image), system)
    };
    for needs in [
        "9.0".to_owned(),
        format!("{major}"),
        format!("{major}.{minor}"),
        format!("{major}.{minor}.{patch}"),
    ] {
        assert_eq!(fits(&needs), Ok(()), "{needs} on {system:?}");
    }
    for needs in [
        format!("{major}.{minor}.{}", patch + 1),
        // More, although its first digit is less.
        format!("{major}.{}", minor + 10),
        format!("{}.0", major + 1),
        "100.0".to_owned(),
    ] {
        let refused = fits(&needs);
        assert!(
            matches!(refused, Err(StartError::System(_))),
            "{needs}: {refused:?}"
        );
    }
}
