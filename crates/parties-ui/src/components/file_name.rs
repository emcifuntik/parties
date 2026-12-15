//! The name of a file where there is less room than the name is long: the
//! file card and the caption of a picture in a message, the chip of a file
//! in the composer.
//!
//! A long name is cut in its middle, with an ellipsis where the cut is, so
//! that its ending stays: the ending says what the file is (`.png`) and
//! tells apart files that are numbered (`report-final-2.pdf`). One function
//! does it for every place ([`shortened`]); a place says how much room it
//! has ([`file_name`]).
//!
//! The room is counted in characters of ordinary width, because the toolkit
//! measures text only once it lays the tree out: a place gives the number
//! that fits its box in its text role. For a name of unusually wide letters
//! the count is too generous, so the text is also kept inside its box by
//! the toolkit, which then cuts at the end; nothing runs out either way.
//!
//! The toolkit has no tooltip or title for an element, so the whole name is
//! not on show in the window once it is cut. The message and the file keep
//! it: a saved file has its whole name.

use std::borrow::Cow;

use lurq::{
    components::{Text, TextOverflow},
    node::color::Color,
};

use crate::theme::{TextRole, typography::text};

/// What stands where a name was cut.
pub(crate) const ELLIPSIS: char = '\u{2026}';

/// How much room a character takes, in characters of ordinary width: two
/// for the wide ones of East Asian scripts and for emoji, none for what
/// only changes the character before it (a combining mark, a joiner, a
/// variation selector, a skin tone).
const fn width(character: char) -> usize {
    match character as u32 {
        0x0300..=0x036F
        | 0x200B..=0x200D
        | 0x20D0..=0x20FF
        | 0xFE00..=0xFE0F
        | 0x1F3FB..=0x1F3FF
        | 0xE0100..=0xE01EF => 0,
        0x1100..=0x115F
        | 0x2E80..=0xA4CF
        | 0xAC00..=0xD7A3
        | 0xF900..=0xFAFF
        | 0xFE30..=0xFE4F
        | 0xFF00..=0xFF60
        | 0xFFE0..=0xFFE6
        | 0x1F300..=0x1FAFF
        | 0x20000..=0x3FFFD => 2,
        _ => 1,
    }
}

/// The room `said` takes, in characters of ordinary width.
pub(crate) fn room_of(said: &str) -> usize {
    said.chars().map(width).sum()
}

/// The extension of `name` with its dot, where the name has one: what
/// follows the last dot, when that is letters and digits and something
/// stands before the dot.
fn extension(name: &str) -> Option<&str> {
    let dot = name.rfind('.').filter(|dot| *dot > 0)?;
    let ending = &name[dot..];
    let letters = &ending[1..];
    (!letters.is_empty() && letters.chars().all(char::is_alphanumeric)).then_some(ending)
}

/// `name` as it fits `room` characters of ordinary width: whole when it
/// does, else cut in the middle with [`ELLIPSIS`] in the place of what
/// was left out.
///
/// A third of the room is the ending's, and more when the extension needs
/// it, up to half; the rest, less the ellipsis, is the beginning's. The
/// cut is between characters, never inside one, and a mark stays with the
/// character it changes: the ending never starts with one.
pub(crate) fn shortened(name: &str, room: usize) -> Cow<'_, str> {
    if room_of(name) <= room {
        return Cow::Borrowed(name);
    }
    // The ellipsis takes one place of the room.
    let left = room.saturating_sub(1);
    let extension = extension(name).map_or(0, room_of);
    let ending = if extension <= room / 2 {
        (room / 3).max(extension)
    } else {
        room / 3
    }
    .min(left);

    // The ending: as many characters from the end as its part holds.
    let (mut tail, mut kept) = (name.len(), 0);
    for (at, character) in name.char_indices().rev() {
        let wide = width(character);
        if kept + wide > ending {
            break;
        }
        kept += wide;
        tail = at;
    }
    // What changes the character before it went with that character.
    while let Some(first) = name[tail..].chars().next()
        && width(first) == 0
    {
        tail += first.len_utf8();
    }

    // The beginning: as many characters from the start as the rest holds.
    let (mut head, mut taken) = (0, 0);
    for (at, character) in name[..tail].char_indices() {
        let wide = width(character);
        if taken + wide > left - kept {
            break;
        }
        taken += wide;
        head = at + character.len_utf8();
    }
    // A joiner with nothing behind it joins nothing, and a space before
    // the ellipsis is only a gap.
    let beginning = name[..head].trim_end_matches(['\u{200D}', ' ']);

    let mut cut = String::with_capacity(beginning.len() + ELLIPSIS.len_utf8() + name.len() - tail);
    cut.push_str(beginning);
    cut.push(ELLIPSIS);
    cut.push_str(&name[tail..]);
    Cow::Owned(cut)
}

/// The name of a file as one line of text in `role`, cut to `room`
/// characters ([`shortened`]): a child of the row its place has for it.
/// Should it still be wider than that row has room, it gives way and the
/// toolkit cuts it at its end; a name that fits is as wide as its text.
pub(crate) fn file_name(role: TextRole, color: Color, name: &str, room: usize) -> Text {
    text(role, color, &shortened(name, room))
        .text_overflow(TextOverflow::Elipsis)
        .flex_shrink(1.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A name of `length` characters that ends in `ending`: its stem
    /// counts its own characters, so that a cut shows what was kept.
    fn named(length: usize, ending: &str) -> String {
        let stem = length - ending.chars().count();
        let mut name: String = "0123456789".chars().cycle().take(stem).collect();
        name.push_str(ending);
        assert_eq!(name.chars().count(), length);
        name
    }

    #[test]
    fn a_name_that_fits_is_left_alone() {
        for name in [
            "a.png",
            "notes",
            "",
            "report-final-2.pdf",
            "\u{444}\u{430}\u{439}\u{43b}.txt",
        ] {
            assert!(matches!(shortened(name, 24), Cow::Borrowed(same) if same == name));
        }
        // Exactly as long as the room: still whole.
        let name = named(24, ".png");
        assert_eq!(shortened(&name, 24), name);
    }

    #[test]
    fn a_long_name_keeps_its_beginning_and_its_ending() {
        // The room of the composer's chip: eight places for the ending.
        assert_eq!(
            shortened("a-very-long-name-of-a-picture.png", 24),
            "a-very-long-nam\u{2026}ture.png"
        );
        // Two files that differ in their number stay two.
        assert_eq!(
            shortened("quarterly-report-final-version-2.pdf", 24),
            "quarterly-repor\u{2026}on-2.pdf"
        );
        assert_ne!(
            shortened("quarterly-report-final-version-2.pdf", 24),
            shortened("quarterly-report-final-version-3.pdf", 24)
        );
        // Without an extension the ending is the end of the name.
        assert_eq!(
            shortened("a-very-long-name-without-an-ending", 24),
            "a-very-long-nam\u{2026}n-ending"
        );
    }

    #[test]
    fn names_of_every_length_fit_their_room() {
        for room in [10, 16, 24, 28] {
            for length in [20, 60, 200] {
                for ending in [".png", ".tar.gz", ".jpeg", ""] {
                    let name = named(length, ending);
                    let cut = shortened(&name, room);
                    if length <= room {
                        assert_eq!(cut, name);
                        continue;
                    }
                    assert_eq!(room_of(&cut), room, "{cut} in {room}");
                    assert_eq!(cut.matches(ELLIPSIS).count(), 1, "{cut}");
                    let (beginning, end) = cut.split_once(ELLIPSIS).expect("an ellipsis");
                    assert!(name.starts_with(beginning) && name.ends_with(end));
                    assert!(!beginning.is_empty() && !end.is_empty(), "{cut}");
                    // The extension is whole, where it takes no more than
                    // half of the room.
                    let last = ending.rfind('.').map_or("", |dot| &ending[dot..]);
                    assert!(cut.ends_with(last), "{cut} keeps {last}");
                }
            }
        }
    }

    #[test]
    fn an_extension_takes_more_than_a_third_when_it_needs_it() {
        // Ten places: three for the ending by the rule, five for ".jpeg".
        assert_eq!(
            shortened("holiday-in-the-mountains.jpeg", 10),
            "holi\u{2026}.jpeg"
        );
        // An ending that would take more than half is no extension to keep
        // whole: the rule's third stands.
        assert_eq!(
            shortened("archive.verylongextension", 10),
            "archiv\u{2026}ion"
        );
        // What follows a dot is an extension only when it is letters and
        // digits, and when something stands before the dot.
        assert_eq!(extension("notes v1.2 final"), None);
        assert_eq!(extension(".gitignore"), None);
        assert_eq!(extension("trailing."), None);
        assert_eq!(extension("a.tar.gz"), Some(".gz"));
    }

    #[test]
    fn a_cut_is_between_characters() {
        // Cyrillic and accented Latin: two bytes a character, one place.
        let name = format!(
            "{}.pdf",
            "\u{434}\u{43e}\u{433}\u{43e}\u{432}\u{456}\u{440}-".repeat(8)
        );
        let cut = shortened(&name, 24);
        assert_eq!(cut.chars().count(), 24);
        assert!(
            cut.starts_with("\u{434}\u{43e}\u{433}\u{43e}\u{432}\u{456}\u{440}-")
                && cut.ends_with(".pdf")
        );

        // Wide characters: three bytes each, two places each.
        let name = format!("{}.png", "\u{5199}\u{771f}".repeat(30));
        let cut = shortened(&name, 24);
        assert!(room_of(&cut) <= 24, "{cut}");
        assert!(cut.ends_with(".png") && cut.starts_with('\u{5199}'));
        assert!(
            cut.chars()
                .all(|c| "\u{5199}\u{771f}.png\u{2026}".contains(c))
        );

        // Emoji: four bytes each, two places each.
        let name = "\u{1F389}".repeat(40);
        let cut = shortened(&name, 16);
        assert!(room_of(&cut) <= 16, "{cut}");
        assert_eq!(cut.chars().filter(|c| *c == '\u{1F389}').count(), 7);

        // Every room, every mixture: the result is made of whole
        // characters of the name, in their order, and fits.
        let mixed = "\u{e9}t\u{e9}-\u{5199}\u{771f}-\u{1F389}-na\u{308}me-".repeat(12) + ".webp";
        for room in 0..60 {
            let cut = shortened(&mixed, room);
            assert!(room_of(&cut) <= room.max(1), "{cut} in {room}");
            let (beginning, end) = cut.split_once(ELLIPSIS).expect("an ellipsis");
            assert!(mixed.starts_with(beginning) && mixed.ends_with(end));
        }
    }

    #[test]
    fn a_mark_stays_with_its_character() {
        // "e" with a combining acute, then the ending: the ending never
        // starts with the mark alone.
        let name = format!("{}e\u{301}.txt", "x".repeat(40));
        for room in 6..20 {
            let cut = shortened(&name, room);
            let (_, end) = cut.split_once(ELLIPSIS).expect("an ellipsis");
            assert!(!end.starts_with('\u{301}'), "{cut}");
        }
        // A joiner is not left hanging before the ellipsis.
        let family = "\u{1F468}\u{200D}\u{1F469}\u{200D}\u{1F467}".repeat(10);
        for room in 2..20 {
            let cut = shortened(&family, room);
            let (beginning, _) = cut.split_once(ELLIPSIS).expect("an ellipsis");
            assert!(!beginning.ends_with('\u{200D}'), "{cut}");
        }
    }

    #[test]
    fn no_room_is_no_panic() {
        assert_eq!(shortened("name.png", 0), "\u{2026}");
        assert_eq!(shortened("name.png", 1), "\u{2026}");
        assert_eq!(shortened("name.png", 2), "n\u{2026}");
        assert_eq!(shortened("name.png", 3), "n\u{2026}g");
    }
}
