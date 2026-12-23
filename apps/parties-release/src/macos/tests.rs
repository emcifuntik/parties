use super::*;

#[test]
fn the_bundle_has_the_client_where_its_plist_says() {
    let temp = tempfile::tempdir().expect("a directory");
    let out = temp.path().join("out");
    // What an older bundle had is gone.
    let old = out.join(APP).join("Contents").join("old");
    fs::create_dir_all(&old).expect("made");
    let app = lay_out(&out, b"new", b"ours", "theirs").expect("laid out");
    assert!(!old.exists());
    let contents = app.join("Contents");
    assert_eq!(
        fs::read(contents.join("MacOS").join(EXECUTABLE)).expect("there"),
        b"new"
    );
    let resource = |name: &str| fs::read(contents.join("Resources").join(name));
    assert_eq!(resource("AppIcon.icns").expect("there"), ICON);
    assert_eq!(resource("LICENSE.txt").expect("there"), b"ours");
    assert_eq!(resource(NOTICES_FILE).expect("there"), b"theirs");

    let info = fs::read_to_string(contents.join("Info.plist")).expect("there");
    let value = |key: &str| {
        let after = info.split(&format!("<key>{key}</key>")).nth(1)?;
        let text = after.split("<string>").nth(1)?;
        Some(text.split("</string>").next()?.to_owned())
    };
    assert_eq!(value("CFBundleExecutable").as_deref(), Some(EXECUTABLE));
    // A client refuses an update that is called otherwise.
    assert_eq!(
        value("CFBundleIdentifier").as_deref(),
        Some(parties_update::mac::IDENTIFIER)
    );
    assert_eq!(value("CFBundleIconFile").as_deref(), Some("AppIcon"));
    assert_eq!(
        value("CFBundleShortVersionString").as_deref(),
        Some(env!("CARGO_PKG_VERSION"))
    );
    assert!(!info.contains('@'));
    // A client puts nothing in its place that does not say which macOS
    // it needs.
    let system = value("LSMinimumSystemVersion").expect("said");
    assert!(system.split('.').all(|part| part.parse::<u32>().is_ok()));
    // Without these the system ends a client that asks for a device.
    for device in ["Microphone", "Camera"] {
        let why = value(&format!("NS{device}UsageDescription")).expect("said why");
        assert!(!why.is_empty());
    }
    assert!(info.contains("<string>parties</string>\n            </array>"));
}

#[test]
fn apple_accepts_with_its_last_word() {
    let said = |last: &str| {
        format!(
            "Conducting pre-submission checks\nCurrent status: In Progress...\n\
             Processing complete\n  id: 1\n  status: {last}\n"
        )
    };
    assert!(accepted(&said("Accepted")));
    assert!(!accepted(&said("Invalid")));
    assert!(!accepted("status: Accepted\nstatus: Invalid"));
    assert!(!accepted(""));
}

#[test]
fn apple_is_not_asked_about_an_image_without_a_signature() {
    let error = image(&Order::default(), Some(&Notary::default())).expect_err("refused");
    assert!(error.to_string().contains("--sign-with"), "{error}");
}

#[test]
fn an_image_is_signed_for_what_its_client_was_made_for() {
    let signed = |identity| {
        let command = image_signature(Path::new("Parties.dmg"), "org.x.video", identity);
        let args = command.get_args().map(|arg| arg.to_string_lossy());
        args.collect::<Vec<_>>().join(" ")
    };
    assert_eq!(
        signed(None),
        "--force --identifier org.x.video --sign - Parties.dmg"
    );
    assert_eq!(
        signed(Some("Somebody")),
        "--force --identifier org.x.video --timestamp --sign Somebody Parties.dmg"
    );
}

#[test]
fn the_credentials_are_looked_for_in_the_keychain_that_was_named() {
    let mut notary = Notary {
        profile: "release".to_owned(),
        keychain: None,
    };
    let asked = |notary: &Notary| {
        let command = submission(Path::new("Parties.dmg"), notary);
        let args = command.get_args().map(|arg| arg.to_string_lossy());
        args.collect::<Vec<_>>().join(" ")
    };
    let usual = "notarytool submit Parties.dmg --wait --keychain-profile release";
    assert_eq!(asked(&notary), usual);
    notary.keychain = Some("signing.keychain-db".into());
    assert_eq!(
        asked(&notary),
        format!("{usual} --keychain signing.keychain-db")
    );
}

#[test]
fn what_was_not_checked_is_said() {
    let path = PathBuf::from("dist").join(APP);
    let said = |version| {
        let path = path.clone();
        Outcome { path, version }.to_string()
    };
    assert_eq!(said(VersionCheck::Passed), path.display().to_string());
    assert!(said(VersionCheck::DoesNotRun).contains("not checked: it does not run"));
    assert!(said(VersionCheck::NotStarted).contains("not checked: it was not started"));
}

/// An executable for the processor `arch` that says `says`, whatever it
/// is asked, and leaves the file `started` in `folder`: a stand-in for
/// the client, made for the channel `video`.
#[cfg(target_os = "macos")]
fn stand_in(folder: &Path, arch: &str, says: &str) -> PathBuf {
    let (source, built) = (folder.join("client.c"), folder.join("client"));
    let mark = folder.join("started");
    let code = format!(
        "#include <stdio.h>\n\
         __attribute__((used)) const char made_for[] = \"PARTIES-MADE-FOR video\\n\";\n\
         int main(void) {{ return !fopen({mark:?}, \"w\") || puts(\"{says}\") < 0; }}\n"
    );
    fs::write(&source, code).expect("written");
    run(Command::new("/usr/bin/cc")
        .args(["-arch", arch, "-o"])
        .args([&built, &source]))
    .expect("built");
    built
}

/// The two kinds of Mac, as `cc` names them: this one and the other.
#[cfg(target_os = "macos")]
const ARCHS: [&str; 2] = if cfg!(target_arch = "aarch64") {
    ["arm64", "x86_64"]
} else {
    ["x86_64", "arm64"]
};

#[cfg(target_os = "macos")]
#[test]
fn a_client_of_another_version_is_not_packed() {
    let temp = tempfile::tempdir().expect("a directory");
    for says in ["Parties 1.9.9", &format!("Parties {VERSION}1"), VERSION, ""] {
        let order = Order {
            binary: stand_in(temp.path(), ARCHS[0], says),
            out: temp.path().join("out"),
            ..Order::default()
        };
        for refused in [bundle(&order), image(&order, None)] {
            let error = refused.expect_err(says).to_string();
            assert!(
                error.contains("is not the client of this version"),
                "{error}"
            );
        }
        assert!(!order.out.exists(), "nothing is left to be published");
    }
}

#[cfg(target_os = "macos")]
#[test]
fn a_client_that_does_not_run_here_is_packed_and_not_checked() {
    let temp = tempfile::tempdir().expect("a directory");
    let binary = stand_in(temp.path(), ARCHS[1], &format!("Parties {VERSION}"));
    // A Mac may have what runs programs of the other kind.
    let runs = Command::new(&binary).output().is_ok();
    let order = Order {
        binary,
        out: temp.path().join("out"),
        ..Order::default()
    };
    let made = bundle(&order).expect("made and signed");
    assert_eq!(made.version == VersionCheck::Passed, runs);
    assert!(made.path.join("Contents/MacOS").join(EXECUTABLE).exists());
}

#[cfg(target_os = "macos")]
#[test]
fn a_client_is_not_started_where_it_must_not_be() {
    let temp = tempfile::tempdir().expect("a directory");
    let started = temp.path().join("started");
    let mut order = Order {
        binary: stand_in(temp.path(), ARCHS[0], &format!("Parties {VERSION}")),
        out: temp.path().join("out"),
        do_not_start: true,
        ..Order::default()
    };
    let made = image(&order, None).expect("made and signed");
    assert_eq!(made.version, VersionCheck::NotStarted);
    assert!(!started.exists());

    order.do_not_start = false;
    bundle(&order).expect("made and signed");
    assert!(started.exists(), "the stand-in says when it runs");
}

#[cfg(target_os = "macos")]
#[test]
fn the_system_takes_the_image_and_the_bundle_in_it() {
    let temp = tempfile::tempdir().expect("a directory");
    let out = temp.path().join("out");
    let order = Order {
        binary: stand_in(temp.path(), ARCHS[0], &format!("Parties {VERSION}")),
        out: out.clone(),
        ..Order::default()
    };
    let made = image(&order, None).expect("made and signed");
    assert_eq!(made.version, VersionCheck::Passed);
    let image = made.path;
    // What the system wrote is what the release goes by.
    let goes_to = |channel| {
        let channel = parties_update::Channel::parse(channel).expect("a channel");
        made_for::check_package(&image, &[channel])
    };
    goes_to("video").expect("made for it");
    let refused = goes_to("stable").expect_err("refused").to_string();
    assert!(refused.contains("made for video"), "{refused}");
    run(Command::new("/usr/bin/codesign")
        .arg("--verify")
        .arg(&image))
    .expect("a whole signature");
    let left: Vec<_> = fs::read_dir(&out)
        .expect("there")
        .map(|entry| {
            entry
                .expect("read")
                .file_name()
                .into_string()
                .expect("text")
        })
        .collect();
    assert_eq!(left.len(), 3, "{left:?}");
    for ending in [APP, ".cdx.json", ".dmg"] {
        assert!(left.iter().any(|name| name.ends_with(ending)), "{left:?}");
    }

    // Opened where nobody sees it: in no list of volumes.
    let volume = temp.path().join("volume");
    run(Command::new("/usr/bin/hdiutil")
        .args([
            "attach",
            "-readonly",
            "-nobrowse",
            "-noautoopen",
            "-mountpoint",
        ])
        .arg(&volume)
        .arg(&image))
    .expect("opened");
    let app = volume.join(APP);
    let version = parties_update::parse_version(env!("CARGO_PKG_VERSION")).expect("a version");
    let looked = [
        run(Command::new("/usr/bin/plutil")
            .arg("-lint")
            .arg(app.join("Contents/Info.plist"))),
        run(Command::new("/usr/bin/codesign")
            .args(["--verify", "--deep", "--strict"])
            // What a client asks before it puts it in its own place.
            .arg(format!(
                "-R={}",
                parties_update::mac::client_requirement(&version)
            ))
            .arg(&app)),
        run(Command::new("/usr/bin/codesign")
            .arg("--verify")
            // And whether it says which macOS it needs.
            .arg(format!(
                "-R={}",
                parties_update::mac::system_requirement([999, 0, 0])
            ))
            .arg(&app)),
    ];
    let notices = fs::read_to_string(app.join("Contents/Resources").join(NOTICES_FILE));
    let link = fs::read_link(volume.join("Applications"));
    run(Command::new("/usr/bin/hdiutil")
        .args(["detach", "-force"])
        .arg(&volume))
    .expect("closed");
    for look in looked {
        look.expect("the system takes it");
    }
    assert!(notices.expect("there").contains("lurq 0."));
    assert_eq!(link.expect("a link"), Path::new("/Applications"));
}

#[cfg(not(target_os = "macos"))]
#[test]
fn it_is_made_on_macos_only() {
    let error = bundle(&Order::default()).expect_err("refused").to_string();
    assert!(error.contains("on macOS"), "{error}");
}
