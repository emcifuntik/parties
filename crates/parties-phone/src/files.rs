//! What the window asks of the files of a phone, and who answers it.
//!
//! How the user chooses a file and where one is saved is a matter of the
//! system, so the application answers ([`FileService`]). What came of it, where
//! nothing shows it, is a word to the user ([`Words`]).

use std::path::PathBuf;

use parties_ui::live::FileRequest;
use tokio::sync::mpsc;

use crate::l10n::msg;

/// How many words wait to be shown.
pub const MAX_WORDS: usize = 8;

/// A short notice in the window.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Word {
    /// It says what could not be done.
    pub failed: bool,
    pub text: String,
}

/// The way of a [`Word`] into the window.
#[derive(Clone, Debug)]
pub struct Words(mpsc::Sender<Word>);

impl Words {
    /// The way, and its end at the window.
    #[must_use]
    pub fn channel() -> (Self, mpsc::Receiver<Word>) {
        let (says, words) = mpsc::channel(MAX_WORDS);
        (Self(says), words)
    }

    /// Shows `text`. Never waits.
    pub fn say(&self, failed: bool, text: String) {
        // Full, the user has more to read already than anybody does.
        let _ = self.0.try_send(Word { failed, text });
    }
}

/// What the user is asked to choose.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Wanted {
    /// Files, photos and videos: at most so many.
    Files { most: usize },
    /// One picture.
    Picture,
}

impl Wanted {
    /// How many of them.
    #[must_use]
    pub fn most(self) -> usize {
        match self {
            Self::Files { most } => most,
            Self::Picture => 1,
        }
    }
}

/// The word about `count` files that the user chose and that could not be read.
#[must_use]
pub fn files_unread(count: usize) -> String {
    msg::files_unread(count)
}

/// The word about a file of a message for which the phone has no place.
#[must_use]
pub fn file_not_saved() -> &'static str {
    msg::files_not_saved()
}

/// The files of the phone, as the feed of the window asks for them.
pub trait FileService: Send + Sync {
    /// The paths for `request`; none when there is nothing to do. What there is
    /// to say goes to `words`. On a thread that may block, until the user has
    /// chosen or [`Self::end`] is called.
    ///
    /// `chosen` is called when the user has chosen and the files are still to be
    /// fetched or copied: [`Choices::ask`](crate::choices::Choices::ask) knows
    /// when that is.
    fn paths(&self, request: &FileRequest, words: &Words, chosen: &dyn Fn()) -> Vec<PathBuf>;

    /// The client ends, and waits for the threads that ask: whoever waits in
    /// [`Self::paths`] gets nothing, and so does whoever asks from now on.
    fn end(&self);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_word_never_waits_and_only_so_many_are_kept() {
        let (says, mut words) = Words::channel();
        for number in 0..MAX_WORDS + 3 {
            says.say(false, number.to_string());
        }
        let kept: Vec<_> = core::iter::from_fn(|| words.try_recv().ok()).collect();
        assert_eq!(kept.len(), MAX_WORDS);
        assert_eq!(kept[0].text, "0", "the first ones are shown");
    }
}
