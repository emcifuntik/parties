//! A question the system puts on the screen and answers later, on another
//! thread: which files the user chooses.
//!
//! Who asks waits, on a thread that may block. It always gets an answer: when
//! the user chose, when they went back without a choice, when the system has
//! nothing to ask with, and when the client ends before any of it.

use std::sync::{Condvar, Mutex, MutexGuard, PoisonError};

/// What the user chose: the addresses of the files, none if they chose none,
/// or what an application makes of a choice instead; `None` when the system
/// could not ask them.
pub type Answer<T = Vec<String>> = Option<T>;

/// The question on the screen.
#[derive(Debug)]
struct Open<T> {
    number: i32,
    answer: Option<Answer<T>>,
}

#[derive(Debug)]
struct State<T> {
    open: Option<Open<T>>,
    /// The number of the last question. An answer names its own, so one that
    /// belongs to another run of the client answers nothing here.
    last: i32,
    ended: bool,
}

/// The questions of one run of the client: one at a time. The default of `T`
/// is a choice of nothing.
#[derive(Debug)]
pub struct Choices<T = Vec<String>> {
    state: Mutex<State<T>>,
    changed: Condvar,
}

impl<T> Default for Choices<T> {
    fn default() -> Self {
        Self {
            state: Mutex::new(State {
                open: None,
                last: 0,
                ended: false,
            }),
            changed: Condvar::new(),
        }
    }
}

impl<T: Default> Choices<T> {
    fn state(&self) -> MutexGuard<'_, State<T>> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Puts a question on the screen with `ask`, which is given its number and
    /// says whether it could, and waits for the answer. While another question
    /// is open nothing is asked, and nothing chosen: the user has that one in
    /// front of them.
    pub fn ask(&self, ask: impl FnOnce(i32) -> bool) -> Answer<T> {
        let number = {
            let mut state = self.state();
            if state.open.is_some() || state.ended {
                return Some(T::default());
            }
            state.last = state.last.wrapping_add(1);
            state.open = Some(Open {
                number: state.last,
                answer: None,
            });
            state.last
        };
        let asked = ask(number);
        let mut state = self.state();
        while asked && !state.ended && is_open(&state) {
            state = self
                .changed
                .wait(state)
                .unwrap_or_else(PoisonError::into_inner);
        }
        let open = state.open.take();
        if asked {
            // The end of the client is no choice.
            open.and_then(|open| open.answer)
                .unwrap_or(Some(T::default()))
        } else {
            None
        }
    }

    /// The system answers the question `number`.
    pub fn answer(&self, number: i32, answer: Answer<T>) {
        if let Some(open) = &mut self.state().open
            && open.number == number
            && open.answer.is_none()
        {
            open.answer = Some(answer);
            self.changed.notify_all();
        }
    }

    /// The client ends: whoever waits gets nothing, and so does whoever asks
    /// from now on.
    pub fn end(&self) {
        self.state().ended = true;
        self.changed.notify_all();
    }

    /// Whether the client ends.
    #[must_use]
    pub fn has_ended(&self) -> bool {
        self.state().ended
    }
}

fn is_open<T>(state: &State<T>) -> bool {
    (state.open.as_ref()).is_some_and(|open| open.answer.is_none())
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, mpsc};
    use std::thread::{self, JoinHandle};

    use super::*;

    /// Asks on a thread of its own: the number of the question, once it is on
    /// the screen, and what comes of it.
    fn asked(choices: &Arc<Choices>) -> (i32, JoinHandle<Answer>) {
        let choices = Arc::clone(choices);
        let (on_the_screen, seen) = mpsc::channel();
        let asks = thread::spawn(move || {
            choices.ask(|number| {
                on_the_screen.send(number).expect("the test waits");
                true
            })
        });
        (seen.recv().expect("it is asked"), asks)
    }

    fn chose(address: &str) -> Answer {
        Some(vec![address.to_owned()])
    }

    #[test]
    fn who_asked_gets_the_answer_to_their_own_question() {
        let choices = Arc::new(Choices::default());
        let (first, asks) = asked(&choices);
        choices.answer(first.wrapping_sub(1), chose("before"));
        choices.answer(first, chose("content://1"));
        choices.answer(first, chose("too late"));
        assert_eq!(asks.join().expect("no panic"), chose("content://1"));

        // The user went back without a choice.
        let (second, asks) = asked(&choices);
        assert_ne!(second, first);
        choices.answer(first, chose("the first again"));
        choices.answer(second, Some(Vec::new()));
        assert_eq!(asks.join().expect("no panic"), Some(Vec::new()));
    }

    #[test]
    fn an_answer_that_comes_before_the_wait_is_kept() {
        let choices = Choices::default();
        let answer = choices.ask(|number| {
            choices.answer(number, chose("content://1"));
            true
        });
        assert_eq!(answer, chose("content://1"));
    }

    #[test]
    fn a_second_question_is_not_asked_while_one_is_open() {
        let choices = Arc::new(Choices::default());
        let (number, asks) = asked(&choices);
        let second = choices.ask(|_| panic!("there is one on the screen"));
        assert_eq!(second, Some(Vec::new()));
        // The first is not disturbed by it.
        choices.answer(number, chose("content://1"));
        assert_eq!(asks.join().expect("no panic"), chose("content://1"));
    }

    #[test]
    fn a_question_that_could_not_be_asked_is_told_from_no_choice() {
        let choices: Choices = Choices::default();
        assert_eq!(choices.ask(|_| false), None);
        // The system finds that out later.
        let answer = choices.ask(|number| {
            choices.answer(number, None);
            true
        });
        assert_eq!(answer, None);
    }

    #[test]
    fn the_end_answers_who_waits_and_who_asks_later() {
        let choices = Arc::new(Choices::default());
        let (_, asks) = asked(&choices);
        choices.end();
        assert_eq!(asks.join().expect("no panic"), Some(Vec::new()));
        assert!(choices.has_ended());
        let later = choices.ask(|_| panic!("there is no activity"));
        assert_eq!(later, Some(Vec::new()));
    }
}
