//! The clipboard of the phone, for texts.
//!
//! Android shows the user that an application read the clipboard, so it is
//! read when they paste and at no other time
//! ([`Clipboard::read`]). What is on it may come from any application and is
//! never logged.

use parties_ui::window::Clipboard;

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

/// The clipboard of the phone as the window uses it.
pub struct Texts<T>(pub T);

impl<T: ClipboardOfPhone> Clipboard for Texts<T> {
    fn write(&self, text: &str) -> bool {
        self.0.put(text)
    }

    fn read(&self) -> Option<String> {
        let mut text = self.0.take(MAX_PASTED_CHARS)?;
        if let Some((end, _)) = text.char_indices().nth(MAX_PASTED_CHARS) {
            text.truncate(end);
        }
        (!text.is_empty()).then_some(text)
    }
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
        Texts(Holds(Some(text.to_owned()))).read()
    }

    #[test]
    fn a_text_is_pasted_as_it_is() {
        for text in ["parties://x", "two\nlines", "\u{1f600}\0"] {
            assert_eq!(pasted(text).as_deref(), Some(text));
        }
        assert_eq!(pasted(""), None);
        assert_eq!(Texts(Holds(None)).read(), None);
    }

    #[test]
    fn a_text_without_end_is_cut_between_two_characters() {
        let whole = "\u{1f600}".repeat(MAX_PASTED_CHARS);
        assert_eq!(pasted(&whole).as_ref(), Some(&whole));
        assert_eq!(pasted(&format!("{whole}\u{1f600}x")), Some(whole));
    }
}
