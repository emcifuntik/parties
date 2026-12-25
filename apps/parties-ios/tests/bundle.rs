//! What `bundle.sh` puts around the program, as far as it can be read without
//! a Mac: the rest is checked by the script itself.

use std::fs;
use std::path::{Path, PathBuf};

fn here(path: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join(path)
}

fn read(path: impl AsRef<Path>) -> String {
    let path = path.as_ref();
    fs::read_to_string(path).unwrap_or_else(|error| panic!("{}: {error}", path.display()))
}

/// What stands between a key of a property list and the next one.
fn value(list: &str, key: &str) -> String {
    let (_, rest) = list
        .split_once(&format!("<key>{key}</key>"))
        .unwrap_or_else(|| panic!("there is no {key}"));
    rest.split("<key>").next().unwrap_or_default().to_owned()
}

/// The messages of a file whose messages are all one line, as `bundle.sh`
/// reads them.
fn messages(file: &str) -> Vec<(String, String)> {
    file.lines()
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
        .map(|line| {
            let (name, text) = line.split_once(" = ").expect("a message in one line");
            (name.to_owned(), text.to_owned())
        })
        .collect()
}

#[test]
fn ios_opens_the_client_with_its_links_and_starts_it_through_the_toolkit() {
    let info = read(here("res/Info.plist"));
    assert!(value(&info, "CFBundleURLSchemes").contains("<string>parties</string>"));
    // Without it an application linked with the newest SDK ends at once.
    let delegate = value(&info, "UISceneDelegateClassName");
    assert!(delegate.contains("<string>LurqSceneDelegate</string>"));
    // Without it the room falls silent behind a locked screen.
    assert!(value(&info, "UIBackgroundModes").contains("<string>audio</string>"));
}

/// Files shows what the user saved. The picker of photos runs outside of the
/// application, which so asks for no permission, and there is no camera.
#[test]
fn the_user_finds_what_they_saved_and_is_asked_for_no_photos() {
    let info = read(here("res/Info.plist"));
    for key in ["UIFileSharingEnabled", "LSSupportsOpeningDocumentsInPlace"] {
        assert!(value(&info, key).contains("<true/>"), "{key}");
    }
    let script = read(here("bundle.sh"));
    for asks in ["NSPhotoLibrary", "NSCameraUsageDescription"] {
        assert!(!info.contains(asks) && !script.contains(asks), "{asks}");
    }
}

/// The notifications are made on the phone: iOS wants nothing said about them
/// here. What a server sends would take both: another background mode, and an
/// entitlement. The modes that are there are those of the voice room.
#[test]
fn nothing_is_sent_to_the_phone_for_a_notification() {
    let info = read(here("res/Info.plist"));
    let modes = value(&info, "UIBackgroundModes");
    let modes: Vec<_> = modes
        .split("<string>")
        .skip(1)
        .filter_map(|mode| Some(mode.split_once("</string>")?.0))
        .collect();
    assert_eq!(modes, ["audio", "voip"]);
    for file in ["build.rs", "bundle.sh"] {
        assert!(!read(here(file)).contains("aps-environment"), "{file}");
    }
}

#[test]
fn the_launch_screen_has_the_colour_the_window_begins_with() {
    let colour = read(here(
        "res/Assets.xcassets/LaunchBackground.colorset/Contents.json",
    ));
    let ground = parties_ios::cover::ground();
    for (name, part) in ["red", "green", "blue"].into_iter().zip(ground) {
        let stands = format!("\"{name}\": \"0x{part:02X}\"");
        assert!(colour.contains(&stands), "{stands} is not in {colour}");
    }
}

/// `bundle.sh` takes a text as it stands after " = ": one with an argument, or
/// one that goes on in the next line, would reach the user in pieces.
#[test]
fn ios_can_ask_for_each_permission_in_every_language() {
    let root = here("../../l10n");
    let of = |language: &Path| messages(&read(language.join("ios-permissions.ftl")));
    let english: Vec<_> = of(&root.join("en"))
        .into_iter()
        .map(|(name, _)| name)
        .collect();
    assert_eq!(english, ["microphone", "local-network"]);
    let script = read(here("bundle.sh"));
    for name in &english {
        assert!(
            script.contains(&format!("Description:{name}")),
            "{name} is not in the bundle"
        );
    }
    for language in fs::read_dir(&root).expect("the languages") {
        let language = language.expect("a language").path();
        if !language.join("ios-permissions.ftl").is_file() {
            continue;
        }
        for (name, text) in of(&language) {
            assert!(english.contains(&name), "{name} is not in English");
            assert!(!text.contains(['{', '}']), "{name} has an argument");
            assert!(text.ends_with('.'), "{name} is no whole sentence: {text}");
        }
    }
}
