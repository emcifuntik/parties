//! The names of the files of a release.
//!
//! ```text
//! Parties-2.0.1-windows-x86_64-setup.exe        a package: an installer
//! Parties-2.0.1-macos-arm64.dmg                 a package: a disk image
//! parties-2.0.1-x86_64-pc-windows-msvc.cdx.json the bill of materials of a program
//! SHA256SUMS-windows-x86_64                     the digests of the files of one platform
//! ```
//!
//! The release command gives the names, the workflow of a release writes the
//! digests, and Depot takes no other file into a channel. A client goes by
//! the manifest and never reads a name.

use semver::Version;

use crate::parse_version;

/// The start of the name of a package.
const PACKAGE_START: &str = "Parties-";
/// How it ends for the platforms there are packages for: an installer, or a
/// disk image.
const PACKAGE_ENDS: [(&str, &str); 4] = [
    ("macos-arm64", ".dmg"),
    ("macos-x86_64", ".dmg"),
    ("windows-aarch64", "-setup.exe"),
    ("windows-x86_64", "-setup.exe"),
];

/// How the name of a bill of materials ends.
const BILL_END: &str = ".cdx.json";
/// The programs of the client that have one.
const PROGRAMS: [&str; 2] = ["parties", "parties-setup"];
/// The targets of the compiler they are built for, by platform.
const TARGETS: [(&str, &str); 4] = [
    ("macos-arm64", "aarch64-apple-darwin"),
    ("macos-x86_64", "x86_64-apple-darwin"),
    ("windows-aarch64", "aarch64-pc-windows-msvc"),
    ("windows-x86_64", "x86_64-pc-windows-msvc"),
];

/// The start of the name of a file with digests.
const DIGESTS_START: &str = "SHA256SUMS-";

/// The name of the package of `version` for `platform`. `None` for a
/// platform that has no packages.
#[must_use]
pub fn package_name(version: &Version, platform: &str) -> Option<String> {
    let (_, end) = PACKAGE_ENDS.iter().find(|(known, _)| *known == platform)?;
    Some(format!("{PACKAGE_START}{version}-{platform}{end}"))
}

/// Reads such a name: the version and the platform.
#[must_use]
pub fn read_package_name(name: &str) -> Option<(Version, String)> {
    let rest = name.strip_prefix(PACKAGE_START)?;
    PACKAGE_ENDS.iter().find_map(|(platform, end)| {
        let version = rest
            .strip_suffix(end)?
            .strip_suffix(platform)?
            .strip_suffix('-')?;
        Some((parse_version(version)?, (*platform).to_owned()))
    })
}

/// The target of the compiler the client for `platform` is built for. `None`
/// for a platform that has no packages.
#[must_use]
pub fn target_of(platform: &str) -> Option<&'static str> {
    let (_, target) = TARGETS.iter().find(|(known, _)| *known == platform)?;
    Some(target)
}

/// The name of the bill of materials of `program`, in `version` for a target
/// of the compiler.
#[must_use]
pub fn bill_name(program: &str, version: &str, target: &str) -> String {
    format!("{program}-{version}-{target}{BILL_END}")
}

/// Whether `name` is the one of a file that belongs to a release of the
/// client: a package, a bill of materials, or digests.
#[must_use]
pub fn is_release_file(name: &str) -> bool {
    read_package_name(name).is_some() || is_bill(name) || is_digests(name)
}

fn is_bill(name: &str) -> bool {
    let version_of = |program: &str, target: &str| {
        let rest = name.strip_prefix(program)?.strip_prefix('-')?;
        let rest = rest.strip_suffix(BILL_END)?.strip_suffix(target)?;
        parse_version(rest.strip_suffix('-')?)
    };
    PROGRAMS.iter().any(|program| {
        let mut targets = TARGETS.iter();
        targets.any(|(_, target)| version_of(program, target).is_some())
    })
}

fn is_digests(name: &str) -> bool {
    name.strip_prefix(DIGESTS_START)
        .is_some_and(|platform| PACKAGE_ENDS.iter().any(|(known, _)| *known == platform))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::names::is_file_name;

    #[test]
    fn the_name_of_a_package_says_what_it_is() {
        for (version, platform) in [
            ("2.0.1", "windows-x86_64"),
            ("2.1.0-beta.1", "windows-aarch64"),
            ("2.1.0-rc-2.x", "windows-x86_64"),
            ("2.0.1", "macos-arm64"),
            ("2.1.0-beta.1", "macos-x86_64"),
        ] {
            let version = parse_version(version).expect("a version");
            let name = package_name(&version, platform).expect("a platform with packages");
            assert_eq!(
                read_package_name(&name),
                Some((version, platform.to_owned())),
                "{name}"
            );
        }
        for (platform, _) in PACKAGE_ENDS {
            assert!(target_of(platform).is_some(), "{platform}");
        }
        assert_eq!(target_of("other"), None);
        let name = |platform| package_name(&Version::new(2, 0, 1), platform);
        assert_eq!(
            name("macos-arm64").as_deref(),
            Some("Parties-2.0.1-macos-arm64.dmg")
        );
        assert_eq!(
            name("windows-x86_64").as_deref(),
            Some("Parties-2.0.1-windows-x86_64-setup.exe")
        );
        assert_eq!(name("other"), None);
        for name in [
            // The ending of the other system.
            "Parties-2.0.1-macos-arm64-setup.exe",
            "Parties-2.0.1-windows-x86_64.dmg",
            // A platform no client asks for.
            "Parties-2.0.1-macos-aarch64.dmg",
            "Parties-2.0.1-linux-x86_64-setup.exe",
            // The name of the image before there were updates.
            "parties-2.0.1-macos-arm64.dmg",
            "Parties-2.0.1+1-macos-arm64.dmg",
            "Parties-2.0.1macos-arm64.dmg",
            "Parties-2.0.1-macos-arm64.dmg.exe",
            "Parties-macos-arm64.dmg",
            "Parties-windows-x86_64-setup.exe",
            "Parties-2.0-windows-x86_64-setup.exe",
            "Parties-2.0.1-setup.exe",
            "setup.exe",
        ] {
            assert_eq!(read_package_name(name), None, "{name}");
        }
    }

    #[test]
    fn only_the_files_of_a_release_are_ones() {
        let bill = |program| bill_name(program, "2.1.0-rc.1", "x86_64-pc-windows-msvc");
        for name in [
            "Parties-2.1.0-rc.1-windows-x86_64-setup.exe",
            "Parties-2.0.1-macos-arm64.dmg",
            "parties-2.0.1-aarch64-apple-darwin.cdx.json",
            "SHA256SUMS-windows-x86_64",
            "SHA256SUMS-macos-arm64",
            &bill("parties"),
            &bill("parties-setup"),
        ] {
            assert!(is_release_file(name), "{name}");
            assert!(is_file_name(name), "{name}");
        }
        for name in [
            "",
            "manifest",
            "releases.json",
            "latest",
            "SHA256SUMS",
            "SHA256SUMS-",
            "SHA256SUMS-other",
            "sha256sums-macos-arm64",
            ".cdx.json",
            "parties-2.0-x86_64-pc-windows-msvc.cdx.json",
            "parties-x86_64-pc-windows-msvc.cdx.json",
            "parties-2.0.1-x86_64-unknown-linux-gnu.cdx.json",
            "parties-2.0.1-x86_64-pc-windows-msvc.cdx.json.exe",
            "Parties-2.0.1-windows-x86_64-setup.exe.txt",
            "../Parties-2.0.1-macos-arm64.dmg",
            &bill("parties-server"),
        ] {
            assert!(!is_release_file(name), "{name}");
        }
    }
}
