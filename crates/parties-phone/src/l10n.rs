//! The texts a client for a phone shows outside of its window, and what it says
//! of files, from the messages in `l10n/<language>/phone.ftl`: how they work is in
//! `docs/architecture/16-translation.md`. The texts of the window are in
//! `parties_ui::l10n`, and which language is in use is one choice for both
//! (`parties_l10n::language`).

/// A function per message.
pub(crate) mod msg {
    include!(concat!(env!("OUT_DIR"), "/messages.rs"));
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The window and the notification name a language by its place in the
    /// list, so the two lists have to be one.
    #[test]
    fn the_notification_has_the_languages_of_the_window() {
        let window = parties_ui::l10n::languages();
        let outside = msg::TEXTS.languages();
        assert_eq!(outside, window);
        for language in outside {
            assert_eq!(msg::TEXTS.tag(language), parties_ui::l10n::tag(language));
        }
    }
}
