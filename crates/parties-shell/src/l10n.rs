//! The texts every client shows outside of its window, from the messages in
//! `l10n/<language>/shell.ftl`: how they work is in
//! `docs/architecture/16-translation.md`. Which language is in use is one
//! choice for these, for the window's and for those of one system alone
//! (`parties_l10n::language`).

/// A function per message.
pub(crate) mod msg {
    include!(concat!(env!("OUT_DIR"), "/messages.rs"));
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The window and the notifications name a language by its place in the
    /// list, so the two lists have to be one.
    #[test]
    fn the_notifications_have_the_languages_of_the_window() {
        let window = parties_ui::l10n::languages();
        let outside = msg::TEXTS.languages();
        assert_eq!(outside, window);
        for language in outside {
            assert_eq!(msg::TEXTS.tag(language), parties_ui::l10n::tag(language));
        }
    }
}
