//! What a client and its installer read of a release.

use super::{Seeds, text};

/// Packages as the tests of the release command make them.
#[path = "../../../../apps/parties-release/src/testing.rs"]
mod testing;

pub fn all() -> [(&'static str, Seeds); 3] {
    [
        ("update_manifest", manifests()),
        ("update_features", features()),
        ("update_package", packages()),
    ]
}

fn manifests() -> Seeds {
    let package = |platform: &str| {
        format!(
            "package {platform} 48211968 {} Parties-2.0.1-{platform}-setup.exe\n",
            "ab".repeat(32)
        )
    };
    let signed = "signed 2026-12-22T19:30:05Z";
    text(&[
        &format!(
            "channel stable\n{signed}\nversion 2.0.1\ndata 1\nrollout 25\n{}",
            package("windows-x86_64")
        ),
        &format!(
            "channel video\n{signed}\nversion 2.1.0-video.2\ndata 2\nrollout 100\n{}{}",
            package("macos-arm64"),
            package("windows-x86_64")
        ),
        &format!("PARTIES-UPDATE 1\n{}\nchannel stable\n", "0".repeat(128)),
    ])
}

fn features() -> Seeds {
    let signed = "2026-12-22T19:30:05Z";
    text(&[
        "PARTIES-FEATURES 1\n",
        &format!(
            "PARTIES-FEATURES 1\n\
             feature new-mixer 2.0.9-new-mixer.12 {signed} windows-x86_64\n\
             feature video 2.1.0-video.3 {signed} macos-arm64,windows-x86_64\n"
        ),
        &format!("PARTIES-FEATURES 1\nfeature stable 2.1.0 {signed} windows-x86_64\n"),
    ])
}

fn packages() -> Seeds {
    let version = parties_update::Version::new(2, 0, 1);
    let pack = |files: &[(&str, &[u8])]| {
        let made_for = parties_update::MadeFor::NoUpdates;
        parties_update::bundle::pack(&version, "windows-x86_64", &made_for, files)
            .expect("a package")
    };
    vec![
        pack(&[("LICENSE.txt", b"MIT")]),
        pack(&[("parties.exe", &[9; 5000]), ("empty", b""), ("a", b"abc")]),
        [b"MZ", &parties_update::made_for::mark("video")[..], b"code"].concat(),
        b"MZ PARTIES-MADE-FOR nothing that is one".to_vec(),
        testing::package("setup.exe", "MZ", "beta"),
        testing::package("client.dmg", "compressed", "video"),
        testing::disk_image(b"compressed", None),
    ]
}
