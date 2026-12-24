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
//! | Ends | At white space, at a control character, at one that is not seen or turns the direction of the text ([`is_forbidden_in_names`], but not U+200C and U+200D), and at `<`, `>` and `"` |
//! | Not a part of it | `.`, `,`, `;`, `:`, `!`, `?`, `'`, `»`, `”` at its end, and a `)` or `]` there that nothing in the address opened |
//! | Needs | A host: a letter or a digit before the first `/`, `?` or `#` |
//!
//! The two joiners belong to an address, and so do the variation selectors:
//! some scripts write words with them, and many emoji are made with them. They
//! change how the letters beside them are drawn, but reorder and hide
//! nothing, and they are opened as they are written.
//!
//! Letters of every script belong to an address. Nothing else is one: no
//! bare name (`example.org`) and no other scheme.

use core::ops::Range;

use crate::text::is_forbidden_in_names;

/// The most addresses of one message that are links. Those after them stay
/// text. Each link is an element of the window, so this bounds what a member
/// can make the others draw.
pub const MAX_LINKS: usize = 16;

/// The schemes of an address, before `://`.
const SCHEMES: [&str; 2] = ["https", "http"];

/// Between the scheme and the rest.
const SEPARATOR: &str = "://";

/// The bytes of every address in `text`, in their order: at most
/// [`MAX_LINKS`], none over another, each on the bounds of characters. One
/// walk through the text, however it is made up.
#[must_use]
pub fn links(text: &str) -> Vec<Range<usize>> {
    let mut found = Vec::new();
    // Where the address before ended, with its punctuation.
    let mut past = 0;
    for (separator, _) in text.match_indices(SEPARATOR) {
        if found.len() == MAX_LINKS {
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
        found.push(start..rest + len);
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

/// Whether no address goes on past `character`. The characters nobody sees
/// are among them, but for the two joiners, which some scripts write words
/// with.
fn ends_link(character: char) -> bool {
    character.is_whitespace()
        || character.is_control()
        || matches!(character, '<' | '>' | '"')
        || (is_forbidden_in_names(character) && !matches!(character, '\u{200C}' | '\u{200D}'))
}
