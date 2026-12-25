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
        // What nobody sees.
        ("https://a.b/c\u{200B}d", &["https://a.b/c"]),
        // The three characters that stand round an address.
        ("<https://a.b/c>", &["https://a.b/c"]),
        ("\"https://a.b/c\"d", &["https://a.b/c"]),
        ("https://a.b<c", &["https://a.b"]),
    ]);
}

/// Drawn from the right, the first of these reads as an address of
/// `google.com`.
#[test]
fn a_line_that_is_turned_round_has_no_address() {
    assert_eq!(
        found("\u{202E}https://evil.example/moc.elgoog//:sptth"),
        [""; 0]
    );
    let turns = [0x61C, 0x200E, 0x200F]
        .into_iter()
        .chain(0x202A..=0x202E)
        .chain(0x2066..=0x2069)
        .filter_map(char::from_u32);
    for turn in turns {
        for line in [
            format!("{turn}https://a.b/c"),
            format!("so {turn} https://a.b/c"),
            format!("https://a.b/c{turn}d"),
            format!("https://a.b/c {turn}"),
            // Closed before the address.
            format!("{turn}so\u{202C} https://a.b/c"),
            format!("{turn}so\u{2069} https://a.b/c"),
            // These end no line for a text everywhere.
            format!("{turn}\rhttps://a.b/c"),
            format!("{turn}\u{2028}https://a.b/c"),
        ] {
            assert_eq!(found(&line), [""; 0], "{line:?}");
            // The lines beside it are not turned.
            for text in [
                format!("{line}\nhttps://c.d"),
                format!("https://c.d\n{line}"),
                format!("{line}\r\n\nhttps://c.d\n{line}"),
            ] {
                assert_eq!(found(&text), ["https://c.d"], "{text:?}");
            }
        }
    }
}

/// In a line that begins with a letter that is read from the right, the
/// first of these reads as an address of `google.com`.
#[test]
fn an_address_with_a_letter_read_from_the_right_is_none() {
    let of_every_block = [
        '\u{590}',
        '\u{5D0}',
        '\u{645}',
        '\u{660}',
        '\u{6F1}',
        '\u{8FF}',
        '\u{FB1D}',
        '\u{FDFF}',
        '\u{FE70}',
        '\u{10800}',
        '\u{10E60}',
        '\u{10FFF}',
        '\u{1E800}',
        '\u{1EFFF}',
    ];
    for letter in of_every_block {
        for address in [
            format!("https://evil.example/{letter}/https://google.com"),
            format!("https://{letter}.example"),
            format!("https://a.b/{letter}"),
            format!("https://a.b/c.{letter}"),
        ] {
            for text in [
                address.clone(),
                format!("{letter} {address}"),
                format!("so {address} so"),
            ] {
                assert_eq!(found(&text), [""; 0], "{text:?}");
            }
            assert!(!is_link(&address), "{address:?}");
            // The ones beside it are what they were.
            let text = format!("https://c.d {address} https://e.f");
            assert_eq!(found(&text), ["https://c.d", "https://e.f"], "{text:?}");
        }
    }
    // The characters beside the blocks.
    for letter in [
        '\u{58F}',
        '\u{900}',
        '\u{FB17}',
        '\u{FE6F}',
        '\u{11005}',
        '\u{1F000}',
    ] {
        let address = format!("https://a.b/{letter}");
        assert_eq!(found(&address), [address.as_str()]);
    }
}

/// Such a letter beside an address leaves it as it is.
#[test]
fn an_address_beside_letters_read_from_the_right_is_one() {
    for letter in ['\u{5D0}', '\u{645}', '\u{661}'] {
        for address in [
            WITH_A_QUERY,
            "https://a.b:8080/1",
            "http://127.0.0.1:80",
            "http://[::1]:80/a",
            "https://a.b/c_(d)",
            "https://a.b/{c}[1]",
            "https://例え.テスト/パス",
        ] {
            for text in [
                format!("{letter} {address}"),
                format!("{letter} ({address}) {letter}"),
                format!("{letter} \"{address}\"{letter}"),
                format!("so {address} {letter}"),
            ] {
                assert_eq!(found(&text), [address], "{text:?}");
            }
        }
    }
}

/// The first is drawn as `④③②①@https://google.com`, and its host is
/// 0.0.4.210.
#[test]
fn an_address_in_a_line_read_from_the_right_has_no_signs_without_direction() {
    for address in [
        "https://google.com@①②③④",
        "http://google.com@⑯⑧.①.①.①/",
        "https://a.b/½",
        "https://a.b/²",
        "https://a.b/🦀",
        // Letters, and without a direction all the same.
        "https://google.com@\u{2C6}\u{2C7}",
        "https://a.b/\u{A717}",
        "https://google.com@\u{10140}\u{10174}",
    ] {
        for line in [format!("של {address}"), format!("so {address} \u{645}")] {
            assert_eq!(found(&line), [""; 0], "{line:?}");
        }
        // Nothing turns them round where nothing is read from the right.
        assert_eq!(found(address), [address]);
    }
    // Circled letters have the direction of letters.
    holds(&[
        ("של https://google.com@ⓐⓑ", &["https://google.com@ⓐⓑ"]),
        ("של https://a.b/Ⓐé", &["https://a.b/Ⓐé"]),
    ]);
}

/// A bracket whose other half is beside the address takes the direction of
/// what is between the two, and parts the address where it stands.
#[test]
fn an_address_shares_no_brackets_with_a_line_read_from_the_right() {
    for (open, close) in [('(', ')'), ('[', ']'), ('{', '}'), ('\u{300C}', '\u{300D}')] {
        let opens = format!("https://evil.example/{open}https://google.com");
        let closes = format!("https://evil.example/{close}https://google.com");
        for line in [
            format!("\u{5D0} {opens} \u{5D0}{close}"),
            format!("\u{5D0} {open}\u{5D0} {closes}"),
        ] {
            assert_eq!(found(&line), [""; 0], "{line:?}");
        }
        // Where nothing is read from the right they part nothing.
        for address in [&opens, &closes] {
            assert_eq!(found(address), [address.as_str()]);
        }
    }
    holds(&[
        ("\u{5D0} https://a.b/(c[d)e]f", &[]),
        ("\u{5D0} https://a.b/(c[d]e)f", &["https://a.b/(c[d]e)f"]),
        // The last bracket is the sentence's.
        ("(\u{5D0} https://a.b/c)", &["https://a.b/c"]),
        // Another line is another matter.
        ("\u{5D0}\nhttps://a.b/(c", &["https://a.b/(c"]),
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
    let hindi = "https://hi.wikipedia.org/wiki/क्\u{200D}ष";
    let emoji = "https://a.b/🦀";
    for address in [cyrillic, japanese, hindi, emoji] {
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
    for between in [" ", "\n"] {
        let many = format!("https://a.b{between}").repeat(MAX_LINKS + 5);
        assert_eq!(links(&many).len(), MAX_LINKS);
    }
}

/// A text of nothing but beginnings, or of nothing but brackets, is walked
/// once. Walked again from each beginning, either of these takes minutes.
#[test]
fn a_hostile_text_is_walked_once() {
    for piece in [
        "http://",
        "http://@",
        "http://a(",
        "://",
        "http:///(",
        "\n",
        "http://a\n",
    ] {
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
        "https://a.b/\u{5D0}/https://c.d",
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
            "”", "\"", "<", ">", " ", "\n", "\u{202E}", "\u{2069}", "\u{5D0}", "\u{661}", "a", "я",
            "例", "🦀", "#", "\\",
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
            let line = text[..range.start].rfind('\n').map_or(0, |end| end + 1);
            let turned = text[line..range.end].contains(['\u{202E}', '\u{2069}']);
            prop_assert!(!turned, "{:?} is turned round", text);
            let from_the_right = text[range.clone()].contains(['\u{5D0}', '\u{661}']);
            prop_assert!(!from_the_right, "{:?}", text);
            prop_assert!(range.start >= past && range.end > range.start);
            // On the bounds of characters, or this is `None`.
            let address = text.get(range.clone());
            prop_assert!(address.is_some_and(is_link), "{address:?} in {text:?}");
            past = range.end;
        }
    }
}
