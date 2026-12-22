//! The texts the client shows outside of its window, from the messages in
//! `l10n/<language>/desktop.ftl`: how they work is in
//! `docs/rust-rewrite/16-translation.md`. The texts of the window are in
//! `parties_ui::l10n`, and which language is in use is one choice for both
//! (`parties_l10n::language`).

/// A function per message.
// A system without a tray or the file dialogs has no use for their texts.
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) mod msg {
    include!(concat!(env!("OUT_DIR"), "/messages.rs"));
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The window and the shell name a language by its place in the list,
    /// so the two lists have to be one.
    #[test]
    fn the_shell_has_the_languages_of_the_window() {
        let window = parties_ui::l10n::languages();
        let shell = msg::TEXTS.languages();
        assert_eq!(shell, window);
        for language in shell {
            assert_eq!(msg::TEXTS.tag(language), parties_ui::l10n::tag(language));
        }
    }
}
