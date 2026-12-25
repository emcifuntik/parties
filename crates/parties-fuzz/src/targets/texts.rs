//! The rules of the texts a person writes, `parties_proto::text`.

use parties_proto::limits::{MAX_DESCRIPTION_LINES, MAX_MESSAGE_CHARS_CEILING};
use parties_proto::text::{self, TextError};

use crate::{Reached, Shape, Target};

/// The harnesses of this module.
pub const TARGETS: &[Target] = &[Target {
    name: "text_rules",
    run: text_rules,
    shape: Shape::Text,
    max_len: 9000,
    inputs: 10_000,
    words: &[
        b"image/png",
        "\u{1f468}\u{200d}\u{1f469}".as_bytes(),
        b"../",
        b"CON",
        b"\r\n",
    ],
}];

fn text_rules(data: &[u8]) -> Reached {
    let Ok(input) = core::str::from_utf8(data) else {
        return Reached::at("not text");
    };
    type Rule = fn(&str) -> Result<String, TextError>;
    let rules: [Rule; 8] = [
        |text| text::display_name(text).map(Into::into),
        |text| text::nickname(text).map(|name| name.map(Into::into).unwrap_or_default()),
        |text| text::channel_name(text).map(Into::into),
        |text| text::topic(text).map(Into::into),
        |text| text::reason(text).map(Into::into),
        |text| text::label(text).map(Into::into),
        |text| text::search_query(text).map(Into::into),
        |text| text::file_name(text).map(Into::into),
    ];
    let mut reached = Vec::new();
    for rule in rules {
        let Ok(clean) = rule(input) else {
            reached.push(0_u8);
            continue;
        };
        // The clean text is its own clean text: the client checks a name
        // the server cleaned by cleaning it again
        // (`parties-core/src/chat/validate.rs`).
        assert_eq!(rule(&clean).as_ref(), Ok(&clean), "cleaning twice differs");
        assert!(!clean.chars().any(text::is_forbidden_in_names));
        assert_eq!(clean.trim(), clean);
        reached.push(if clean == input { 1 } else { 2 });
    }
    reached.push(described(input));
    if let Ok(name) = text::file_name(input) {
        assert!(!name.contains(['/', '\\', '\0']) && !name.is_empty());
    }
    reached.push(u8::from(
        text::message(input, MAX_MESSAGE_CHARS_CEILING, 0).is_ok(),
    ));
    reached.push(u8::from(text::reaction_emoji(input).is_ok()));
    reached.push(u8::from(text::media_type(input).is_ok()));
    Reached::at(reached)
}

/// The description of a server, the one of these texts with several lines.
fn described(input: &str) -> u8 {
    let Ok(clean) = text::description(input) else {
        return 0;
    };
    assert_eq!(
        text::description(&clean).as_ref(),
        Ok(&clean),
        "cleaning twice differs"
    );
    assert!(
        !clean
            .chars()
            .any(|c| c != '\n' && text::is_forbidden_in_names(c))
    );
    assert!(clean.split('\n').count() <= MAX_DESCRIPTION_LINES);
    assert_eq!(clean.trim(), clean);
    if clean == input { 1 } else { 2 }
}
