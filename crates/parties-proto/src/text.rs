//! The rules for text that comes from a peer
//! (`docs/architecture/03-protocol-v2.md` section 9, "Text";
//! `docs/architecture/04-connection-security.md` section 7).
//!
//! Text is validated once, at the boundary. The server applies these
//! functions to every request, and a client applies them before it sends,
//! so that a user learns about a problem while typing. Both get the same
//! answer, because both call the same code.
//!
//! | Text | Function | Normal form | Characters | Not allowed |
//! |---|---|---|---|---|
//! | Display name, nickname | [`display_name`], [`nickname`] | NFC, trimmed | 1 to 32 | [`FORBIDDEN_IN_NAMES`] |
//! | Channel, role, server name | [`channel_name`], [`role_name`], [`server_name`] | NFC, trimmed | 1 to 64 | the same |
//! | Topic | [`topic`] | NFC, trimmed | 0 to 1024 | the same |
//! | Server description | [`description`] | NFC, trimmed, line breaks as U+000A | 0 to 1024, on 1 to 32 lines | the same but U+000A |
//! | Reason | [`reason`] | NFC, trimmed | 0 to 512 | the same |
//! | Label of a join code or key | [`label`] | NFC, trimmed | 0 to 64 | the same |
//! | Search query | [`search_query`] | NFC, trimmed | 1 to 256 | the same |
//! | File name | [`file_name`] | NFC, cleaned, trimmed | 1 to 255 | removed: the same, `/` and `\` |
//! | Message | [`message`] | as sent | up to the server's setting | U+0000 |
//! | Emoji of a reaction | [`reaction_emoji`] | as sent | 1 to 32 bytes | anything that is not an emoji sequence |
//! | Media type | [`media_type`] | as sent | 3 to 127 bytes | anything but `type/subtype` |
//!
//! A **character** is a Unicode scalar value, a `char`, counted after
//! normalisation: not a byte and not what a user sees as one letter. NFC is
//! Unicode Normalization Form C. **Trimmed** means that the white space at
//! both ends is removed (the Unicode property `White_Space`).
//!
//! The functions that normalise return the normal form, borrowed from the
//! input when the input already is in it. What is stored and sent on is
//! the returned text, never the input.
//!
//! A message is the one text that is kept as sent: white space and line
//! breaks belong to it, and a code block would not survive normalisation.
//!
//! # Example
//!
//! ```
//! use parties_proto::text::{self, TextError};
//!
//! // "e" followed by a combining acute accent, with a space at the end.
//! assert_eq!(text::display_name("Ève\u{301} ").as_deref(), Ok("Èvé"));
//! assert_eq!(text::display_name("   "), Err(TextError::Empty));
//! // A right-to-left override, which would let a name read as another.
//! assert_eq!(
//!     text::display_name("gnp.exe\u{202E}"),
//!     Err(TextError::Forbidden { character: '\u{202E}', index: 7 }),
//! );
//! ```

use std::borrow::Cow;

use thiserror::Error;
use unicode_normalization::{UnicodeNormalization, is_nfc};

use crate::limits::{
    DEFAULT_MAX_MESSAGE_CHARS, MAX_DESCRIPTION_CHARS, MAX_DESCRIPTION_LINES,
    MAX_DISPLAY_NAME_CHARS, MAX_FILE_NAME_CHARS, MAX_LABEL_CHARS, MAX_MEDIA_TYPE_LEN,
    MAX_MESSAGE_CHARS_CEILING, MAX_NAME_CHARS, MAX_REACTION_EMOJI_LEN, MAX_REASON_CHARS,
    MAX_SEARCH_QUERY_CHARS, MAX_TOPIC_CHARS, MIN_DISPLAY_NAME_CHARS, MIN_NAME_CHARS,
};

/// Why a text is refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Error)]
pub enum TextError {
    /// Nothing is left after normalisation where at least one character is
    /// needed.
    #[error("the text is empty")]
    Empty,
    /// The text has more characters than allowed.
    #[error("{chars} characters are more than the {max} allowed")]
    TooLong {
        /// How many characters the text has after normalisation.
        chars: usize,
        /// How many it may have.
        max: usize,
    },
    /// The text has more lines than allowed.
    #[error("{lines} lines are more than the {max} allowed")]
    TooManyLines {
        /// How many lines the text has after normalisation.
        lines: usize,
        /// How many it may have.
        max: usize,
    },
    /// The text holds a character that is not allowed in it.
    #[error("the character U+{:04X} is not allowed", u32::from(*.character))]
    Forbidden {
        /// The first such character.
        character: char,
        /// Its place in the normalised text, counted in characters from 0.
        index: usize,
    },
    /// The text is not an emoji sequence.
    #[error("the text is not an emoji")]
    NotAnEmoji,
    /// The text is not a media type of the form `type/subtype`.
    #[error("the text is not a media type")]
    NotAMediaType,
}

/// The characters that no name, topic, reason or label may hold, nor a
/// description but for the line feed, as inclusive ranges in ascending
/// order. They are the characters that draw nothing or change how the text
/// around them is drawn, so that two names can look the same and be
/// different, or look different from what they are:
///
/// - control characters (the general category Cc), and the line and
///   paragraph separators;
/// - format characters (the general category Cf). That includes the
///   bidirectional marks, embeddings, overrides and isolates, the
///   zero-width space, joiner and non-joiner, the soft hyphen and the tag
///   characters;
/// - the other characters that are drawn as nothing: the combining
///   grapheme joiner, the Hangul fillers, two Khmer vowels, the Braille
///   blank, and the code points Unicode keeps aside as ignorable.
///
/// Variation selectors are not in the list: they choose between the glyphs
/// of the character before them, an emoji for example.
///
/// The list is part of the protocol. It does not follow new versions of
/// Unicode by itself.
pub const FORBIDDEN_IN_NAMES: &[(u32, u32)] = &[
    (0x0000, 0x001F),
    (0x007F, 0x009F),
    (0x00AD, 0x00AD),
    (0x034F, 0x034F),
    (0x0600, 0x0605),
    (0x061C, 0x061C),
    (0x06DD, 0x06DD),
    (0x070F, 0x070F),
    (0x0890, 0x0891),
    (0x08E2, 0x08E2),
    (0x115F, 0x1160),
    (0x17B4, 0x17B5),
    (0x180E, 0x180E),
    (0x200B, 0x200F),
    (0x2028, 0x202E),
    (0x2060, 0x206F),
    (0x2800, 0x2800),
    (0x3164, 0x3164),
    (0xFEFF, 0xFEFF),
    (0xFFA0, 0xFFA0),
    (0xFFF0, 0xFFFB),
    (0x110BD, 0x110BD),
    (0x110CD, 0x110CD),
    (0x13430, 0x1343F),
    (0x1BCA0, 0x1BCA3),
    (0x1D173, 0x1D17A),
    (0xE0000, 0xE00FF),
    (0xE01F0, 0xE0FFF),
];

/// Whether `character` is one of [`FORBIDDEN_IN_NAMES`].
#[must_use]
pub fn is_forbidden_in_names(character: char) -> bool {
    let code = u32::from(character);
    FORBIDDEN_IN_NAMES
        .binary_search_by(|&(first, last)| {
            if code < first {
                core::cmp::Ordering::Greater
            } else if code > last {
                core::cmp::Ordering::Less
            } else {
                core::cmp::Ordering::Equal
            }
        })
        .is_ok()
}

/// NFC, then trimmed. Borrows from the input when it is in NFC already.
fn normalized(input: &str) -> Cow<'_, str> {
    if is_nfc(input) {
        Cow::Borrowed(input.trim())
    } else {
        let composed: String = input.nfc().collect();
        let trimmed = composed.trim();
        if trimmed.len() == composed.len() {
            Cow::Owned(composed)
        } else {
            Cow::Owned(trimmed.to_owned())
        }
    }
}

/// Checks a normalised text against the characters that are `forbidden` in
/// it and the bounds on its length.
fn checked(
    text: &str,
    forbidden: impl Fn(char) -> bool,
    min: usize,
    max: usize,
) -> Result<(), TextError> {
    let mut chars = 0;
    for (index, character) in text.chars().enumerate() {
        if forbidden(character) {
            return Err(TextError::Forbidden { character, index });
        }
        chars = index + 1;
    }
    if chars < min {
        // Every minimum of this module is 1.
        return Err(TextError::Empty);
    }
    if chars > max {
        return Err(TextError::TooLong { chars, max });
    }
    Ok(())
}

/// The common rule: NFC, trimmed, no forbidden character, `min` to `max`
/// characters.
fn name_like(input: &str, min: usize, max: usize) -> Result<Cow<'_, str>, TextError> {
    let text = normalized(input);
    checked(&text, is_forbidden_in_names, min, max)?;
    Ok(text)
}

/// A display name: 1 to 32 characters.
///
/// # Errors
///
/// A [`TextError`] when the name is empty, too long or holds a forbidden
/// character.
pub fn display_name(input: &str) -> Result<Cow<'_, str>, TextError> {
    name_like(input, MIN_DISPLAY_NAME_CHARS, MAX_DISPLAY_NAME_CHARS)
}

/// A nickname, as `SetNickname` carries it: `None` for a text that is
/// empty after normalisation, which restores the default display name;
/// otherwise the rule of a display name.
///
/// # Errors
///
/// A [`TextError`] when the nickname is too long or holds a forbidden
/// character.
pub fn nickname(input: &str) -> Result<Option<Cow<'_, str>>, TextError> {
    let text = name_like(input, 0, MAX_DISPLAY_NAME_CHARS)?;
    Ok(if text.is_empty() { None } else { Some(text) })
}

/// The name of a channel or a category: 1 to 64 characters.
///
/// # Errors
///
/// A [`TextError`] when the name is empty, too long or holds a forbidden
/// character.
pub fn channel_name(input: &str) -> Result<Cow<'_, str>, TextError> {
    name_like(input, MIN_NAME_CHARS, MAX_NAME_CHARS)
}

/// The name of a role: 1 to 64 characters.
///
/// # Errors
///
/// As [`channel_name`].
pub fn role_name(input: &str) -> Result<Cow<'_, str>, TextError> {
    name_like(input, MIN_NAME_CHARS, MAX_NAME_CHARS)
}

/// The name of a server: 1 to 64 characters.
///
/// # Errors
///
/// As [`channel_name`].
pub fn server_name(input: &str) -> Result<Cow<'_, str>, TextError> {
    name_like(input, MIN_NAME_CHARS, MAX_NAME_CHARS)
}

/// The topic of a channel: at most 1024 characters on one line; it may be
/// empty.
///
/// # Errors
///
/// A [`TextError`] when the topic is too long or holds a forbidden
/// character, a line break for example.
pub fn topic(input: &str) -> Result<Cow<'_, str>, TextError> {
    name_like(input, 0, MAX_TOPIC_CHARS)
}

/// The normal form of a description: NFC, trimmed, and every line break
/// U+000A. What [`description`] checks and counts, for a text it may refuse.
pub fn normal_description(input: &str) -> Cow<'_, str> {
    if input.contains('\r') {
        let broken = input.replace("\r\n", "\n").replace('\r', "\n");
        Cow::Owned(normalized(&broken).into_owned())
    } else {
        normalized(input)
    }
}

/// The description of a server: at most 1024 characters on at most 32
/// lines; it may be empty. A line ends with U+000A, which counts as a
/// character. A carriage return with or without a line feed after it
/// becomes one; every other forbidden character stays forbidden.
///
/// # Errors
///
/// A [`TextError`] when the description is too long, has too many lines or
/// holds a forbidden character.
pub fn description(input: &str) -> Result<Cow<'_, str>, TextError> {
    let text = normal_description(input);
    let forbidden = |character: char| character != '\n' && is_forbidden_in_names(character);
    checked(&text, forbidden, 0, MAX_DESCRIPTION_CHARS)?;
    let lines = text.split('\n').count();
    if lines > MAX_DESCRIPTION_LINES {
        return Err(TextError::TooManyLines {
            lines,
            max: MAX_DESCRIPTION_LINES,
        });
    }
    Ok(text)
}

/// The reason of an administrative request, `ClientFrame.reason`: at most
/// 512 characters on one line; it may be empty.
///
/// # Errors
///
/// As [`topic`].
pub fn reason(input: &str) -> Result<Cow<'_, str>, TextError> {
    name_like(input, 0, MAX_REASON_CHARS)
}

/// The label of a join code or of an account key: at most 64 characters;
/// it may be empty.
///
/// # Errors
///
/// As [`topic`].
pub fn label(input: &str) -> Result<Cow<'_, str>, TextError> {
    name_like(input, 0, MAX_LABEL_CHARS)
}

/// The text of `SearchMessages.query`, and of `ListMembers.query` when it
/// is not empty: 1 to 256 characters.
///
/// # Errors
///
/// A [`TextError`] when the query is empty, too long or holds a forbidden
/// character.
pub fn search_query(input: &str) -> Result<Cow<'_, str>, TextError> {
    name_like(input, 1, MAX_SEARCH_QUERY_CHARS)
}

/// The file name of an attachment, cleaned: the path separators `/` and
/// `\` and every forbidden character are removed, then the name is put
/// into NFC and trimmed. What is left has 1 to 255 characters.
///
/// The name is metadata. Neither side ever builds a path from it; cleaning
/// it only keeps it from looking like one.
///
/// # Errors
///
/// [`TextError::Empty`] when nothing is left, [`TextError::TooLong`] when
/// too much is.
pub fn file_name(input: &str) -> Result<Cow<'_, str>, TextError> {
    let dirty =
        |character: char| matches!(character, '/' | '\\') || is_forbidden_in_names(character);
    let text = if is_nfc(input) && !input.contains(dirty) {
        Cow::Borrowed(input.trim())
    } else {
        // Removing first: what stood on both sides of a removed character
        // may compose. Normalisation brings no separator and no forbidden
        // character back, but the second filter costs nothing and makes
        // that a fact of this function instead of one about Unicode.
        let cleaned: String = input
            .chars()
            .filter(|character| !dirty(*character))
            .nfc()
            .filter(|character| !dirty(*character))
            .collect();
        Cow::Owned(cleaned.trim().to_owned())
    };
    checked(&text, is_forbidden_in_names, 1, MAX_FILE_NAME_CHARS)?;
    Ok(text)
}

/// The longest message a server with the setting `max_message_chars`
/// accepts, in characters: 0 reads as the default of 4000, and a value
/// above the ceiling of 8000 as the ceiling.
#[must_use]
pub const fn max_message_chars(setting: u32) -> u32 {
    if setting == 0 {
        DEFAULT_MAX_MESSAGE_CHARS
    } else if setting > MAX_MESSAGE_CHARS_CEILING {
        MAX_MESSAGE_CHARS_CEILING
    } else {
        setting
    }
}

/// Checks the text of a message. It is kept as sent: not normalised and
/// not trimmed. `max_chars` is the server's limit, [`max_message_chars`]
/// of its setting, and `attachments` the number of files the message has.
///
/// # Errors
///
/// [`TextError::Forbidden`] for U+0000, [`TextError::TooLong`] for a text
/// over the limit, and [`TextError::Empty`] for a message that has neither
/// an attachment nor text that is more than white space.
pub fn message(text: &str, max_chars: u32, attachments: usize) -> Result<(), TextError> {
    let max = usize::try_from(max_chars).unwrap_or(usize::MAX);
    let mut chars = 0;
    let mut blank = true;
    for (index, character) in text.chars().enumerate() {
        if character == '\0' {
            return Err(TextError::Forbidden { character, index });
        }
        blank &= character.is_whitespace();
        chars = index + 1;
    }
    if chars > max {
        return Err(TextError::TooLong { chars, max });
    }
    if blank && attachments == 0 {
        return Err(TextError::Empty);
    }
    Ok(())
}

/// The zero-width joiner, which holds the parts of an emoji together.
const ZERO_WIDTH_JOINER: char = '\u{200D}';
/// The variation selector that asks for the emoji form of a character.
const EMOJI_PRESENTATION: char = '\u{FE0F}';
/// The combining keycap that turns a digit, `#` or `*` into an emoji.
const COMBINING_KEYCAP: char = '\u{20E3}';

/// Letters that are emoji all the same: the information source, the circled
/// M and the squared A, B, O and P.
const LETTER_EMOJI: [char; 6] = [
    '\u{2139}',
    '\u{24C2}',
    '\u{1F170}',
    '\u{1F171}',
    '\u{1F17E}',
    '\u{1F17F}',
];

/// Checks the emoji of a reaction: 1 to 32 bytes that have the shape of an
/// emoji sequence. No letters or digits of any script, no white space, and
/// none of the forbidden characters except the two that emoji sequences
/// are built with, the zero-width joiner and the tag characters. A digit,
/// `#` or `*` is allowed as the base of a keycap.
///
/// Whether a font draws the sequence is for the client to find out. The
/// rule only keeps reactions from carrying text.
///
/// # Errors
///
/// [`TextError::Empty`], [`TextError::TooLong`] (counted in bytes) or
/// [`TextError::NotAnEmoji`].
pub fn reaction_emoji(text: &str) -> Result<(), TextError> {
    if text.is_empty() {
        return Err(TextError::Empty);
    }
    if text.len() > MAX_REACTION_EMOJI_LEN {
        return Err(TextError::TooLong {
            chars: text.len(),
            max: MAX_REACTION_EMOJI_LEN,
        });
    }
    let mut chars = text.chars().peekable();
    let mut visible = false;
    while let Some(character) = chars.next() {
        match character {
            '0'..='9' | '#' | '*' => {
                if chars.peek() == Some(&EMOJI_PRESENTATION) {
                    chars.next();
                }
                if chars.next() != Some(COMBINING_KEYCAP) {
                    return Err(TextError::NotAnEmoji);
                }
                visible = true;
            }
            // The copyright and registered signs are the only emoji below
            // U+2000.
            '\u{A9}' | '\u{AE}' => visible = true,
            ZERO_WIDTH_JOINER | EMOJI_PRESENTATION | '\u{E0020}'..='\u{E007F}' => {}
            _ if u32::from(character) < 0x2000 => return Err(TextError::NotAnEmoji),
            _ if LETTER_EMOJI.contains(&character) => visible = true,
            _ if character.is_whitespace()
                || character.is_alphabetic()
                || character.is_numeric()
                || is_forbidden_in_names(character) =>
            {
                return Err(TextError::NotAnEmoji);
            }
            _ => visible = true,
        }
    }
    if visible {
        Ok(())
    } else {
        Err(TextError::NotAnEmoji)
    }
}

/// Checks a media type: `type/subtype`, each part made of ASCII letters,
/// digits and the characters `!#$&-^_.+`, at most 127 bytes together, with
/// no parameters.
///
/// # Errors
///
/// [`TextError::TooLong`] (counted in bytes) or
/// [`TextError::NotAMediaType`].
pub fn media_type(text: &str) -> Result<(), TextError> {
    if text.len() > MAX_MEDIA_TYPE_LEN {
        return Err(TextError::TooLong {
            chars: text.len(),
            max: MAX_MEDIA_TYPE_LEN,
        });
    }
    let part = |part: &str| {
        !part.is_empty()
            && part
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || b"!#$&-^_.+".contains(&byte))
    };
    match text.split_once('/') {
        Some((kind, subtype)) if part(kind) && part(subtype) => Ok(()),
        _ => Err(TextError::NotAMediaType),
    }
}
