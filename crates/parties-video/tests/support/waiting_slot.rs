//! What a reader that waits on a picture slot may rely on, said once for
//! every kind of slot: the one of a watched stream (`parties-video`) and
//! the one of the user's own share (`parties-core`, which takes this file by
//! its path). No runtime: a waker that counts stands in for the reader.

use core::task::{Context, Poll, Waker};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::task::Wake;

#[derive(Default)]
struct Wakes(AtomicUsize);

impl Wake for Wakes {
    fn wake(self: Arc<Self>) {
        self.0.fetch_add(1, Ordering::AcqRel);
    }
}

/// A reader that does nothing but count how often it is woken.
pub struct CountedWakes {
    wakes: Arc<Wakes>,
    waker: Waker,
}

impl CountedWakes {
    pub fn new() -> Self {
        let wakes = Arc::new(Wakes::default());
        let waker = Waker::from(Arc::clone(&wakes));
        Self { wakes, waker }
    }

    pub fn context(&self) -> Context<'_> {
        Context::from_waker(&self.waker)
    }

    pub fn count(&self) -> usize {
        self.wakes.0.load(Ordering::Acquire)
    }
}

/// A picture slot under test.
pub trait WaitedSlot {
    /// Puts another picture into the slot.
    fn publish(&self);
    /// Empties the slot, as the end of its stream does.
    fn clear(&self);
    /// The generation of the picture that is newer than `seen`, read.
    fn read(&self, seen: u64) -> Option<u64>;
    /// Waits for a picture that is newer than `seen`.
    fn wait(&self, seen: u64, context: &Context<'_>) -> Poll<()>;
}

/// Checks an empty slot against everything its reader relies on. `slot`
/// makes a new one.
pub fn check_waiting<S: WaitedSlot>(slot: impl Fn() -> S) {
    a_picture_wakes_the_reader_once(&slot());
    a_picture_that_was_there_first_is_not_waited_for(&slot());
    a_cleared_slot_has_nothing_to_wake_for(&slot());
    the_last_reader_is_the_one_that_is_woken(&slot());
}

fn a_picture_wakes_the_reader_once(slot: &impl WaitedSlot) {
    let reader = CountedWakes::new();
    assert!(slot.wait(0, &reader.context()).is_pending(), "empty");
    assert_eq!(reader.count(), 0);
    slot.publish();
    assert_eq!(reader.count(), 1);
    // Nobody waits now.
    slot.publish();
    assert_eq!(reader.count(), 1, "one wait, one wake-up");
    assert!(slot.wait(0, &reader.context()).is_ready());

    let seen = slot.read(0).expect("a picture");
    assert!(slot.wait(seen, &reader.context()).is_pending(), "read");
    slot.publish();
    assert_eq!(reader.count(), 2);
    assert!(slot.wait(seen, &reader.context()).is_ready());
}

fn a_picture_that_was_there_first_is_not_waited_for(slot: &impl WaitedSlot) {
    let reader = CountedWakes::new();
    slot.publish();
    assert!(slot.wait(0, &reader.context()).is_ready());
    assert_eq!(reader.count(), 0, "ready without being woken");
}

fn a_cleared_slot_has_nothing_to_wake_for(slot: &impl WaitedSlot) {
    let reader = CountedWakes::new();
    slot.publish();
    slot.clear();
    // Its generation is above what the reader has seen, and there is
    // nothing to read: ready would have the reader look without a rest.
    assert_eq!(slot.read(0), None);
    assert!(slot.wait(0, &reader.context()).is_pending());
    slot.publish();
    assert_eq!(reader.count(), 1);
    assert!(slot.wait(0, &reader.context()).is_ready());
}

fn the_last_reader_is_the_one_that_is_woken(slot: &impl WaitedSlot) {
    let (first, second) = (CountedWakes::new(), CountedWakes::new());
    assert!(slot.wait(0, &first.context()).is_pending());
    assert!(slot.wait(0, &second.context()).is_pending());
    slot.publish();
    assert_eq!((first.count(), second.count()), (0, 1));
}
