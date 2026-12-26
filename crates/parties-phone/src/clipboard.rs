//! The clipboard of the phone, for texts.
//!
//! A system may show the user that an application read the clipboard, as
//! Android does, so it is read when they paste and at no other time
//! ([`read`]). What is on it may come from any application and is never
//! logged.

/// The most characters of a paste. No field takes nearly as many; what is
/// longer is cut.
pub const MAX_PASTED_CHARS: usize = 32_768;

/// The clipboard as the system has it.
pub trait ClipboardOfPhone: Send + Sync {
    /// Puts `text` on it: whether it is there now.
    fn put(&self, text: &str) -> bool;

    /// The text on it, or no less than the first `most` characters of it.
    fn take(&self, most: usize) -> Option<String>;
}

/// The text on `clipboard` that the user pastes, if there is one.
pub fn read(clipboard: &impl ClipboardOfPhone) -> Option<String> {
    let mut text = clipboard.take(MAX_PASTED_CHARS)?;
    if let Some((end, _)) = text.char_indices().nth(MAX_PASTED_CHARS) {
        text.truncate(end);
    }
    (!text.is_empty()).then_some(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Holds(Option<String>);

    impl ClipboardOfPhone for Holds {
        fn put(&self, _text: &str) -> bool {
            true
        }

        fn take(&self, _most: usize) -> Option<String> {
            self.0.clone()
        }
    }

    fn pasted(text: &str) -> Option<String> {
        read(&Holds(Some(text.to_owned())))
    }

    #[test]
    fn a_text_is_pasted_as_it_is() {
        for text in ["parties://x", "two\nlines", "\u{1f600}\0"] {
            assert_eq!(pasted(text).as_deref(), Some(text));
        }
        assert_eq!(pasted(""), None);
        assert_eq!(read(&Holds(None)), None);
    }

    #[test]
    fn a_text_without_end_is_cut_between_two_characters() {
        let whole = "\u{1f600}".repeat(MAX_PASTED_CHARS);
        assert_eq!(pasted(&whole).as_ref(), Some(&whole));
        assert_eq!(pasted(&format!("{whole}\u{1f600}x")), Some(whole));
    }
}
