//! What this client alone says in its window, from the messages in
//! `l10n/<language>/ios.ftl`: how they work is in
//! `docs/architecture/16-translation.md`. What iOS says for it, when it asks
//! for a permission, is in `ios-permissions.ftl` beside it: `bundle.sh` puts
//! that into the bundle.

/// A function per message.
mod msg {
    include!(concat!(env!("OUT_DIR"), "/messages.rs"));
}

/// All that a client which could not start says.
#[must_use]
pub fn start_failed() -> &'static str {
    msg::start_failed()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The window and these texts name a language by its place in the list,
    /// so the two lists have to be one.
    #[test]
    fn the_words_of_this_client_have_the_languages_of_the_window() {
        let window = parties_ui::l10n::languages();
        let own = msg::TEXTS.languages();
        assert_eq!(own, window);
        for language in own {
            assert_eq!(msg::TEXTS.tag(language), parties_ui::l10n::tag(language));
        }
    }
}
