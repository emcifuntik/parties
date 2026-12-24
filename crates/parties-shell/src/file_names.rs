//! The names of files that other members sent.

/// The longest file name a save dialog is opened with, in characters.
const MAX_SUGGESTED_NAME: usize = 120;

/// What a save dialog is opened with when the name of the file is of no
/// use.
const FALLBACK_NAME: &str = "download";

/// The name a save dialog starts with for a file another member sent.
///
/// The name is that member's text. A dialog takes a path where it takes a
/// name, so `..\\Startup\\x.exe` would point it at another folder, and a
/// user who only presses "Save" would write there. So only what follows
/// the last separator is kept; the characters a file name cannot hold,
/// control characters and the marks that turn the direction of text
/// (which hide an extension) are dropped; spaces and dots are trimmed
/// from the ends; the length is bounded; and a name of a device of
/// Windows (`CON`, `NUL`, `COM1`) or nothing at all becomes `download`.
#[must_use]
pub fn suggested_file_name(name: &str) -> String {
    let last = name.rsplit(['/', '\\', ':']).next().unwrap_or("");
    let kept: String = last
        .chars()
        .filter(|c| {
            !c.is_control()
                && !matches!(c, '<' | '>' | '"' | '|' | '?' | '*')
                && !matches!(
                    c,
                    '\u{200e}' | '\u{200f}' | '\u{061c}' | '\u{202a}'..='\u{202e}'
                        | '\u{2066}'..='\u{2069}'
                )
        })
        .take(MAX_SUGGESTED_NAME)
        .collect();
    let trimmed = kept.trim_matches([' ', '.']);
    // `NUL.txt` is the device as much as `NUL` is.
    let stem = trimmed
        .split('.')
        .next()
        .unwrap_or("")
        .trim_end()
        .to_ascii_uppercase();
    let mut number = stem
        .strip_prefix("COM")
        .or_else(|| stem.strip_prefix("LPT"))
        .unwrap_or("")
        .chars();
    // Windows takes the superscript digits of Latin-1 for digits here.
    let device = matches!(
        stem.as_str(),
        "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
    ) || matches!(
        (number.next(), number.next()),
        (Some('0'..='9' | '¹' | '²' | '³'), None)
    );
    if trimmed.is_empty() || device {
        FALLBACK_NAME.to_owned()
    } else {
        trimmed.to_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::suggested_file_name;

    #[test]
    fn an_ordinary_name_is_kept() {
        assert_eq!(suggested_file_name("notes.txt"), "notes.txt");
        assert_eq!(
            suggested_file_name("Holiday 2026 (1).jpeg"),
            "Holiday 2026 (1).jpeg"
        );
        assert_eq!(
            suggested_file_name("\u{444}\u{430}\u{439}\u{43b}.zip"),
            "\u{444}\u{430}\u{439}\u{43b}.zip"
        );
        // A leading dot goes with the dots of the ends.
        assert_eq!(suggested_file_name(".gitignore"), "gitignore");
    }

    #[test]
    fn a_path_leaves_only_its_last_part() {
        assert_eq!(suggested_file_name(r"..\..\Startup\x.exe"), "x.exe");
        assert_eq!(suggested_file_name("../../etc/passwd"), "passwd");
        assert_eq!(suggested_file_name(r"C:\Windows\system32\a.dll"), "a.dll");
        assert_eq!(suggested_file_name("a.txt:hidden"), "hidden");
        assert_eq!(suggested_file_name(r"\server\share\"), "download");
        assert_eq!(suggested_file_name(".."), "download");
    }

    #[test]
    fn what_a_name_cannot_hold_is_dropped() {
        assert_eq!(suggested_file_name("a<b>c|d?e*f\"g.txt"), "abcdefg.txt");
        assert_eq!(suggested_file_name("line\nbreak\t.txt\0"), "linebreak.txt");
        // The mark that makes "exe.jpg" read as "gpj.exe" in a list.
        assert_eq!(suggested_file_name("photo\u{202e}gpj.exe"), "photogpj.exe");
        assert_eq!(suggested_file_name("  name.txt .. "), "name.txt");
    }

    #[test]
    fn a_device_or_nothing_becomes_download() {
        for name in [
            "",
            "   ",
            "...",
            "CON",
            "nul",
            "NUL.txt",
            "com1",
            "LPT9.log",
            "aux .",
            "COM¹",
            "lpt³.txt",
            "conin$",
            "CONOUT$.log",
        ] {
            assert_eq!(suggested_file_name(name), "download", "{name:?}");
        }
        assert_eq!(suggested_file_name("COM10"), "COM10");
        assert_eq!(suggested_file_name("COM"), "COM");
        assert_eq!(suggested_file_name("console.log"), "console.log");
    }

    #[test]
    fn the_length_is_bounded() {
        let long = "x".repeat(10_000);
        assert_eq!(suggested_file_name(&long).chars().count(), 120);
    }
}
