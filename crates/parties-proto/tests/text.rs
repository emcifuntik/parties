//! The text rules (section 9, "Text"; 04 section 7): normal form, length
//! and forbidden characters of names, topics, reasons, messages, file
//! names, emoji and media types.

use std::borrow::Cow;

use parties_proto::limits::{DEFAULT_MAX_MESSAGE_CHARS, MAX_MESSAGE_CHARS_CEILING};
use parties_proto::text::{self, FORBIDDEN_IN_NAMES, TextError};

fn forbidden(character: char, index: usize) -> TextError {
    TextError::Forbidden { character, index }
}

// ---------------------------------------------------------------------------
// Names
// ---------------------------------------------------------------------------

#[test]
fn a_name_in_normal_form_is_not_copied() {
    for name in ["Mila", "Ève Čapek", "久保田 玲", "loud_guest", "x"] {
        let checked = text::display_name(name).expect("a good name");
        assert!(matches!(checked, Cow::Borrowed(_)), "{name}");
        assert_eq!(checked, name);
    }
    // Trimming borrows too.
    let trimmed = text::display_name("  Mila\t\n").expect("a good name");
    assert!(matches!(trimmed, Cow::Borrowed("Mila")));
}

#[test]
fn names_are_stored_in_nfc() {
    // "é" as "e" and a combining acute accent: two characters before
    // normalisation, one after.
    let decomposed = "Ame\u{301}lie";
    let name = text::display_name(decomposed).expect("a good name");
    assert_eq!(name, "Am\u{E9}lie");
    assert_eq!(name.chars().count(), 6);
    assert!(matches!(name, Cow::Owned(_)));

    // Two spellings of one name are one name after normalisation.
    assert_eq!(
        text::display_name("\u{1E69}"),
        text::display_name("s\u{323}\u{307}")
    );
    assert_eq!(
        text::display_name("s\u{307}\u{323}").expect("normalises"),
        "\u{1E69}"
    );
    // Hangul syllables compose.
    assert_eq!(
        text::display_name("\u{1112}\u{1161}\u{11AB}").expect("normalises"),
        "\u{D55C}"
    );
    // NFC, not NFKC: a compatibility character stays what it is.
    assert_eq!(
        text::display_name("\u{FB01}").expect("a ligature"),
        "\u{FB01}"
    );
    assert_eq!(text::display_name("Ａ").expect("a fullwidth A"), "Ａ");
}

#[test]
fn the_length_is_counted_after_normalisation_in_characters() {
    // 32 letters, each written as two characters: 64 before, 32 after.
    let decomposed = "e\u{301}".repeat(32);
    assert_eq!(decomposed.chars().count(), 64);
    let name = text::display_name(&decomposed).expect("32 characters");
    assert_eq!(name.chars().count(), 32);
    assert_eq!(
        text::display_name(&"e\u{301}".repeat(33)),
        Err(TextError::TooLong { chars: 33, max: 32 })
    );

    // Characters, not bytes: 32 emoji are 128 bytes.
    let wide = "\u{1F600}".repeat(32);
    assert_eq!(wide.len(), 128);
    assert!(text::display_name(&wide).is_ok());
    // And not what a reader sees as one letter either: a letter with a
    // mark that does not compose counts as two.
    let stacked = "x\u{301}".repeat(16);
    assert!(text::display_name(&stacked).is_ok());
    assert_eq!(
        text::display_name(&"x\u{301}".repeat(17)),
        Err(TextError::TooLong { chars: 34, max: 32 })
    );

    // White space at the ends does not count.
    let padded = format!("   {}   ", "a".repeat(32));
    assert_eq!(text::display_name(&padded).expect("32"), "a".repeat(32));
}

#[test]
fn the_bounds_of_every_kind_of_name() {
    assert_eq!(text::display_name(""), Err(TextError::Empty));
    assert_eq!(text::display_name(" \u{3000}\t "), Err(TextError::Empty));
    assert!(text::display_name(&"a".repeat(32)).is_ok());
    assert_eq!(
        text::display_name(&"a".repeat(33)),
        Err(TextError::TooLong { chars: 33, max: 32 })
    );

    type Rule = for<'a> fn(&'a str) -> Result<Cow<'a, str>, TextError>;
    let named: [(Rule, usize); 3] = [
        (text::channel_name, 64),
        (text::role_name, 64),
        (text::server_name, 64),
    ];
    for (rule, max) in named {
        assert_eq!(rule(""), Err(TextError::Empty));
        assert!(rule("a").is_ok());
        assert!(rule(&"a".repeat(max)).is_ok());
        assert_eq!(
            rule(&"a".repeat(max + 1)),
            Err(TextError::TooLong {
                chars: max + 1,
                max
            })
        );
    }
    let optional: [(Rule, usize); 3] =
        [(text::topic, 1024), (text::reason, 512), (text::label, 64)];
    for (rule, max) in optional {
        assert_eq!(rule("").expect("may be empty"), "");
        assert_eq!(rule("   ").expect("may be empty"), "");
        assert!(rule(&"a".repeat(max)).is_ok());
        assert_eq!(
            rule(&"a".repeat(max + 1)),
            Err(TextError::TooLong {
                chars: max + 1,
                max
            })
        );
        // One line: a line break is a control character.
        assert_eq!(rule("one\ntwo"), Err(forbidden('\n', 3)));
    }
    assert_eq!(text::search_query(" "), Err(TextError::Empty));
    assert_eq!(
        text::search_query(" boss fight ").expect("a query"),
        "boss fight"
    );
    assert!(text::search_query(&"q".repeat(256)).is_ok());
    assert!(text::search_query(&"q".repeat(257)).is_err());
}

#[test]
fn a_nickname_may_be_empty_and_then_restores_the_default_name() {
    assert_eq!(text::nickname(""), Ok(None));
    assert_eq!(text::nickname("  \t"), Ok(None));
    assert_eq!(
        text::nickname(" Mila (mod) "),
        Ok(Some(Cow::Borrowed("Mila (mod)")))
    );
    assert_eq!(
        text::nickname(&"n".repeat(33)),
        Err(TextError::TooLong { chars: 33, max: 32 })
    );
    assert_eq!(text::nickname("a\u{200B}b"), Err(forbidden('\u{200B}', 1)));
}

#[test]
fn characters_that_hide_or_reorder_text_are_refused() {
    #[rustfmt::skip]
    let refused = [
        ('\0',        "NUL"),
        ('\t',        "tab, inside a name"),
        ('\u{1B}',    "escape"),
        ('\u{7F}',    "delete"),
        ('\u{85}',    "next line"),
        ('\u{AD}',    "soft hyphen"),
        ('\u{34F}',   "combining grapheme joiner"),
        ('\u{61C}',   "Arabic letter mark"),
        ('\u{115F}',  "Hangul choseong filler"),
        ('\u{180E}',  "Mongolian vowel separator"),
        ('\u{200B}',  "zero-width space"),
        ('\u{200C}',  "zero-width non-joiner"),
        ('\u{200D}',  "zero-width joiner"),
        ('\u{200E}',  "left-to-right mark"),
        ('\u{200F}',  "right-to-left mark"),
        ('\u{2028}',  "line separator"),
        ('\u{2029}',  "paragraph separator"),
        ('\u{202A}',  "left-to-right embedding"),
        ('\u{202E}',  "right-to-left override"),
        ('\u{2060}',  "word joiner"),
        ('\u{2066}',  "left-to-right isolate"),
        ('\u{2069}',  "pop directional isolate"),
        ('\u{2800}',  "Braille blank"),
        ('\u{3164}',  "Hangul filler"),
        ('\u{FEFF}',  "byte order mark"),
        ('\u{FFA0}',  "halfwidth Hangul filler"),
        ('\u{FFF9}',  "interlinear annotation anchor"),
        ('\u{1D173}', "musical begin beam"),
        ('\u{E0001}', "language tag"),
        ('\u{E0041}', "tag Latin capital A"),
    ];
    for (character, what) in refused {
        assert!(text::is_forbidden_in_names(character), "{what}");
        let name = format!("ab{character}cd");
        assert_eq!(
            text::display_name(&name),
            Err(forbidden(character, 2)),
            "{what}"
        );
        assert_eq!(text::channel_name(&name), Err(forbidden(character, 2)));
        assert_eq!(text::reason(&name), Err(forbidden(character, 2)));
    }

    #[rustfmt::skip]
    let allowed = [
        (' ',         "space"),
        ('\u{A0}',    "no-break space"),
        ('\u{3000}',  "ideographic space, inside a name"),
        ('\u{301}',   "combining acute accent"),
        ('\u{FE0F}',  "variation selector 16"),
        ('\u{E0100}', "variation selector 17"),
        ('\u{20E3}',  "combining enclosing keycap"),
        ('\u{1F600}', "an emoji"),
        ('\u{1F3FD}', "a skin tone"),
        ('\u{1F1E9}', "a regional indicator"),
        ('\u{FFFD}',  "the replacement character"),
        ('\u{E000}',  "a private-use character"),
        ('\u{10FFFF}', "the last code point"),
    ];
    for (character, what) in allowed {
        assert!(!text::is_forbidden_in_names(character), "{what}");
        assert!(
            text::display_name(&format!("ab{character}cd")).is_ok(),
            "{what}"
        );
    }
}

#[test]
fn a_spoofed_name_is_refused_where_it_is_spoofed() {
    // "exe.gnp" drawn right to left reads "png.exe".
    assert_eq!(
        text::file_name("photo\u{202E}gnp.exe").expect("cleaned"),
        "photognp.exe"
    );
    assert_eq!(
        text::display_name("Admin\u{202E}"),
        Err(forbidden('\u{202E}', 5))
    );
    // Two names that differ by a character nobody sees.
    assert!(text::display_name("Mila").is_ok());
    assert!(text::display_name("Mi\u{200B}la").is_err());
    // A name that is nothing but invisible characters.
    assert!(text::display_name("\u{3164}").is_err());
    assert!(text::display_name("\u{2800}\u{2800}").is_err());
    // An emoji joined with the zero-width joiner is refused in a name; it
    // is allowed in a message and as a reaction.
    let family = "\u{1F468}\u{200D}\u{1F469}\u{200D}\u{1F467}";
    assert_eq!(text::display_name(family), Err(forbidden('\u{200D}', 1)));
    assert_eq!(text::message(family, 4000, 0), Ok(()));
    assert_eq!(text::reaction_emoji(family), Ok(()));
}

#[test]
fn the_list_of_forbidden_characters_is_sorted_and_pinned() {
    // Ascending and without overlap, as the binary search needs.
    let mut next = 0;
    for &(first, last) in FORBIDDEN_IN_NAMES {
        assert!(first <= last);
        assert!(first >= next, "{first:#X} overlaps the range before it");
        next = last + 1;
    }
    // The list is part of the protocol: its size and its ends are pinned.
    assert_eq!(FORBIDDEN_IN_NAMES.len(), 28);
    let count: u32 = FORBIDDEN_IN_NAMES
        .iter()
        .map(|(first, last)| last - first + 1)
        .sum();
    assert_eq!(count, 4014);
    assert_eq!(FORBIDDEN_IN_NAMES.first(), Some(&(0x0000, 0x001F)));
    assert_eq!(FORBIDDEN_IN_NAMES.last(), Some(&(0xE01F0, 0xE0FFF)));
    // The search agrees with the list at every edge.
    for &(first, last) in FORBIDDEN_IN_NAMES {
        for code in [first, last] {
            let character = char::from_u32(code).expect("a scalar value");
            assert!(text::is_forbidden_in_names(character), "{code:#X}");
        }
        for code in [first.wrapping_sub(1), last + 1] {
            let listed = FORBIDDEN_IN_NAMES
                .iter()
                .any(|(first, last)| (*first..=*last).contains(&code));
            if let Some(character) = char::from_u32(code) {
                assert_eq!(text::is_forbidden_in_names(character), listed, "{code:#X}");
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Messages
// ---------------------------------------------------------------------------

#[test]
fn a_message_is_kept_as_sent() {
    // Line breaks, tabs, a code block, text in both directions, marks that
    // are refused in names: all of it is a message.
    for message in [
        "hello",
        "line one\nline two\r\n\tindented",
        "```rust\nfn main() {}\n```",
        "שלום \u{200F}world\u{200E}",
        "e\u{301}",
        " leading and trailing white space stays ",
    ] {
        assert_eq!(text::message(message, 4000, 0), Ok(()), "{message:?}");
    }
    assert_eq!(text::message("a\0b", 4000, 0), Err(forbidden('\0', 1)));
    assert_eq!(text::message("\0", 4000, 3), Err(forbidden('\0', 0)));
}

#[test]
fn a_message_has_text_or_an_attachment() {
    assert_eq!(text::message("", 4000, 0), Err(TextError::Empty));
    assert_eq!(
        text::message(" \n\t\u{3000}", 4000, 0),
        Err(TextError::Empty)
    );
    assert_eq!(text::message("", 4000, 1), Ok(()));
    assert_eq!(text::message("  ", 4000, 2), Ok(()));
    assert_eq!(text::message(".", 4000, 0), Ok(()));
}

#[test]
fn the_length_of_a_message_is_the_servers_setting() {
    assert_eq!(DEFAULT_MAX_MESSAGE_CHARS, 4000);
    assert_eq!(MAX_MESSAGE_CHARS_CEILING, 8000);
    assert_eq!(text::max_message_chars(0), 4000);
    assert_eq!(text::max_message_chars(1), 1);
    assert_eq!(text::max_message_chars(2000), 2000);
    assert_eq!(text::max_message_chars(8000), 8000);
    assert_eq!(text::max_message_chars(8001), 8000);
    assert_eq!(text::max_message_chars(u32::MAX), 8000);

    let limit = text::max_message_chars(0);
    assert_eq!(text::message(&"x".repeat(4000), limit, 0), Ok(()));
    assert_eq!(
        text::message(&"x".repeat(4001), limit, 0),
        Err(TextError::TooLong {
            chars: 4001,
            max: 4000
        })
    );
    // Characters, not bytes: 4000 emoji are 16,000 bytes.
    assert_eq!(text::message(&"\u{1F600}".repeat(4000), limit, 0), Ok(()));
    // A message is not normalised: what counts is what was sent.
    assert_eq!(
        text::message(&"e\u{301}".repeat(2001), limit, 0),
        Err(TextError::TooLong {
            chars: 4002,
            max: 4000
        })
    );
}

// ---------------------------------------------------------------------------
// File names, emoji, media types
// ---------------------------------------------------------------------------

#[test]
fn a_file_name_is_cleaned_not_refused() {
    let cleaned = |name: &str| text::file_name(name).map(Cow::into_owned);
    assert_eq!(cleaned("report.pdf"), Ok("report.pdf".to_owned()));
    assert!(matches!(
        text::file_name("report.pdf"),
        Ok(Cow::Borrowed("report.pdf"))
    ));
    // Path separators and control characters are removed, so that the name
    // never looks like a path.
    assert_eq!(cleaned("../../etc/passwd"), Ok("....etcpasswd".to_owned()));
    assert_eq!(
        cleaned("C:\\Users\\me\\notes.txt"),
        Ok("C:Usersmenotes.txt".to_owned())
    );
    assert_eq!(cleaned("a\0b\r\nc.txt"), Ok("abc.txt".to_owned()));
    assert_eq!(
        cleaned("  spaced out .txt  "),
        Ok("spaced out .txt".to_owned())
    );
    // NFC, like every name.
    assert_eq!(
        cleaned("re\u{301}sume\u{301}.doc"),
        Ok("r\u{E9}sum\u{E9}.doc".to_owned())
    );
    assert_eq!(
        cleaned("Сборка — финал (2).zip"),
        Ok("Сборка — финал (2).zip".to_owned())
    );

    // What stood on both sides of a removed character composes: the result
    // is in NFC, and cleaning it again changes nothing.
    assert_eq!(cleaned("k\t\u{301}.txt"), Ok("\u{1E31}.txt".to_owned()));
    assert_eq!(cleaned("\u{1E31}.txt"), Ok("\u{1E31}.txt".to_owned()));

    // Nothing left, or too much.
    assert_eq!(cleaned(""), Err(TextError::Empty));
    assert_eq!(cleaned("///"), Err(TextError::Empty));
    assert_eq!(cleaned(" \u{202E}\\ "), Err(TextError::Empty));
    assert!(cleaned(&"n".repeat(255)).is_ok());
    assert_eq!(
        cleaned(&"n".repeat(256)),
        Err(TextError::TooLong {
            chars: 256,
            max: 255
        })
    );
    // What is removed does not count.
    assert!(cleaned(&format!("{}{}", "/".repeat(50), "n".repeat(255))).is_ok());
}

#[test]
fn a_reaction_is_an_emoji_not_text() {
    #[rustfmt::skip]
    let emoji = [
        "👍",
        "🔥",
        "❤\u{FE0F}",
        "👍\u{1F3FD}",                                          // with a skin tone
        "\u{1F468}\u{200D}\u{1F469}\u{200D}\u{1F467}",          // a family, joined
        "\u{1F3F3}\u{FE0F}\u{200D}\u{1F308}",                   // the rainbow flag
        "\u{1F1E9}\u{1F1EA}",                                   // a flag of two regional indicators
        "\u{1F3F4}\u{E0067}\u{E0062}\u{E0073}\u{E0063}\u{E0074}\u{E007F}", // a flag written with tags
        "1\u{FE0F}\u{20E3}",                                    // keycap 1
        "#\u{20E3}",                                            // keycap #, without the selector
        "*\u{FE0F}\u{20E3}",
        "\u{A9}\u{FE0F}",                                       // copyright
        "\u{2139}\u{FE0F}",                                     // information
        "\u{1F170}\u{FE0F}",                                    // the squared A
        "\u{24C2}",                                             // the circled M
        "\u{2764}",
        "\u{2B50}",
    ];
    for sequence in emoji {
        assert_eq!(text::reaction_emoji(sequence), Ok(()), "{sequence}");
    }

    #[rustfmt::skip]
    let not_emoji = [
        "a",
        "ok",
        "1",
        "12",
        "#",
        "1\u{FE0F}",            // a digit that is not a keycap
        "👍a",
        "a👍",
        "👍 ",
        " ",
        "\n",
        "é",
        "я",
        "字",
        "한",
        "①",
        "\u{200D}",             // a joiner that joins nothing
        "\u{FE0F}",
        "👍\u{202E}",
        "👍\0",
        "\u{E0041}",            // a tag without a flag is invisible
    ];
    for sequence in not_emoji {
        assert_eq!(
            text::reaction_emoji(sequence),
            Err(TextError::NotAnEmoji),
            "{sequence:?}"
        );
    }

    assert_eq!(text::reaction_emoji(""), Err(TextError::Empty));
    // 32 bytes at most: eight emoji of four bytes fit, nine do not.
    assert_eq!(text::reaction_emoji(&"👍".repeat(8)), Ok(()));
    assert_eq!(
        text::reaction_emoji(&"👍".repeat(9)),
        Err(TextError::TooLong { chars: 36, max: 32 })
    );
}

#[test]
fn a_media_type_is_a_type_and_a_subtype() {
    for media_type in [
        "image/png",
        "application/zip",
        "application/vnd.oasis.opendocument.text",
        "image/svg+xml",
        "audio/x-wav",
        "text/plain",
        "Application/OCTET-STREAM",
    ] {
        assert_eq!(text::media_type(media_type), Ok(()), "{media_type}");
    }
    for media_type in [
        "",
        "png",
        "/png",
        "image/",
        "image/png/extra",
        "image/png; charset=utf-8",
        "image /png",
        "imäge/png",
        "image/p\0ng",
    ] {
        assert_eq!(
            text::media_type(media_type),
            Err(TextError::NotAMediaType),
            "{media_type:?}"
        );
    }
    let longest = format!("application/{}", "x".repeat(115));
    assert_eq!(longest.len(), 127);
    assert_eq!(text::media_type(&longest), Ok(()));
    assert_eq!(
        text::media_type(&format!("{longest}x")),
        Err(TextError::TooLong {
            chars: 128,
            max: 127
        })
    );
}

#[test]
fn errors_read_well() {
    assert_eq!(TextError::Empty.to_string(), "the text is empty");
    assert_eq!(
        TextError::TooLong { chars: 33, max: 32 }.to_string(),
        "33 characters are more than the 32 allowed"
    );
    assert_eq!(
        TextError::TooManyLines { lines: 33, max: 32 }.to_string(),
        "33 lines are more than the 32 allowed"
    );
    assert_eq!(
        forbidden('\u{202E}', 5).to_string(),
        "the character U+202E is not allowed"
    );
    assert_eq!(
        forbidden('\u{E0001}', 0).to_string(),
        "the character U+E0001 is not allowed"
    );
}
