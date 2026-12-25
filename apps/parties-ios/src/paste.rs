//! A text of the clipboard as the system hands it over: UTF-16, of any
//! length, from any application.

/// How many units of UTF-16 are read for no less than `characters` of them:
/// none takes more than two.
#[must_use]
pub const fn most_units(characters: usize) -> usize {
    characters.saturating_mul(2)
}

/// The text of `units`. What is no text in them, like half a character at the
/// end, becomes the sign for that.
#[must_use]
pub fn text(units: &[u16]) -> String {
    String::from_utf16_lossy(units)
}

#[cfg(test)]
mod tests {
    use parties_phone::clipboard::{self, ClipboardOfPhone, MAX_PASTED_CHARS};

    use super::*;

    /// The clipboard as `ios::pasteboard` reads it.
    struct Units(Vec<u16>);

    impl ClipboardOfPhone for Units {
        fn put(&self, _text: &str) -> bool {
            false
        }

        fn take(&self, most: usize) -> Option<String> {
            Some(text(&self.0[..self.0.len().min(most_units(most))]))
        }
    }

    fn pasted(held: &str) -> String {
        let units = held.encode_utf16().collect();
        clipboard::read(&Units(units)).expect("there is a text")
    }

    #[test]
    fn a_text_comes_as_it_was_copied() {
        for held in ["parties://x", "two\nlines", "\u{1f600}\0"] {
            assert_eq!(pasted(held), held);
        }
    }

    /// The cut of the system may go through a character, and that half is
    /// behind the end of what is pasted.
    #[test]
    fn a_text_without_end_is_whole_up_to_its_last_character() {
        let whole = format!("x{}", "\u{1f600}".repeat(MAX_PASTED_CHARS));
        let end: String = whole.chars().take(MAX_PASTED_CHARS).collect();
        assert_eq!(pasted(&whole), end);
    }

    #[test]
    fn what_is_no_text_is_no_panic() {
        assert_eq!(text(&[0xD83D]), "\u{fffd}");
    }
}
