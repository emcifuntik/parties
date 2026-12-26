use super::*;

fn read(args: &[&str]) -> Result<Command, CliError> {
    parse(args.iter().map(OsString::from))
}

#[test]
fn every_command_is_read() {
    let key = parties_update::ReleaseSecret::generate()
        .expect("a key")
        .public();
    let digits = key.to_string();
    assert_eq!(
        read(&["keygen", "e/release.key"]),
        Ok(Command::Keygen("e/release.key".into()))
    );
    assert_eq!(
        read(&["public-key", "release.key"]),
        Ok(Command::PublicKey("release.key".into()))
    );
    assert_eq!(
        read(&["macos-app", "--out", "out", "--binary", "parties"]),
        Ok(Command::MacosApp(macos::Order {
            binary: "parties".into(),
            out: "out".into(),
            sign_with: None,
            do_not_start: false,
        }))
    );
    assert_eq!(
        read(&[
            "macos-image",
            "--notarise-with",
            "profile",
            "--sign-with",
            "identity",
            "--out",
            "out",
            "--binary",
            "parties",
            "--do-not-start",
        ]),
        Ok(Command::MacosImage {
            order: macos::Order {
                binary: "parties".into(),
                out: "out".into(),
                sign_with: Some("identity".to_owned()),
                do_not_start: true,
            },
            notarise_with: Some(Notary {
                profile: "profile".to_owned(),
                keychain: None,
            }),
        })
    );
    assert_eq!(
        read(&[
            "windows",
            "--feed",
            "https://u.example",
            "--out",
            "out",
            "--key",
            &digits,
            "--channel",
            "mixer",
            "--sign-with",
            "sign.cmd",
            "--publisher",
            "Parties",
        ]),
        Ok(Command::Windows(Order {
            out: "out".into(),
            feed: Some("https://u.example".to_owned()),
            key: Some(digits.clone()),
            channel: Some("mixer".to_owned()),
            publisher: Some("Parties".to_owned()),
            sign_with: Some("sign.cmd".into()),
            without_updates: false,
        }))
    );
    assert_eq!(
        read(&[
            "manifest",
            "--secret",
            "release.key",
            "--channel",
            "stable",
            "--channel",
            "beta",
            "--data",
            "3",
            "--rollout",
            "5",
            "--out",
            "feed",
            "setup.exe",
        ]),
        Ok(Command::Manifest {
            secret: "release.key".into(),
            out: "feed".into(),
            terms: Terms {
                channels: vec![Channel::Stable, Channel::Beta],
                data: 3,
                rollout: 5,
            },
            packages: vec!["setup.exe".into()],
        })
    );
    assert_eq!(
        read(&["verify", "feed", "--key", &digits]),
        Ok(Command::Verify {
            key,
            folder: "feed".into()
        })
    );
    assert_eq!(
        read(&["licences", "server", "--out", "dist"]),
        Ok(Command::Licences {
            product: Product::Server,
            target: None,
            out: "dist".into(),
        })
    );
    assert_eq!(
        read(&["licences", "android", "--out", "dist"]),
        Ok(Command::Licences {
            product: Product::Android,
            target: None,
            out: "dist".into(),
        })
    );
    assert_eq!(
        read(&["licences", "client", "--target", "a-b-c", "--out", "dist"]),
        Ok(Command::Licences {
            product: Product::Client,
            target: Some("a-b-c".to_owned()),
            out: "dist".into(),
        })
    );
    assert_eq!(read(&["--help"]), Ok(Command::Help));
}

#[test]
fn the_stages_of_the_installer_are_read() {
    assert_eq!(
        read(&["windows-programs", "--out", "programs", "--without-updates"]),
        Ok(Command::WindowsPrograms(Order {
            out: "programs".into(),
            without_updates: true,
            ..Order::default()
        }))
    );
    let words = "windows-installer --programs programs --out dist --publisher Parties";
    assert_eq!(
        read(&words.split(' ').collect::<Vec<_>>()),
        Ok(Command::WindowsInstaller {
            programs: "programs".into(),
            out: "dist".into(),
            publisher: Some("Parties".to_owned()),
        })
    );
    // Neither of them signs.
    for wrong in [
        "windows-programs --out programs --without-updates --sign-with sign.cmd",
        "windows-installer --programs programs --out dist --sign-with sign.cmd",
        "windows-installer --out dist",
        "windows-installer --programs programs",
        "windows-installer --programs programs --out dist more",
    ] {
        assert!(read(&wrong.split(' ').collect::<Vec<_>>()).is_err());
    }
}

#[test]
fn the_keychain_goes_with_the_credentials_in_it() {
    let words = "macos-image --binary parties --out dist --sign-with identity --keychain k";
    let mut words: Vec<_> = words.split(' ').collect();
    assert!(read(&words).is_err());
    words.extend(["--notarise-with", "profile"]);
    let Ok(Command::MacosImage {
        notarise_with: Some(notary),
        ..
    }) = read(&words)
    else {
        panic!("an image Apple looks at");
    };
    assert_eq!(notary.keychain.as_deref(), Some("k".as_ref()));
}

#[test]
fn a_command_line_that_is_not_one_does_nothing() {
    for args in [
        &[][..],
        &["release"],
        &["keygen"],
        &["keygen", "one", "two"],
        &["keygen", "--print", "one"],
        &["macos-app", "--out", "out"],
        &["macos-app", "--out", "out", "--binary", "one", "two"],
        &[
            "macos-app",
            "--out",
            "out",
            "--binary",
            "one",
            "--notarise-with",
            "two",
        ],
        &["macos-image", "--out", "out"],
        &["windows"],
        &["windows", "--out"],
        &["windows", "--out", "one", "--out", "two"],
        &["windows", "--out", "one", "two"],
        &["licences", "--out", "dist"],
        &["licences", "server"],
        &["licences", "toaster", "--out", "dist"],
        &["take-back", "feed"],
        &["take-back", "--secret", "key"],
        &["plan", "--version", "2.0.1", "--channel", "beta", "feed"],
        &["verify", "feed"],
        &["verify", "feed", "--key", "00"],
    ] {
        assert!(read(args).is_err(), "{args:?}");
    }
}

#[test]
fn the_release_key_may_come_from_the_standard_input() {
    assert_eq!(
        read(&["take-back", "--secret", "-", "feed"]),
        Ok(Command::TakeBack {
            secret: "-".into(),
            folder: "feed".into(),
        })
    );
}

#[test]
fn a_release_has_to_say_where_it_goes_and_what_it_opens() {
    let read = |words: &str| {
        let words = format!("manifest --secret s --out o {words}");
        read(&words.split(' ').collect::<Vec<_>>())
    };
    let Ok(Command::Manifest { terms, .. }) = read("--channel mixer --data 1 p") else {
        panic!("a feature");
    };
    assert_eq!(terms.channels, [Channel::parse("mixer").expect("a name")]);
    assert_eq!(terms.rollout, 100);
    for wrong in [
        "p",
        "--data 1 p",
        "--channel beta p",
        "--channel beta --data 1",
        "--channel beta --data 0 p",
        "--channel beta --data new p",
        "--channel beta --data 1 --data 2 p",
        "--channel Beta --data 1 p",
        "--channel ../beta --data 1 p",
        "--channel features --data 1 p",
        "--channel beta --channel beta --data 1 p",
        "--channel beta --data 1 --rollout 101 p",
    ] {
        assert!(read(wrong).is_err(), "{wrong}");
    }
}

#[test]
fn the_key_is_never_said() {
    let temp = tempfile::tempdir().expect("a directory");
    let path = temp.path().join("release.key");
    let said = run(&Command::Keygen(path.clone())).expect("a key");
    let file = std::fs::read_to_string(&path).expect("read");
    let secret = file.lines().nth(1).expect("the key");
    assert!(!said.contains(secret));
    let public = run(&Command::PublicKey(path)).expect("the public half");
    assert!(said.contains(&public) && public != secret);
}
