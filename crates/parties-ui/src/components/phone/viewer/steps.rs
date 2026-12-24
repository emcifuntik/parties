//! The pages of the viewer and the state, kept at the same picture. A finger
//! turns a page, and the state is told of it; a button, a key or the state
//! itself goes on to another picture, and the pages follow.
//!
//! **Whenever nothing moves and no step is unanswered, the page in the window
//! is the picture of the state**, and what is done to "this picture" is done to
//! the one that is seen. It holds because
//!
//! 1. there is one page the pages go to, [`Way::page`]: the one the last
//!    unanswered step leads to, and without one the state's;
//! 2. no step stays unanswered: the state answers it, or it is given up after
//!    [`UNANSWERED`];
//! 3. [`Strip`](super::strip) brings the pages to that page whenever nothing
//!    moves them, whatever moved them before.

use std::{
    collections::VecDeque,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::Duration,
};

use lurq::{
    app::ctx::{Ctx, Timeout},
    core::Signal,
};

use crate::{
    commands::Command,
    model::{PictureStep, PictureViewer},
    view_model::ShellModel,
};

/// How long a step waits for its answer after the last thing that was heard.
/// The state answers within a frame or two: one that does not by then lost it,
/// or answered several at once and is where it was before.
const UNANSWERED: Duration = Duration::from_secs(2);

#[derive(Clone)]
pub(super) struct Steps {
    model: ShellModel,
    way: Arc<Mutex<Way>>,
    /// [`Way::page`], for the strip to follow.
    page: Signal<usize>,
    give_up: Timeout,
}

/// Where the state is, and where it will be.
struct Way {
    /// The pictures there are.
    pictures: Vec<u64>,
    /// The one the state showed last.
    place: usize,
    /// Where the steps lead the state that it did not answer yet, in their
    /// order: each step it is told of is here, whatever asked for it.
    ahead: VecDeque<usize>,
}

impl Way {
    /// The page that is to be in the window.
    fn page(&self) -> usize {
        self.ahead.back().copied().unwrap_or(self.place)
    }

    /// A finger brought the page `to`: which way the state is to go, and how
    /// many times. A second swipe may come before the first page was at rest,
    /// and one before the state heard of the last.
    fn turned(&mut self, to: usize) -> (PictureStep, usize) {
        let from = self.page();
        if to < from {
            self.ahead.extend((to..from).rev());
            (PictureStep::Previous, from - to)
        } else {
            self.ahead.extend(from + 1..=to);
            (PictureStep::Next, to - from)
        }
    }

    /// A button or a key steps, from the page that is to be in the window.
    /// Whether there is a picture that way.
    fn stepped(&mut self, step: PictureStep) -> bool {
        let from = self.page();
        let to = match step {
            PictureStep::Previous => from.checked_sub(1),
            PictureStep::Next => Some(from + 1).filter(|to| *to < self.pictures.len()),
        };
        self.ahead.extend(to);
        to.is_some()
    }

    /// The state shows the picture at `place` of `pictures`. Whether it moved.
    fn follow(&mut self, place: usize, pictures: Vec<u64>) -> bool {
        let before = std::mem::replace(&mut self.place, place);
        if self.pictures != pictures {
            self.pictures = pictures;
            self.ahead.clear();
            return true;
        }
        if place == before {
            return false;
        }
        match self.ahead.iter().position(|step| *step == place) {
            // It may have answered several at once.
            Some(answered) => drop(self.ahead.drain(..=answered)),
            // It went elsewhere by itself.
            None => self.ahead.clear(),
        }
        true
    }
}

/// The pictures of the message, in the order of the pages.
pub(super) fn pictures_of(viewer: &PictureViewer) -> Vec<u64> {
    viewer.pages.iter().map(|page| page.attachment).collect()
}

fn locked(way: &Mutex<Way>) -> MutexGuard<'_, Way> {
    way.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Has the strip follow the way.
fn show(way: &Mutex<Way>, page: &Signal<usize>) {
    let to = locked(way).page();
    if page.get_untracked() != to {
        page.set(to);
    }
}

impl Steps {
    pub(super) fn new(ctx: &mut Ctx, model: &ShellModel, viewer: &PictureViewer) -> Self {
        let way = Arc::new(Mutex::new(Way {
            pictures: pictures_of(viewer),
            place: viewer.place,
            ahead: VecDeque::new(),
        }));
        let page = ctx.signal(viewer.place);
        let give_up = ctx.create_timeout(UNANSWERED, {
            let (way, page) = (Arc::clone(&way), page.clone());
            move || {
                locked(&way).ahead.clear();
                show(&way, &page);
            }
        });
        Self {
            model: model.clone(),
            way,
            page,
            give_up,
        }
    }

    /// The page that is to be in the window. A render that asks follows it.
    pub(super) fn page(&self) -> usize {
        self.page.get()
    }

    /// Brings the pages to the picture the state shows.
    pub(super) fn follow(&self, viewer: &PictureViewer) {
        if locked(&self.way).follow(viewer.place, pictures_of(viewer)) {
            self.give_up.restart();
        }
        show(&self.way, &self.page);
    }

    /// A finger brought the page `to` into the window.
    pub(super) fn turned(&self, to: usize) {
        let (step, times) = locked(&self.way).turned(to);
        self.tell(step, times);
    }

    /// What a button and a key do that lead to the picture beside this one.
    pub(super) fn step(&self, to: PictureStep) {
        if locked(&self.way).stepped(to) {
            self.tell(to, 1);
        }
    }

    /// Tells the state of steps that are on the way already: it may answer at
    /// once.
    fn tell(&self, step: PictureStep, times: usize) {
        if times == 0 {
            return;
        }
        self.give_up.restart();
        show(&self.way, &self.page);
        for _ in 0..times {
            self.model.dispatch(Command::StepPicture(step));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FIVE: [u64; 5] = [10, 11, 12, 13, 14];

    fn at(place: usize) -> Way {
        Way {
            pictures: FIVE.to_vec(),
            place,
            ahead: VecDeque::new(),
        }
    }

    #[test]
    fn every_page_is_one_step_also_when_the_state_is_behind() {
        let mut way = at(1);
        assert_eq!(way.turned(2), (PictureStep::Next, 1));
        // The state did not answer yet.
        assert_eq!(way.turned(4), (PictureStep::Next, 2));
        assert_eq!(way.turned(3), (PictureStep::Previous, 1));
        // It answers one step after the other, and the page in front stays.
        for (place, unanswered) in [(2, 3), (3, 2), (4, 1), (3, 0)] {
            assert!(way.follow(place, FIVE.to_vec()));
            assert_eq!((way.page(), way.ahead.len()), (3, unanswered));
        }
        assert_eq!(way.turned(3).1, 0, "it is there");
        assert_eq!(way.turned(2), (PictureStep::Previous, 1));
        // Two at once.
        assert_eq!(way.turned(0), (PictureStep::Previous, 2));
        assert!(way.follow(0, FIVE.to_vec()));
        assert_eq!((way.page(), way.ahead.len()), (0, 0));
    }

    #[test]
    fn a_button_goes_on_from_the_page_in_front() {
        let mut way = at(1);
        way.turned(2);
        assert!(way.stepped(PictureStep::Previous));
        assert_eq!(way.page(), 1);
        // Drawn again before the state answers, and after its first answer.
        assert!(!way.follow(1, FIVE.to_vec()));
        assert_eq!(way.page(), 1);
        assert!(way.follow(2, FIVE.to_vec()));
        assert_eq!(way.page(), 1, "it is to go back");
        assert!(way.follow(1, FIVE.to_vec()));
        way.turned(4);
        assert!(!way.stepped(PictureStep::Next), "nothing goes round");
        assert_eq!((way.page(), way.ahead.len()), (4, 3));
    }

    #[test]
    fn a_step_of_a_button_is_on_the_way_as_one_of_a_finger() {
        for (first, brought) in [(PictureStep::Next, 3), (PictureStep::Previous, 1)] {
            let mut way = at(2);
            assert!(way.stepped(first));
            assert_eq!(way.page(), brought);
            assert_eq!(way.turned(2).1, 1);
            // Both are answered in one frame: the state is where it was, and
            // the page is too.
            assert!(!way.follow(2, FIVE.to_vec()));
            assert_eq!(way.page(), 2);
            // Also after a step more.
            assert_eq!(way.turned(1), (PictureStep::Previous, 1));
            assert!(way.follow(1, FIVE.to_vec()));
            assert_eq!(way.page(), 1);
        }
    }

    #[test]
    fn a_picture_the_state_went_to_by_itself_is_the_page_in_front() {
        let mut way = at(2);
        assert!(way.follow(3, FIVE.to_vec()));
        assert_eq!(way.page(), 3);
        // Also in place of the one a finger asked for.
        way.turned(4);
        assert!(way.follow(1, FIVE.to_vec()));
        assert_eq!(way.page(), 1);
        assert_eq!(way.turned(2), (PictureStep::Next, 1));
        // The page a finger brought is no more.
        assert!(way.follow(1, vec![10, 11]));
        assert_eq!(way.page(), 1);
        assert_eq!(way.turned(0), (PictureStep::Previous, 1));
    }
}
