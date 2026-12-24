//! Who may touch what a callback works on: the callback, or the thread that
//! owns the unit, and never both.
//!
//! A callback that finds the door shut does without: it never waits. The
//! owner shuts the door before it takes the insides away, and waits for a
//! callback that is in there. So it does not matter whether a callback still
//! comes while the unit is stopped, or after that: no header of Apple's says
//! that none does.
//!
//! A callback that does not come out again is one the system does not answer:
//! it hangs in `AudioUnitRender`, because the media services died under it. It
//! would take the thread of the devices with it, so the owner waits for
//! [`LONGEST_WAIT`] and then gives the door up. Nobody goes through it any
//! more, and what is behind it belongs to that callback for good.

use core::time::Duration;
use std::sync::atomic::{AtomicU8, Ordering};
use std::time::Instant;

/// How long the owner sleeps before it looks again whether a callback has
/// left. One takes far less than a period of the device.
const LOOK_AGAIN: Duration = Duration::from_micros(200);

/// How long the owner waits for a callback: more than twice the longest
/// period of the device (0.093 s), and hardly noticed by a user once.
pub(super) const LONGEST_WAIT: Duration = Duration::from_millis(250);

const SHUT: u8 = 0;
const OPEN: u8 = 1;
/// A callback is inside.
const TAKEN: u8 = 2;
/// A callback was inside for too long. The door stays like this.
const GIVEN_UP: u8 = 3;

/// A callback did not come out: the door is given up.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Stuck;

/// The door. It is shut at first.
#[derive(Debug)]
pub(super) struct Door(AtomicU8);

/// A callback that is inside. It leaves with this value.
#[derive(Debug)]
pub(super) struct Inside<'a>(&'a Door);

impl Drop for Inside<'_> {
    fn drop(&mut self) {
        // What the callback wrote is seen by whoever comes next. A door that
        // was given up meanwhile stays that way.
        let _ = self
            .0
            .0
            .compare_exchange(TAKEN, OPEN, Ordering::Release, Ordering::Relaxed);
    }
}

impl Door {
    pub(super) const fn new() -> Self {
        Self(AtomicU8::new(SHUT))
    }

    /// For a callback: lets it in, unless the door is shut or another
    /// callback is inside. One atomic operation.
    pub(super) fn enter(&self) -> Option<Inside<'_>> {
        self.0
            .compare_exchange(OPEN, TAKEN, Ordering::Acquire, Ordering::Relaxed)
            .ok()
            .map(|_| Inside(self))
    }

    /// For the owner: callbacks come in from now on. A door that is open
    /// stays as it is.
    pub(super) fn open(&self) {
        // What the owner put inside is seen by the callback that enters.
        let _ = self
            .0
            .compare_exchange(SHUT, OPEN, Ordering::Release, Ordering::Relaxed);
    }

    /// For the owner: lets nobody in any more, and returns when nobody is
    /// inside. That is soon: a callback only moves samples, and calls nothing
    /// but `AudioUnitRender`, which `AUComponent.h` marks as safe on a thread
    /// of real time (`CA_REALTIME_API`). After [`LONGEST_WAIT`] the door is
    /// given up, and what is behind it must not be touched any more.
    pub(super) fn shut(&self) -> Result<(), Stuck> {
        let gives_up_at = Instant::now() + LONGEST_WAIT;
        loop {
            match self.swap(OPEN, SHUT) {
                Ok(_) | Err(SHUT) => return Ok(()),
                Err(GIVEN_UP) => return Err(Stuck),
                Err(_) if Instant::now() < gives_up_at => std::thread::sleep(LOOK_AGAIN),
                // One that came out just now is found by the next round.
                Err(_) if self.swap(TAKEN, GIVEN_UP).is_ok() => return Err(Stuck),
                Err(_) => {}
            }
        }
    }

    fn swap(&self, from: u8, to: u8) -> Result<u8, u8> {
        self.0
            .compare_exchange(from, to, Ordering::Acquire, Ordering::Relaxed)
    }

    /// Whether the owner gave the door up.
    pub(super) fn is_given_up(&self) -> bool {
        self.0.load(Ordering::Relaxed) == GIVEN_UP
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicBool, AtomicUsize};
    use std::sync::mpsc;

    use super::*;

    #[test]
    fn a_door_lets_one_callback_in_while_it_is_open() {
        let door = Door::new();
        assert!(door.enter().is_none(), "shut at first");
        door.open();
        let inside = door.enter().expect("it is open");
        assert!(door.enter().is_none(), "one at a time");
        // An owner that opens an open door does not let a second one in.
        door.open();
        assert!(door.enter().is_none());
        drop(inside);
        assert!(door.enter().is_some());
        assert_eq!(door.shut(), Ok(()));
        assert_eq!(door.shut(), Ok(()));
        assert!(door.enter().is_none());
    }

    #[test]
    fn the_owner_waits_for_the_callback_that_is_inside() {
        let door = Door::new();
        door.open();
        let left = AtomicBool::new(false);
        let inside = door.enter().expect("it is open");
        std::thread::scope(|scope| {
            let owner = scope.spawn(|| {
                assert_eq!(door.shut(), Ok(()));
                left.load(Ordering::SeqCst)
            });
            std::thread::sleep(Duration::from_millis(20));
            left.store(true, Ordering::SeqCst);
            drop(inside);
            assert!(owner.join().expect("the owner"), "it did not wait");
        });
    }

    #[test]
    fn a_callback_that_does_not_come_out_is_given_up() {
        // The owner has a thread of its own here: without a bound it would
        // take the test with it.
        let door: &'static Door = Box::leak(Box::new(Door::new()));
        door.open();
        let stuck = door.enter().expect("it is open");
        let (answer, answers) = mpsc::channel();
        let began = Instant::now();
        std::thread::spawn(move || answer.send(door.shut()));
        let answer = answers.recv_timeout(LONGEST_WAIT * 40);
        assert_eq!(answer.expect("the owner waits for ever"), Err(Stuck));
        assert!(began.elapsed() >= LONGEST_WAIT);
        assert!(door.is_given_up());
        // It is not waited for again, and nobody goes in, neither while it is
        // inside nor after it came out all the same.
        let again = Instant::now();
        assert_eq!(door.shut(), Err(Stuck));
        assert!(again.elapsed() < LONGEST_WAIT);
        drop(stuck);
        door.open();
        assert!(door.enter().is_none());
        assert_eq!(door.shut(), Err(Stuck));
    }

    #[test]
    fn a_callback_that_never_stops_calling_does_not_get_past_a_shut_door() {
        let door = Door::new();
        let owned = AtomicBool::new(false);
        let done = AtomicBool::new(false);
        let entered = AtomicUsize::new(0);
        let both_at_once = AtomicBool::new(false);
        std::thread::scope(|scope| {
            scope.spawn(|| {
                while !done.load(Ordering::SeqCst) {
                    if let Some(_inside) = door.enter() {
                        both_at_once.fetch_or(owned.load(Ordering::SeqCst), Ordering::SeqCst);
                        entered.fetch_add(1, Ordering::SeqCst);
                    }
                }
            });
            for round in 1..=200 {
                door.open();
                while entered.load(Ordering::SeqCst) < round {
                    std::thread::yield_now();
                }
                assert_eq!(door.shut(), Ok(()));
                owned.store(true, Ordering::SeqCst);
                std::thread::yield_now();
                owned.store(false, Ordering::SeqCst);
            }
            done.store(true, Ordering::SeqCst);
        });
        assert!(!both_at_once.load(Ordering::SeqCst));
    }
}
