//! The bounds the store puts on names.
//!
//! The full rules for names (`docs/rust-rewrite/04-connection-security.md`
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

/// Makes a name of text from a 1.x database, which was never validated: the
/// characters that are not allowed are dropped, the ends are trimmed and the
/// rest is cut to `max_chars`. `None` when nothing is left.
pub(crate) fn clean_name(text: &str, max_chars: usize) -> Option<String> {
    let kept: String = text
        .chars()
        .filter(|character| !is_forbidden(*character))
        .collect();
    let cut: String = kept.trim().chars().take(max_chars).collect();
    let cleaned = cut.trim_end();
    (!cleaned.is_empty()).then(|| cleaned.to_owned())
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

    #[test]
    fn a_name_from_a_1_x_database_is_cleaned() {
        assert_eq!(
            clean_name("  Night Shift \n", 64).as_deref(),
            Some("Night Shift")
        );
        assert_eq!(clean_name("a\u{202E}b\0c", 64).as_deref(), Some("abc"));
        assert_eq!(clean_name("abcdef", 3).as_deref(), Some("abc"));
        // Cutting does not leave a space at the end.
        assert_eq!(clean_name("ab cdef", 3).as_deref(), Some("ab"));
        assert_eq!(clean_name(" \u{200B}\t", 64), None);
        assert_eq!(clean_name("", 64), None);
        // What is cleaned passes the check.
        let cleaned = clean_name(&"\u{1F600} \u{7}".repeat(100), 32).unwrap();
        assert!(check_name("name", &cleaned, 32).is_ok());
    }
}
