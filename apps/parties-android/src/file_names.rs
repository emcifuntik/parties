//! The names files get on the phone. Where a name comes from another member
//! or another application, what it may be is decided by
//! [`suggested_file_name`]; here is what the file system adds to that.

use parties_shell::file_names::suggested_file_name;

/// The longest name a file is given, in bytes. A file system of Android takes
/// 255: this leaves room for a number and for what the engine writes behind
/// the name of a download that is not whole.
pub const MAX_NAME_BYTES: usize = 200;

/// The longest ending that is kept when a name is shortened, with its dot.
const MAX_ENDING_BYTES: usize = 20;

/// `name` as a file may be called: no path, no control characters, and at most
/// [`MAX_NAME_BYTES`], shortened in front of its ending.
#[must_use]
pub fn file_name(name: &str) -> String {
    let name = suggested_file_name(name);
    if name.len() <= MAX_NAME_BYTES {
        return name;
    }
    let (stem, ending) = split(&name);
    let mut most = MAX_NAME_BYTES - ending.len();
    while !stem.is_char_boundary(most) {
        most -= 1;
    }
    format!("{}{ending}", &stem[..most])
}

/// The name with a number, for a file whose name is taken: "report (1).pdf".
#[must_use]
pub fn numbered(name: &str, number: u32) -> String {
    let (stem, ending) = split(name);
    format!("{stem} ({number}){ending}")
}

/// A name and its ending, which begins with the last dot. A dot in front, and
/// one with too much behind it, begin none.
fn split(name: &str) -> (&str, &str) {
    match name.rfind('.') {
        Some(at) if at > 0 && name.len() - at <= MAX_ENDING_BYTES => name.split_at(at),
        _ => (name, ""),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_never_leads_out_of_a_directory() {
        assert_eq!(file_name("../../databases/parties.db"), "parties.db");
        assert_eq!(file_name("/sdcard/Download/x.apk"), "x.apk");
        assert_eq!(file_name(".."), "download");
        assert_eq!(file_name(""), "download");
        assert_eq!(file_name("IMG 1.jpg"), "IMG 1.jpg");
    }

    #[test]
    fn a_long_name_is_cut_between_letters_and_keeps_its_ending() {
        // Three bytes each: 120 of them are more than a file system takes.
        let long = format!("{}.jpeg", "\u{6f22}".repeat(100));
        let cut = file_name(&long);
        assert!(cut.len() <= MAX_NAME_BYTES && cut.len() > MAX_NAME_BYTES - 3);
        assert!(cut.starts_with('\u{6f22}') && cut.ends_with("\u{6f22}.jpeg"));
        // No ending, but a dot somewhere in it.
        let odd = format!("a.{}", "\u{6f22}".repeat(100));
        assert!(file_name(&odd).len() <= MAX_NAME_BYTES);
    }

    #[test]
    fn the_number_goes_before_the_ending() {
        assert_eq!(numbered("report.pdf", 1), "report (1).pdf");
        assert_eq!(numbered("archive.tar.gz", 2), "archive.tar (2).gz");
        assert_eq!(numbered("notes", 12), "notes (12)");
        // With the number, and `.part` of the engine, a file system takes it.
        let long = file_name(&"x".repeat(1_000));
        assert!(format!("{}.part", numbered(&long, 999)).len() <= 255);
    }
}
