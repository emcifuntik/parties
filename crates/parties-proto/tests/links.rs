//! The addresses in the text of a message: where one begins, where it ends
//! and what is none.

use parties_proto::links::{MAX_LINKS, is_link, links};
use proptest::prelude::*;

/// What [`links`] finds in `text`, as text.
fn found(text: &str) -> Vec<&str> {
    links(text).into_iter().map(|range| &text[range]).collect()
}

/// A text, and the addresses in it.
type Row = (&'static str, &'static [&'static str]);

fn holds(rows: &[Row]) {
    for (text, expected) in rows {
        assert_eq!(found(text), *expected, "{text:?}");
    }
}

/// An address of the shape a person sent: a query with an address of its
/// own in it, escaped.
const WITH_A_QUERY: &str =
    "https://example.org/?id=1&host=https%3A%2F%2Fexample.org%2Fserver&key=a-b_c~d";

#[test]
fn an_address_begins_with_one_of_two_schemes() {
    holds(&[
        (WITH_A_QUERY, &[WITH_A_QUERY]),
        ("http://example.org", &["http://example.org"]),
        ("HTTPS://Example.ORG/A", &["HTTPS://Example.ORG/A"]),
        ("see hTTp://a.b now", &["hTTp://a.b"]),
        ("(http://a.b", &["http://a.b"]),
        ("see:https://a.b", &["https://a.b"]),
        ("смотри https://a.b", &["https://a.b"]),
        // In the middle of a word.
        ("xhttp://a.b", &[]),
        ("яhttps://a.b", &[]),
        ("1http://a.b", &[]),
        ("shttps://a.b", &[]),
        // No other scheme, and no bare name.
        ("example.org www.example.org", &[]),
        ("ftp://a.b file:///c:/x.exe javascript://a.b", &[]),
        ("parties://a.b mailto:a@b.c //a.b", &[]),
        ("http:/a.b http:a.b https//a.b", &[]),
        ("", &[]),
        ("://", &[]),
    ]);
}

#[test]
fn an_address_ends_where_nothing_of_it_can_follow() {
    holds(&[
        // White space of every kind.
        ("https://a.b/c d", &["https://a.b/c"]),
        ("https://a.b/c\nd", &["https://a.b/c"]),
        ("https://a.b/c\r\nd", &["https://a.b/c"]),
        ("https://a.b/c\td", &["https://a.b/c"]),
        ("https://a.b/c\u{A0}d", &["https://a.b/c"]),
        ("https://a.b/c\u{2028}d", &["https://a.b/c"]),
        ("https://a.b/c\u{3000}d", &["https://a.b/c"]),
        // Control characters.
        ("https://a.b/c\u{7}d", &["https://a.b/c"]),
        ("https://a.b/c\u{85}d", &["https://a.b/c"]),
        // What turns the direction of the text, and what nobody sees.
        ("https://a.b/c\u{202E}gpj.exe", &["https://a.b/c"]),
        ("https://a.b/c\u{2066}d", &["https://a.b/c"]),
        ("https://a.b/c\u{200F}d", &["https://a.b/c"]),
        ("https://a.b/c\u{61C}d", &["https://a.b/c"]),
        ("https://a.b/c\u{200B}d", &["https://a.b/c"]),
        // The three characters that stand round an address.
        ("<https://a.b/c>", &["https://a.b/c"]),
        ("\"https://a.b/c\"d", &["https://a.b/c"]),
        ("https://a.b<c", &["https://a.b"]),
    ]);
}

#[test]
fn the_punctuation_after_an_address_is_the_sentences() {
    for mark in [
        ".", ",", ";", ":", "!", "?", "'", "»", "”", "...", "?!", ".»",
    ] {
        let text = format!("https://a.b/c{mark} d");
        assert_eq!(found(&text), ["https://a.b/c"], "{text:?}");
        let text = format!("https://a.b/c{mark}");
        assert_eq!(found(&text), ["https://a.b/c"], "{text:?}");
        // In the middle it is the address's.
        let text = format!("https://a.b/c{mark}d");
        assert_eq!(found(&text), [text.as_str()], "{text:?}");
    }
    holds(&[
        ("https://a.b/?q=1&r=", &["https://a.b/?q=1&r="]),
        ("https://a.b/c/ d", &["https://a.b/c/"]),
        ("https://a.b/c- d", &["https://a.b/c-"]),
    ]);
}

#[test]
fn a_bracket_belongs_to_the_address_that_opened_it() {
    holds(&[
        ("(see https://a.b/c)", &["https://a.b/c"]),
        ("(see https://a.b/c).", &["https://a.b/c"]),
        ("[https://a.b/c]", &["https://a.b/c"]),
        ("https://a.b/c_(d)", &["https://a.b/c_(d)"]),
        ("(https://a.b/c_(d))", &["https://a.b/c_(d)"]),
        ("(https://a.b/c_(d).)", &["https://a.b/c_(d)"]),
        ("https://a.b/c[1]", &["https://a.b/c[1]"]),
        ("[https://a.b/c[1]]", &["https://a.b/c[1]"]),
        // One that was closed before it was opened opens nothing.
        ("https://a.b/c)(d", &["https://a.b/c)(d"]),
        ("https://a.b/c)d)", &["https://a.b/c)d"]),
        // Each kind closes its own.
        ("https://a.b/(c]", &["https://a.b/(c"]),
    ]);
}

#[test]
fn letters_of_every_script_belong_to_an_address() {
    let cyrillic = "https://ru.wikipedia.org/wiki/Заглавная_страница";
    let japanese = "https://例え.テスト/パス";
    // Written with a joiner that has no width.
    let persian = "https://fa.wikipedia.org/wiki/می\u{200C}خواهم";
    let emoji = "https://a.b/🦀";
    for address in [cyrillic, japanese, persian, emoji] {
        assert_eq!(found(address), [address]);
        assert_eq!(found(&format!("а {address}, б")), [address]);
    }
}

#[test]
fn an_address_needs_a_host() {
    holds(&[
        ("http://", &[]),
        ("https:// a.b", &[]),
        ("http:///etc/passwd", &[]),
        ("http://?q", &[]),
        ("http://#a", &[]),
        ("http://\\a", &[]),
        ("http://...", &[]),
        ("http://:80/", &[]),
        ("http://user@/", &[]),
        ("http://localhost", &["http://localhost"]),
        ("http://127.0.0.1:80/a", &["http://127.0.0.1:80/a"]),
        ("http://[::1]", &["http://[::1]"]),
        ("http://[::1]:80/a", &["http://[::1]:80/a"]),
        ("http://user:1@a.b/", &["http://user:1@a.b/"]),
        // One without is no reason to miss the next.
        ("http:// http:///x https://a.b", &["https://a.b"]),
    ]);
}

#[test]
fn a_text_has_as_many_links_as_addresses_up_to_the_bound() {
    holds(&[
        (
            "https://a.b/1 and https://a.b/2, https://a.b/1",
            &["https://a.b/1", "https://a.b/2", "https://a.b/1"],
        ),
        // Nothing ends the first one: it is one address.
        (
            "https://a.b/?to=https://c.d/",
            &["https://a.b/?to=https://c.d/"],
        ),
        ("https://a.b,https://c.d", &["https://a.b,https://c.d"]),
        ("https://a.b\"https://c.d", &["https://a.b", "https://c.d"]),
    ]);
    let many = "https://a.b ".repeat(MAX_LINKS + 5);
    assert_eq!(links(&many).len(), MAX_LINKS);
}

/// A text of nothing but beginnings, or of nothing but brackets, is walked
/// once. Walked again from each beginning, either of these takes minutes.
#[test]
fn a_hostile_text_is_walked_once() {
    for piece in ["http://", "http://@", "http://a(", "://", "http:///("] {
        let text = piece.repeat(4_000_000 / piece.len());
        let started = std::time::Instant::now();
        assert!(links(&text).len() <= MAX_LINKS);
        assert!(started.elapsed().as_secs() < 20, "{piece:?}");
    }
}

#[test]
fn only_an_address_and_nothing_else_is_a_link() {
    for address in [WITH_A_QUERY, "http://a", "HTTP://A.B/(c)"] {
        assert!(is_link(address), "{address:?}");
    }
    for other in [
        "",
        " https://a.b",
        "https://a.b ",
        "https://a.b\n",
        "https://a.b\ncalc.exe",
        "https://a.b.",
        "https://a.b https://c.d",
        "https://a.b\"",
        "https://a.b\u{202E}",
        "https://",
        "example.org",
        "file:///C:/Windows/System32/calc.exe",
        "javascript:alert(1)",
        "javascript://a.b",
        "parties://a.b",
        "C:\\Windows\\System32\\calc.exe",
        "\\\\server\\share",
        "/bin/sh",
        "-https://a.b",
    ] {
        assert!(!is_link(other), "{other:?}");
    }
}

/// Texts made of what makes up addresses, and of anything.
fn pieces() -> impl Strategy<Value = String> {
    let piece = prop_oneof![
        prop::sample::select(vec![
            "http", "https", "HTTPS", "://", "/", ":", "@", ".", ",", "(", ")", "[", "]", "?", "»",
            "”", "\"", "<", ">", " ", "\n", "\u{202E}", "a", "я", "例", "🦀", "#", "\\",
        ])
        .prop_map(str::to_owned),
        any::<char>().prop_map(String::from),
    ];
    prop::collection::vec(piece, 0..60).prop_map(|pieces| pieces.concat())
}

proptest! {
    #[test]
    fn what_is_found_is_in_order_and_is_an_address(text in pieces()) {
        let mut past = 0;
        let ranges = links(&text);
        prop_assert!(ranges.len() <= MAX_LINKS);
        for range in ranges {
            prop_assert!(range.start >= past && range.end > range.start);
            // On the bounds of characters, or this is `None`.
            let address = text.get(range.clone());
            prop_assert!(address.is_some_and(is_link), "{address:?} in {text:?}");
            past = range.end;
        }
    }
}
