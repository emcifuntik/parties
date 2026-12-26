//! When iOS is to ask the user whether the client may show notifications.
//!
//! With the first voice room, where they are of use, and never at the start.
//! The room is about to ask for the microphone by itself, and two questions at
//! once are one too many: this one waits until that one was answered. A user
//! who never opens their microphone is not asked either, until they do.
//!
//! iOS keeps the answer and asks nobody twice, so nothing is written down here.

/// The question, until it was asked.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct NoticeQuestion {
    in_a_room: bool,
    /// The user has allowed the microphone, or refused it, now or long ago.
    microphone_is_answered: bool,
    /// The application takes input. With a question of iOS over it, it does not.
    in_front: bool,
    was_asked: bool,
}

/// Each says whether iOS is to ask now, which is so once in a run.
impl NoticeQuestion {
    /// The user is in a voice room, and it was looked up whether they have
    /// answered for the microphone.
    #[must_use]
    pub fn room_entered(&mut self, microphone_is_answered: bool) -> bool {
        self.in_a_room = true;
        self.microphone_is_answered |= microphone_is_answered;
        self.asks()
    }

    /// They answered for the microphone, and the question is gone.
    #[must_use]
    pub fn microphone_answered(&mut self) -> bool {
        self.microphone_is_answered = true;
        self.asks()
    }

    /// The application came to the front.
    #[must_use]
    pub fn came_to_the_front(&mut self) -> bool {
        self.in_front = true;
        self.asks()
    }

    /// The user is in no voice room any more.
    pub fn room_left(&mut self) {
        self.in_a_room = false;
    }

    /// The application takes no input any more.
    pub fn left_the_front(&mut self) {
        self.in_front = false;
    }

    fn asks(&mut self) -> bool {
        let now = self.in_a_room && self.microphone_is_answered && self.in_front;
        now && !core::mem::replace(&mut self.was_asked, true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An application in front of its user.
    fn started() -> NoticeQuestion {
        let mut question = NoticeQuestion::default();
        assert!(!question.came_to_the_front(), "never at the start");
        question
    }

    #[test]
    fn the_first_room_asks_once_the_microphone_is_answered() {
        // The answer comes before iOS gives the input back, or after it.
        for answer_first in [true, false] {
            let mut question = started();
            assert!(!question.room_entered(false));
            // The question for the microphone lies over the application. What the
            // room says of itself meanwhile changes nothing.
            question.left_the_front();
            assert!(!question.room_entered(false));
            let asked = if answer_first {
                [question.microphone_answered(), question.came_to_the_front()]
            } else {
                [question.came_to_the_front(), question.microphone_answered()]
            };
            assert_eq!(asked, [false, true], "{answer_first}");
        }
    }

    #[test]
    fn a_microphone_that_was_answered_long_ago_leaves_it_to_the_room() {
        let mut question = started();
        assert!(question.room_entered(true));
    }

    #[test]
    fn nobody_is_asked_twice() {
        let mut question = started();
        assert!(question.room_entered(true));
        // The question itself takes the input away and gives it back.
        question.left_the_front();
        assert!(!question.came_to_the_front());
        question.room_left();
        assert!(!question.room_entered(true));
        assert!(!question.microphone_answered());
    }

    /// They left while they were asked for the microphone: outside of a room a
    /// second question would come from nowhere.
    #[test]
    fn a_user_who_left_is_asked_with_the_next_room() {
        let mut question = started();
        assert!(!question.room_entered(false));
        question.room_left();
        assert!(!question.microphone_answered());
        // Whoever looked it up looked too early: the answer is not forgotten.
        assert!(question.room_entered(false));
    }

    /// The session came back into its room behind a locked screen.
    #[test]
    fn nobody_is_asked_while_they_are_away() {
        let mut question = started();
        question.left_the_front();
        assert!(!question.room_entered(true));
        assert!(question.came_to_the_front());
    }
}
