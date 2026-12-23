//! The bounds the store puts on names.
//!
//! The full rules for names (`docs/architecture/04-connection-security.md`
//! section 7: NFC, trimmed, a length in characters, no control,
//! bidirectional-override or invisible formatting characters) are applied
//! where a name crosses the network. The store only keeps names, so it
//! checks the part that needs no Unicode tables: a name that passes the full
//! rules always passes here.

use crate::error::{StoreError, TextProblem};

/// A character no stored name contains: a control character, a
/// bidirectional embedding, override or isolate, or an invisible mark that
/// carries no meaning inside a name.
fn is_forbidden(character: char) -> bool {
    character.is_control()
        || matches!(
            character,
            '\u{061C}'                  // Arabic letter mark
            | '\u{200B}'                // zero width space
            | '\u{200E}' | '\u{200F}'   // left-to-right and right-to-left marks
            | '\u{202A}'..='\u{202E}'   // embeddings and overrides
            | '\u{2060}'                // word joiner
            | '\u{2066}'..='\u{2069}'   // isolates
            | '\u{FEFF}' // byte order mark
        )
}

/// Checks a name before it is stored.
pub(crate) fn check_name(
    field: &'static str,
    text: &str,
    max_chars: usize,
) -> Result<(), StoreError> {
    let problem = if text.trim().is_empty() {
        TextProblem::Empty
    } else if text.chars().count() > max_chars {
        TextProblem::TooLong { max_chars }
    } else if text.chars().any(is_forbidden) {
        TextProblem::Character
    } else {
        return Ok(());
    };
    Err(StoreError::Text { field, problem })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_is_checked_for_length_and_characters() {
        assert!(check_name("name", "Night Shift", 64).is_ok());
        assert!(check_name("name", &"x".repeat(64), 64).is_ok());
        // The bound counts characters, not bytes.
        assert!(check_name("name", &"\u{444}".repeat(64), 64).is_ok());

        let problem = |text: &str| match check_name("name", text, 64) {
            Err(StoreError::Text { field, problem }) => {
                assert_eq!(field, "name");
                problem
            }
            other => panic!("{text:?}: {other:?}"),
        };
        assert_eq!(problem(""), TextProblem::Empty);
        assert_eq!(problem(" \t "), TextProblem::Empty);
        assert_eq!(
            problem(&"x".repeat(65)),
            TextProblem::TooLong { max_chars: 64 }
        );
        assert_eq!(problem("a\nb"), TextProblem::Character);
        assert_eq!(problem("a\0b"), TextProblem::Character);
        assert_eq!(problem("abc\u{202E}txt.exe"), TextProblem::Character);
        assert_eq!(problem("a\u{2067}b"), TextProblem::Character);
    }
}
