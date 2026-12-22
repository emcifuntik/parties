//! What Windows shows about the executable is really in it. It is read and
//! not started.

#![cfg(windows)]

use std::path::Path;

use parties_resources_build::{PRODUCT, Resources, copyright};

#[test]
fn the_executable_carries_its_version_and_the_icon() {
    let found = Resources::of(Path::new(env!("CARGO_BIN_EXE_parties-setup"))).expect("resources");
    let licence = include_str!("../../../LICENSE");
    for (name, text) in [
        ("ProductName", PRODUCT),
        ("FileDescription", "Parties Setup"),
        ("FileVersion", env!("CARGO_PKG_VERSION")),
        ("ProductVersion", env!("CARGO_PKG_VERSION")),
        ("OriginalFilename", "parties-setup.exe"),
        ("LegalCopyright", copyright(licence).expect("a line")),
    ] {
        assert_eq!(
            found.texts.get(name).map(String::as_str),
            Some(text),
            "{name}"
        );
    }
    let part = |text: &str| text.parse::<u16>().expect("a number");
    assert_eq!(
        found.numbers,
        [
            part(env!("CARGO_PKG_VERSION_MAJOR")),
            part(env!("CARGO_PKG_VERSION_MINOR")),
            part(env!("CARGO_PKG_VERSION_PATCH")),
            0
        ]
    );
    assert!(found.has_icon(include_bytes!("../res/parties.ico")));
}
