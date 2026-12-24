//! The trust prompt the engine waits with, and what the user's answer does
//! to it.

use std::sync::{Arc, Mutex};

use parties_core::{Connect, TrustPrompt};

use super::{Shared, lock};
use crate::live::effect::Outcome;
use crate::view_model::ShellModel;

/// A prompt that waits for the user, with the words they were shown.
struct Asked<P> {
    words: String,
    prompt: P,
    /// The party of the list the connect was for; `None` for a connect of
    /// the join dialog.
    party: Option<u64>,
}

/// What an answer finds.
#[derive(Debug, PartialEq, Eq)]
enum Waiting<P> {
    /// The prompt it answers.
    This {
        prompt: P,
        party: Option<u64>,
    },
    /// A prompt about another key: it goes on waiting.
    Another,
    Nothing,
}

/// The one prompt that waits at a time.
pub(super) struct TrustSlot<P = Box<TrustPrompt>>(Mutex<Option<Asked<P>>>);

impl<P> Default for TrustSlot<P> {
    fn default() -> Self {
        Self(Mutex::new(None))
    }
}

impl<P> TrustSlot<P> {
    /// Keeps `prompt` for the user's answer. One that was still waiting is
    /// dropped, which rejects its key.
    pub(super) fn keep(&self, words: String, prompt: P, party: Option<u64>) {
        *lock(&self.0) = Some(Asked {
            words,
            prompt,
            party,
        });
    }

    /// Drops whatever waits.
    pub(super) fn clear(&self) {
        lock(&self.0).take();
    }

    /// Takes the prompt that waits when it is about the key with `words`.
    ///
    /// A prompt takes the place of another as soon as the engine has it,
    /// before any turn and long before the window draws the question: an
    /// answer to the question of before must not be given to it.
    fn answered(&self, words: &str) -> Waiting<P> {
        let mut slot = lock(&self.0);
        match slot.take_if(|asked| asked.words == words) {
            Some(Asked { prompt, party, .. }) => Waiting::This { prompt, party },
            None if slot.is_some() => Waiting::Another,
            None => Waiting::Nothing,
        }
    }
}

impl Shared {
    /// The user answered the question about the key with `words`.
    pub(super) async fn answer_trust(
        self: &Arc<Self>,
        model: &ShellModel,
        words: &str,
        accept: bool,
        remember: bool,
    ) -> Option<Outcome> {
        let (prompt, party) = match self.trust.answered(words) {
            Waiting::This { prompt, party } => (prompt, party),
            // Its question is on the way to the window.
            Waiting::Another => return None,
            Waiting::Nothing => return accept.then_some(Outcome::TrustTooLate),
        };
        if !accept {
            prompt.reject();
            return None;
        }
        let result = prompt.accept(remember).await.map(Connect::Connected);
        let result = self.connected(model, result, party).await;
        // A join code names its key: the engine asks about none for it, and
        // a question it might ask is turned down before the user sees it.
        party.map(|party| Outcome::Connect { party, result })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FIRST: &str = "amber vessel orbit lunar candle river";
    const SECOND: &str = "cobalt meadow signal harbor violet stone";

    #[test]
    fn an_answer_is_taken_only_by_the_prompt_about_its_key() {
        let slot = TrustSlot::default();
        assert_eq!(slot.answered(FIRST), Waiting::<u8>::Nothing);

        slot.keep(FIRST.to_owned(), 1, Some(7));
        // Another prompt took its place before the user pressed.
        slot.keep(SECOND.to_owned(), 2, Some(8));
        assert_eq!(slot.answered(FIRST), Waiting::Another);
        // It still waits, for the answer to its own question.
        let second = Waiting::This {
            prompt: 2,
            party: Some(8),
        };
        assert_eq!(slot.answered(SECOND), second);
        assert_eq!(slot.answered(SECOND), Waiting::Nothing);
    }
}
