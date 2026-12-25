//! The rule of a server's description, the one text of a server that may
//! have several lines (`docs/architecture/03-protocol-v2.md` section 9,
//! "Text").

use std::borrow::Cow;

use parties_proto::text::{self, TextError, description};
use proptest::prelude::*;

type Rule = fn(&str) -> Result<Cow<'_, str>, TextError>;

fn forbidden(character: char, index: usize) -> TextError {
    TextError::Forbidden { character, index }
}

#[test]
fn a_description_may_be_empty_and_is_trimmed() {
    assert_eq!(description("").as_deref(), Ok(""));
    assert_eq!(description(" \r\n\t \n").as_deref(), Ok(""));
    assert_eq!(
        description("\n  Games and talk \r\n").as_deref(),
        Ok("Games and talk")
    );
    assert_eq!(description("Cafe\u{301}").as_deref(), Ok("Caf\u{e9}"));
}

#[test]
fn every_line_break_becomes_a_line_feed() {
    for breaks in ["\n", "\r\n", "\r"] {
        let input = format!("Night Shift{breaks}Bring tea{breaks}{breaks}Friends only");
        assert_eq!(
            description(&input).as_deref(),
            Ok("Night Shift\nBring tea\n\nFriends only"),
            "{breaks:?}"
        );
    }
    // Two breaks of different kinds side by side stay two.
    assert_eq!(description("a\n\rb").as_deref(), Ok("a\n\nb"));
    // A text in its normal form is not copied.
    assert!(matches!(description("a\nb"), Ok(Cow::Borrowed("a\nb"))));
}

#[test]
fn nothing_else_that_names_forbid_is_allowed() {
    for character in [
        '\0', '\t', '\u{b}', '\u{c}', '\u{1b}', '\u{85}', '\u{200b}', '\u{2028}', '\u{2029}',
        '\u{202e}', '\u{feff}',
    ] {
        assert_eq!(
            description(&format!("a\r\nb{character}c")),
            Err(forbidden(character, 3)),
            "{character:?}"
        );
    }
}

#[test]
fn the_other_texts_stay_on_one_line() {
    let one_line: [Rule; 6] = [
        text::display_name,
        text::channel_name,
        text::server_name,
        text::topic,
        text::reason,
        text::label,
    ];
    for rule in one_line {
        assert_eq!(rule("one\ntwo"), Err(forbidden('\n', 3)));
        assert_eq!(rule("one\r\ntwo"), Err(forbidden('\r', 3)));
    }
}

#[test]
fn the_length_counts_the_breaks_and_the_lines_are_bounded() {
    let line = "x".repeat(511);
    assert!(description(&format!("{line}\r\n{line}x")).is_ok(), "1024");
    assert_eq!(
        description(&format!("{line}\r\n{line}xx")),
        Err(TextError::TooLong {
            chars: 1025,
            max: 1024
        })
    );
    let lines = |count: usize| vec!["x"; count].join("\n");
    assert!(description(&lines(32)).is_ok());
    // Breaks at the ends are white space and make no line.
    assert!(description(&format!("\n{}\n\n", lines(32))).is_ok());
    assert_eq!(
        description(&lines(33)),
        Err(TextError::TooManyLines { lines: 33, max: 32 })
    );
}

/// Letters, line breaks of every kind, and what the rule stumbles over.
fn tricky_text() -> impl Strategy<Value = String> {
    let part = prop_oneof![
        6 => prop::char::range('a', 'z').prop_map(String::from),
        3 => prop::sample::select(vec!["\n", "\r", "\r\n", " "]).prop_map(str::to_owned),
        1 => prop::sample::select(vec![
            "\t", "\u{301}", "\u{323}", "\u{200B}", "\u{2028}", "\u{202E}", "\u{3000}", "\0",
        ]).prop_map(str::to_owned),
    ];
    prop::collection::vec(part, 0..120).prop_map(|parts| parts.concat())
}

proptest! {
    #[test]
    fn what_is_accepted_is_in_its_normal_form(input in tricky_text()) {
        if let Ok(output) = description(&input) {
            prop_assert!(output.chars().count() <= 1024);
            prop_assert!(output.split('\n').count() <= 32);
            prop_assert!(
                !output.chars().any(|c| c != '\n' && text::is_forbidden_in_names(c))
            );
            prop_assert_eq!(output.trim(), &*output, "trimmed");
            let again = description(&output);
            prop_assert!(matches!(&again, Ok(Cow::Borrowed(same)) if *same == output));
        }
    }

    /// Two texts that differ only in how their lines end are one text.
    #[test]
    fn how_a_line_ends_makes_no_difference(input in tricky_text()) {
        let unix = input.replace("\r\n", "\n").replace('\r', "\n");
        prop_assert_eq!(description(&input), description(&unix));
        let windows = unix.replace('\n', "\r\n");
        prop_assert_eq!(description(&windows), description(&unix));
    }
}
