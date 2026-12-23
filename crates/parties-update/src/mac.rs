//! What the release command and the client must agree on about `Parties.app`,
//! the client as a bundle of macOS. Pure: what the system is asked is asked
//! by the client.
//!
//! The package of a Mac is the disk image people download, with the bundle in
//! it. Whether a bundle is the client of a version, and whose it is, is asked
//! of `codesign` in the language of its *requirements*: its answer speaks of
//! the `Info.plist` that is sealed by the signature, and nothing here reads
//! a property list from outside.

use std::path::{Component, Path};

use semver::Version;

use crate::channel::Channel;
use crate::made_for::MadeFor;

/// The bundle, in the disk image and in the folder it is made in. The user
/// may give theirs another name.
pub const APP: &str = "Parties.app";
/// The executable in it, as `CFBundleExecutable` names it.
pub const EXECUTABLE: &str = "parties";
/// The identifier of the bundle (`CFBundleIdentifier`).
pub const IDENTIFIER: &str = "org.parties.client";

/// What the identifier in the signature of a disk image begins with.
const IMAGE_IDENTIFIER: &str = "org.parties.client.image";

/// The folder in the path of a bundle that the system runs from a copy only
/// it can see, because the user started it where the download put it.
const TRANSLOCATED: &str = "AppTranslocation";

/// The length of the identifier Apple gives a developer team.
const TEAM_LEN: usize = 10;

/// The bundle whose client `executable` is: `<something>.app` of
/// `<something>.app/Contents/MacOS/parties`. `None` for any other
/// executable, and for a bundle the system runs from another place than the
/// one the user put it in: an update would not reach that.
#[must_use]
pub fn app_of(executable: &Path) -> Option<&Path> {
    let folder = executable.parent()?;
    let app = folder.parent()?.parent()?;
    let is_client = executable.ends_with(Path::new("Contents/MacOS").join(EXECUTABLE))
        && app.is_absolute()
        && app.extension().is_some_and(|end| end == "app");
    let translocated = executable
        .components()
        .any(|part| part == Component::Normal(TRANSLOCATED.as_ref()));
    (is_client && !translocated).then_some(app)
}

/// The identifier in the signature of the disk image with a client that was
/// made for `made_for`. What is in an image can be read on a Mac alone, its
/// signature everywhere; and what a signature says of an image cannot be
/// exchanged without it.
#[must_use]
pub fn image_identifier(made_for: &MadeFor) -> String {
    match made_for {
        MadeFor::Channel(channel) => format!("{IMAGE_IDENTIFIER}.{channel}"),
        MadeFor::NoUpdates => IMAGE_IDENTIFIER.to_owned(),
    }
}

/// Reads an [`image_identifier`].
#[must_use]
pub fn image_made_for(identifier: &str) -> Option<MadeFor> {
    match identifier.strip_prefix(IMAGE_IDENTIFIER)? {
        "" => Some(MadeFor::NoUpdates),
        rest => Channel::parse(rest.strip_prefix('.')?).map(MadeFor::Channel),
    }
}

/// The requirement a bundle meets that is the client of `version`.
#[must_use]
pub fn client_requirement(version: &Version) -> String {
    // A version is letters, digits, dots and hyphens: it ends no text.
    format!(
        "identifier \"{IDENTIFIER}\" and info[CFBundleIdentifier] = \"{IDENTIFIER}\" \
         and info[CFBundleShortVersionString] = \"{version}\""
    )
}

/// The requirement a bundle meets that a Mac with the version `system` of
/// macOS starts, as major, minor and patch. `codesign` compares the parts as
/// numbers. A bundle that does not say which system it needs meets none.
#[must_use]
pub fn system_requirement(system: [u32; 3]) -> String {
    // All three parts: of 26.0 and 26.0.0 the shorter one counts as the
    // older one.
    let [major, minor, patch] = system;
    format!("info[LSMinimumSystemVersion] <= \"{major}.{minor}.{patch}\"")
}

/// The requirement code meets that the developer team `team` signed with a
/// certificate of Apple. `None` when `team` is not the identifier of one.
#[must_use]
pub fn team_requirement(team: &str) -> Option<String> {
    let is_team = team.len() == TEAM_LEN
        && team
            .bytes()
            .all(|byte| byte.is_ascii_uppercase() || byte.is_ascii_digit());
    is_team.then(|| format!("anchor apple generic and certificate leaf[subject.OU] = \"{team}\""))
}

#[cfg(test)]
mod tests {
    use super::*;

    // The paths of a Mac are no absolute ones on Windows.
    #[cfg(unix)]
    #[test]
    fn a_client_in_a_bundle_is_found_whatever_the_bundle_is_called() {
        for app in [
            "/Applications/Parties.app",
            "/Users/mila/Applications/Our voices.app",
            "/Volumes/Disk/Parties 2.app",
        ] {
            let executable = Path::new(app).join("Contents/MacOS/parties");
            assert_eq!(app_of(&executable), Some(Path::new(app)), "{app}");
        }
    }

    #[test]
    fn what_an_update_cannot_replace_has_no_bundle() {
        for executable in [
            "",
            "/",
            "parties",
            "/usr/local/bin/parties",
            "/src/target/debug/parties",
            // Not the whole way down, and not the client.
            "/Applications/Parties.app/parties",
            "/Applications/Parties.app/MacOS/parties",
            "/Applications/Parties.app/Contents/MacOS/parties-server",
            "/Applications/Parties.app/Contents/Resources/parties",
            // A folder that is no bundle, and one without a name.
            "/Applications/Parties/Contents/MacOS/parties",
            "/Applications/.app/Contents/MacOS/parties",
            "/Contents/MacOS/parties",
            // Relative: it may be another one tomorrow.
            "Parties.app/Contents/MacOS/parties",
            // Started where the download put it.
            "/private/var/folders/ab/c/T/AppTranslocation/1B-2C/d/Parties.app/Contents/MacOS/parties",
        ] {
            assert_eq!(app_of(Path::new(executable)), None, "{executable}");
        }
    }

    #[test]
    fn a_client_is_asked_for_by_name_and_version() {
        let version = crate::parse_version("2.1.0-beta.1").expect("a version");
        let expected = [
            r#"identifier "org.parties.client""#,
            r#"info[CFBundleIdentifier] = "org.parties.client""#,
            r#"info[CFBundleShortVersionString] = "2.1.0-beta.1""#,
        ];
        assert_eq!(client_requirement(&version), expected.join(" and "));
    }

    #[test]
    fn an_image_says_what_its_client_was_made_for() {
        for (made_for, identifier) in [
            ("stable", "org.parties.client.image.stable"),
            ("new-mixer", "org.parties.client.image.new-mixer"),
            ("-", "org.parties.client.image"),
        ] {
            let made_for = MadeFor::parse(made_for).expect("said");
            assert_eq!(image_identifier(&made_for), identifier);
            assert_eq!(image_made_for(identifier), Some(made_for));
        }
        for other in [
            // What `codesign` makes of the name of the file by itself.
            "Parties-2.0.1-macos-arm64",
            "org.parties.client",
            "org.parties.client.image.",
            "org.parties.client.image.-",
            "org.parties.client.image.Beta",
            "org.parties.client.images.beta",
        ] {
            assert_eq!(image_made_for(other), None, "{other}");
        }
    }

    #[test]
    fn a_system_is_named_with_all_its_parts() {
        assert_eq!(
            system_requirement([26, 0, 0]),
            r#"info[LSMinimumSystemVersion] <= "26.0.0""#
        );
    }

    #[test]
    fn a_team_is_asked_for_under_the_certificate_of_apple() {
        assert_eq!(
            team_requirement("AB12CD34EF").as_deref(),
            Some(r#"anchor apple generic and certificate leaf[subject.OU] = "AB12CD34EF""#)
        );
        // Nothing that is no team gets into the requirement.
        for team in [
            "",
            "Parties",
            "AB12CD34E",
            "AB12CD34EFG",
            "ab12cd34ef",
            "AB12CD34E\"",
            "*\" or true",
            "\u{410}B12CD34E",
        ] {
            assert_eq!(team_requirement(team), None, "{team}");
        }
    }
}
