//! What this client alone says, in its window and in the sheets over it, from the messages in
//! `l10n/<language>/ios.ftl`: how they work is in
//! `docs/architecture/16-translation.md`. What iOS says for it, when it asks
//! for a permission, is in `ios-permissions.ftl` beside it: `bundle.sh` puts
//! that into the bundle.

use crate::question::Source;

/// A function per message.
pub(crate) mod msg {
    include!(concat!(env!("OUT_DIR"), "/messages.rs"));
}

/// All that a client which could not start says.
#[must_use]
pub fn start_failed() -> &'static str {
    msg::start_failed()
}

/// Where the photos and files are that the user chooses from: a button.
#[must_use]
pub fn source(source: Source) -> &'static str {
    match source {
        Source::Library => msg::files_library(),
        Source::Files => msg::files_app(),
    }
}

/// The button beside those, with which they choose nothing.
#[must_use]
pub fn no_source() -> &'static str {
    msg::files_cancel()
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
