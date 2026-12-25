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
    /// The user has chosen, and what they chose is still on its way.
    is_chosen: bool,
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

impl<T: Default + PartialEq> Choices<T> {
    fn state(&self) -> MutexGuard<'_, State<T>> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Puts a question on the screen with `ask`, which is given its number and
    /// says whether it could, and waits for the answer. While another question
    /// is open nothing is asked, and nothing chosen: the user has that one in
    /// front of them.
    ///
    /// `chosen` is called once, on this thread, as soon as the user is known to
    /// have chosen something: with the answer, or before it where the system says
    /// so ([`Self::choice_is_made`]). A choice of nothing is none.
    pub fn ask(&self, ask: impl FnOnce(i32) -> bool, chosen: &dyn Fn()) -> Answer<T> {
        let number = {
            let mut state = self.state();
            if state.open.is_some() || state.ended {
                return Some(T::default());
            }
            state.last = state.last.wrapping_add(1);
            state.open = Some(Open {
                number: state.last,
                is_chosen: false,
                answer: None,
            });
            state.last
        };
        let asked = ask(number);
        let mut is_said = false;
        let mut state = self.state();
        while asked && !state.ended && is_open(&state) {
            if !is_said && is_chosen(&state) {
                // What it does may take a while, and an answer must not wait.
                drop(state);
                chosen();
                is_said = true;
                state = self.state();
                continue;
            }
            state = self
                .changed
                .wait(state)
                .unwrap_or_else(PoisonError::into_inner);
        }
        let open = state.open.take();
        drop(state);
        if !asked {
            return None;
        }
        // The end of the client is no choice.
        let answer = open
            .and_then(|open| open.answer)
            .unwrap_or(Some(T::default()));
        if !is_said && answer.as_ref().is_some_and(|it| *it != T::default()) {
            chosen();
        }
        answer
    }

    /// The user has chosen something for the question `number`, and the answer
    /// follows once that is here.
    pub fn choice_is_made(&self, number: i32) {
        if let Some(open) = &mut self.state().open
            && open.number == number
        {
            open.is_chosen = true;
            self.changed.notify_all();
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

fn is_chosen<T>(state: &State<T>) -> bool {
    state.open.as_ref().is_some_and(|open| open.is_chosen)
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::mpsc::{self, RecvError, RecvTimeoutError};
    use std::thread::{self, JoinHandle};
    use std::time::Duration;

    use super::*;

    /// Asks on a thread of its own: the number of the question, once it is on
    /// the screen, and what comes of it.
    fn asked(choices: &Arc<Choices>) -> (i32, JoinHandle<Answer>) {
        let (number, asks, _) = asked_and_told(choices);
        (number, asks)
    }

    /// The same, and each time that the user is said to have chosen.
    fn asked_and_told(choices: &Arc<Choices>) -> (i32, JoinHandle<Answer>, mpsc::Receiver<()>) {
        let choices = Arc::clone(choices);
        let (on_the_screen, seen) = mpsc::channel();
        let (tells, told) = mpsc::channel();
        let asks = thread::spawn(move || {
            let ask = |number| {
                on_the_screen.send(number).expect("the test waits");
                true
            };
            let chosen = || {
                // Not every test listens.
                let _ = tells.send(());
            };
            choices.ask(ask, &chosen)
        });
        (seen.recv().expect("it is asked"), asks, told)
    }

    fn nobody_chose() {
        panic!("nothing was chosen");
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
        let ask = |number| {
            choices.answer(number, chose("content://1"));
            true
        };
        let answer = choices.ask(ask, &|| {});
        assert_eq!(answer, chose("content://1"));
    }

    #[test]
    fn a_second_question_is_not_asked_while_one_is_open() {
        let choices = Arc::new(Choices::default());
        let (number, asks) = asked(&choices);
        let second = choices.ask(|_| panic!("there is one on the screen"), &nobody_chose);
        assert_eq!(second, Some(Vec::new()));
        // The first is not disturbed by it.
        choices.answer(number, chose("content://1"));
        assert_eq!(asks.join().expect("no panic"), chose("content://1"));
    }

    #[test]
    fn a_question_that_could_not_be_asked_is_told_from_no_choice() {
        let choices: Choices = Choices::default();
        assert_eq!(choices.ask(|_| false, &nobody_chose), None);
        // The system finds that out later.
        let ask = |number| {
            choices.answer(number, None);
            true
        };
        let answer = choices.ask(ask, &nobody_chose);
        assert_eq!(answer, None);
    }

    #[test]
    fn the_end_answers_who_waits_and_who_asks_later() {
        let choices = Arc::new(Choices::default());
        let (_, asks) = asked(&choices);
        choices.end();
        assert_eq!(asks.join().expect("no panic"), Some(Vec::new()));
        assert!(choices.has_ended());
        let later = choices.ask(|_| panic!("there is no activity"), &nobody_chose);
        assert_eq!(later, Some(Vec::new()));
    }

    #[test]
    fn a_choice_is_told_once_and_before_what_was_chosen_is_here() {
        let choices = Arc::new(Choices::default());
        let (number, asks, told) = asked_and_told(&choices);
        let nothing_yet = told.recv_timeout(Duration::from_millis(50));
        assert_eq!(nothing_yet, Err(RecvTimeoutError::Timeout), "it is open");
        choices.choice_is_made(number.wrapping_sub(1));
        let of_another = told.recv_timeout(Duration::from_millis(50));
        assert_eq!(of_another, Err(RecvTimeoutError::Timeout));
        choices.choice_is_made(number);
        // The answer is still to come.
        assert_eq!(told.recv_timeout(Duration::from_secs(10)), Ok(()));
        choices.choice_is_made(number);
        choices.answer(number, chose("content://1"));
        assert_eq!(asks.join().expect("no panic"), chose("content://1"));
        assert_eq!(told.recv(), Err(RecvError), "once is enough");
    }

    /// The system says it all at once, and what was chosen is copied then.
    #[test]
    fn an_answer_with_something_in_it_tells_of_the_choice_and_an_empty_one_does_not() {
        for (answer, times) in [(chose("content://1"), 1), (Some(Vec::new()), 0), (None, 0)] {
            let choices = Arc::new(Choices::default());
            let (number, asks, told) = asked_and_told(&choices);
            choices.answer(number, answer.clone());
            assert_eq!(asks.join().expect("no panic"), answer);
            assert_eq!(told.iter().count(), times, "{answer:?}");
        }
        let choices = Arc::new(Choices::default());
        let (_, asks, told) = asked_and_told(&choices);
        choices.end();
        asks.join().expect("no panic");
        assert_eq!(told.iter().count(), 0, "at the end");
    }
}
