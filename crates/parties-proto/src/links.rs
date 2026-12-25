//! The addresses in the text of a message
//! (`docs/architecture/04-connection-security.md` section 7).
//!
//! A message is the text of another person, and the client opens what it
//! finds here in the browser of the system. So one function says what an
//! address is, for the text that is shown ([`links`]) and for what is about
//! to be opened ([`is_link`]). An address is opened as it is written and
//! shown whole: what is read is what is opened.
//!
//! | | |
//! |---|---|
//! | Begins | `http://` or `https://`, in any case, not in the middle of a word |
//! | Ends | At white space, at a control character, at one that is not seen ([`is_forbidden_in_names`], but not U+200C and U+200D), and at `<`, `>` and `"` |
//! | Not a part of it | `.`, `,`, `;`, `:`, `!`, `?`, `'`, `»`, `”` at its end, and a `)` or `]` there that nothing in the address opened |
//! | Needs | A host: a letter or a digit before the first `/`, `?` or `#` |
//!
//! A line with a character that turns the direction of the text has no
//! address at all (`turns_direction`), wherever in it the character stands:
//! one before an address draws it from its end to its beginning, and
//! `moc.elpmaxe//:sptth` in it reads as another.
//!
//! The two joiners belong to an address, and so do the variation selectors:
//! some scripts write words with them, and many emoji are made with them. They
//! change how the letters beside them are drawn, but reorder and hide
//! nothing, and they are opened as they are written.
//!
//! Letters of every script belong to an address, but one with a letter that
//! is read from the right is no link ([`RIGHT_TO_LEFT`]). Nothing else is one
//! either: no bare name (`example.org`) and no other scheme.

use core::ops::{Range, RangeInclusive};

use crate::text::is_forbidden_in_names;

/// The most addresses of one message that are links. Those after them stay
/// text. Each link is an element of the window, so this bounds what a member
/// can make the others draw.
pub const MAX_LINKS: usize = 16;

/// The schemes of an address, before `://`.
const SCHEMES: [&str; 2] = ["https", "http"];

/// Between the scheme and the rest.
const SEPARATOR: &str = "://";

/// Where the letters, the digits and the signs are that are read from the
/// right: the blocks UAX #9 gives to scripts of that direction, which are
/// theirs also where no character has a place yet. An address that holds one
/// is drawn in parts, and in a line that begins with such a letter from its
/// last part to its first: its host is not where it is looked for, and
/// another address stands there.
const RIGHT_TO_LEFT: [RangeInclusive<char>; 5] = [
    '\u{590}'..='\u{8FF}',
    '\u{FB1D}'..='\u{FDFF}',
    '\u{FE70}'..='\u{FEFF}',
    '\u{10800}'..='\u{10FFF}',
    '\u{1E800}'..='\u{1EFFF}',
];

/// The letters outside of [`RIGHT_TO_LEFT`] that have no direction of their
/// own (class ON of UAX #9): signs like `ˆ` that are counted as letters, and
/// the numerals of ancient Greece. Every other letter there is read from the
/// left, or is a mark that is read as what it stands on.
const WITHOUT_DIRECTION: [RangeInclusive<char>; 9] = [
    '\u{2B9}'..='\u{2BA}',
    '\u{2C6}'..='\u{2CF}',
    '\u{2EC}'..='\u{2EC}',
    '\u{374}'..='\u{374}',
    '\u{2E2F}'..='\u{2E2F}',
    '\u{A67F}'..='\u{A67F}',
    '\u{A717}'..='\u{A71F}',
    '\u{A788}'..='\u{A788}',
    '\u{10140}'..='\u{10174}',
];

/// The bytes of every address in `text`, in their order: at most
/// [`MAX_LINKS`], none over another, each on the bounds of characters. One
/// walk through the text, however it is made up.
#[must_use]
pub fn links(text: &str) -> Vec<Range<usize>> {
    let mut found = Vec::new();
    let mut begin = 0;
    // The direction of the text begins anew behind a line break. The other
    // characters it begins anew behind are left out: this refuses the more.
    for line in text.split_inclusive('\n') {
        if !line.contains(turns_direction) {
            let of_line = links_of_line(line, MAX_LINKS - found.len());
            found.extend(
                of_line
                    .into_iter()
                    .map(|link| begin + link.start..begin + link.end),
            );
        }
        begin += line.len();
    }
    found
}

/// The addresses in a line of a text, `most` of them at most.
fn links_of_line(text: &str, most: usize) -> Vec<Range<usize>> {
    let mut found = Vec::new();
    let mixed = text.contains(is_right_to_left);
    // Where the address before ended, with its punctuation.
    let mut past = 0;
    for (separator, _) in text.match_indices(SEPARATOR) {
        if found.len() == most {
            break;
        }
        let Some(start) = scheme_before(text, separator).filter(|start| *start >= past) else {
            continue;
        };
        let rest = separator + SEPARATOR.len();
        // Before the walk to the end: a text of nothing but beginnings
        // would have it walked once for each.
        if !has_host(&text[rest..]) {
            continue;
        }
        let (len, walked) = extent(&text[rest..]);
        past = rest + walked;
        let link = start..rest + len;
        if keeps_its_order(&text[link.clone()], mixed) {
            found.push(link);
        }
    }
    found
}

/// Whether `text` is one address and nothing else.
#[must_use]
pub fn is_link(text: &str) -> bool {
    matches!(links(text).as_slice(), [link] if *link == (0..text.len()))
}

/// Where the scheme that ends at `separator` begins, if it is one of
/// [`SCHEMES`] and begins a word.
fn scheme_before(text: &str, separator: usize) -> Option<usize> {
    let before = &text.as_bytes()[..separator];
    let scheme = SCHEMES.into_iter().find(|scheme| {
        let tail = before.len().checked_sub(scheme.len());
        tail.is_some_and(|tail| before[tail..].eq_ignore_ascii_case(scheme.as_bytes()))
    })?;
    // The scheme is ASCII: its first byte begins a character.
    let start = separator - scheme.len();
    let in_word = text[..start]
        .chars()
        .next_back()
        .is_some_and(char::is_alphanumeric);
    (!in_word).then_some(start)
}

/// Whether what follows the scheme names a host. A user name before it and
/// a port after it are none.
fn has_host(rest: &str) -> bool {
    let authority = rest
        .split(|character| matches!(character, '/' | '\\' | '?' | '#') || ends_link(character))
        .next()
        .unwrap_or_default();
    let host = authority
        .rsplit_once('@')
        .map_or(authority, |(_, host)| host);
    // The colons of an address in brackets (`[::1]:80`) are its own.
    let named = match host.strip_prefix('[') {
        Some(host) => host.split(']').next(),
        None => host.split(':').next(),
    };
    named.is_some_and(|name| name.contains(char::is_alphanumeric))
}

/// How long the address is that `rest` begins with, without and with the
/// punctuation after it.
fn extent(rest: &str) -> (usize, usize) {
    let mut len = 0;
    let (mut round, mut square) = (0_usize, 0_usize);
    for (at, character) in rest.char_indices() {
        if ends_link(character) {
            return (len, at);
        }
        let belongs = match character {
            '.' | ',' | ';' | ':' | '!' | '?' | '\'' | '»' | '”' => false,
            '(' => {
                round += 1;
                true
            }
            '[' => {
                square += 1;
                true
            }
            ')' => closes(&mut round),
            ']' => closes(&mut square),
            _ => true,
        };
        // What does not belong to an end belongs to the middle: the next
        // character that belongs takes it in.
        if belongs {
            len = at + character.len_utf8();
        }
    }
    (len, rest.len())
}

/// Takes one of the brackets that are open, if any is.
fn closes(open: &mut usize) -> bool {
    let closes = *open > 0;
    *open = open.saturating_sub(1);
    closes
}

fn is_right_to_left(character: char) -> bool {
    RIGHT_TO_LEFT.iter().any(|block| block.contains(&character))
}

/// Whether `address` is drawn from its beginning to its end, also in a line
/// that is `mixed`: one with letters that are read from the right.
///
/// The scheme it begins with keeps the letters, digits and signs behind it
/// in its direction, all but brackets: a pair takes the direction of the
/// line if a letter of that direction is between the two (rule N0 of UAX #9),
/// and an address with one of them in it is parted there. So in such a line
/// each bracket of an address has its other half in it.
///
/// What has no direction and stands at the end takes that of the line too:
/// `https://google.com@①②` is drawn as `②①@https://google.com`. So of what
/// is not ASCII only letters with a direction belong, and with that no
/// numeral, no bracket and no other sign.
fn keeps_its_order(address: &str, mixed: bool) -> bool {
    let directed = |character: char| {
        character.is_alphabetic()
            && !WITHOUT_DIRECTION
                .iter()
                .any(|block| block.contains(&character))
    };
    let plain = |character: char| character.is_ascii() || directed(character);
    !address.contains(is_right_to_left)
        && (!mixed || (address.chars().all(plain) && brackets_match(address)))
}

/// Whether every bracket of `address` has its other half in it.
fn brackets_match(address: &str) -> bool {
    let mut open = Vec::new();
    for character in address.chars() {
        match character {
            '(' => open.push(')'),
            '[' => open.push(']'),
            '{' => open.push('}'),
            ')' | ']' | '}' if open.pop() != Some(character) => return false,
            _ => {}
        }
    }
    open.is_empty()
}

/// Whether `character` is there to turn the direction of the text and for
/// nothing else: those Unicode has the property `Bidi_Control` for. The
/// embeddings, overrides and isolates turn letters round. The three marks
/// (U+061C, U+200E and U+200F) turn no letter, but one of them at the
/// beginning of a line puts the parts of an address with letters of two
/// directions in another order, and nobody sees why.
fn turns_direction(character: char) -> bool {
    matches!(
        character,
        '\u{61C}' | '\u{200E}' | '\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}'
    )
}

/// Whether no address goes on past `character`. The characters nobody sees
/// are among them, but for the two joiners, which some scripts write words
/// with.
fn ends_link(character: char) -> bool {
    character.is_whitespace()
        || character.is_control()
        || matches!(character, '<' | '>' | '"')
        || (is_forbidden_in_names(character) && !matches!(character, '\u{200C}' | '\u{200D}'))
}
