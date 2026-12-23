//! The rule every file name from outside must keep.
//!
//! A name in a manifest or in a package becomes a file on the disk of the
//! user. It is a plain name of letters, digits, dots, hyphens and
//! underscores: no folder, no drive, no stream, no name the system keeps
//! for a device, nothing that is written one way and opened another.

/// The longest name, in bytes.
pub const MAX_NAME_LEN: usize = 100;

/// Names Windows keeps for devices, with any extension.
const DEVICES: [&str; 4] = ["con", "prn", "aux", "nul"];

/// Whether `name` may name a file of an update.
#[must_use]
pub fn is_file_name(name: &str) -> bool {
    let plain = |byte: u8| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'-' | b'_');
    let bytes = name.as_bytes();
    bytes.len() <= MAX_NAME_LEN
        && bytes.iter().copied().all(plain)
        && bytes.first().is_some_and(u8::is_ascii_alphanumeric)
        // Windows drops a dot at the end: "a." opens "a".
        && bytes.last() != Some(&b'.')
        && !name.contains("..")
        && !is_device(name)
}

fn is_device(name: &str) -> bool {
    let stem = name.split('.').next().unwrap_or(name).to_ascii_lowercase();
    DEVICES.contains(&stem.as_str())
        || (stem.len() == 4
            && (stem.starts_with("com") || stem.starts_with("lpt"))
            && stem.ends_with(|last: char| last.is_ascii_digit()))
}

/// The longest name of a platform, in bytes.
const MAX_PLATFORM_LEN: usize = 32;

/// Whether `name` can be the one of a platform
/// ([`crate::manifest::PLATFORM`]).
#[must_use]
pub fn is_platform(name: &str) -> bool {
    let is_plain = |byte| matches!(byte, b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_');
    (1..=MAX_PLATFORM_LEN).contains(&name.len()) && name.bytes().all(is_plain)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plain_names_are_taken() {
        for name in [
            "parties.exe",
            "Parties-2.0.1-beta.1-windows-x86_64-setup.exe",
            "LICENSE.txt",
            "a",
            "console.log",
        ] {
            assert!(is_file_name(name), "{name}");
        }
    }

    #[test]
    fn a_name_that_leads_elsewhere_is_refused() {
        for name in [
            "",
            ".",
            "..",
            "../parties.exe",
            r"..\parties.exe",
            "a/b.exe",
            r"a\b.exe",
            r"C:\Windows\a.exe",
            "C:a.exe",
            r"\\server\share\a.exe",
            "a.exe:stream",
            "a.exe.",
            "a.exe ",
            " a.exe",
            ".hidden",
            "-option",
            "a..b",
            "a\0.exe",
            "a\n.exe",
            "a%20b",
            "\u{430}.exe",
            "con",
            "NUL.txt",
            "com1",
            "LPT9.exe",
        ] {
            assert!(!is_file_name(name), "{name:?}");
        }
        assert!(!is_file_name(&"a".repeat(MAX_NAME_LEN + 1)));
        assert!(is_file_name(&"a".repeat(MAX_NAME_LEN)));
    }
}
