//! Ends a program that hangs while its crash is looked at.
//!
//! Where the modules are and how a function is unwound is asked of the loader
//! of the system, which has locks of its own. A crash inside the loader, or
//! while another thread that holds such a lock never goes on, would leave the
//! dying program hanging for good, with its window and its place in the room.
//! So a thread that was started while all was well ends it after a while: the
//! record has the cause by then, and lacks the calls.
//!
//! macOS needs none: there only the kernel is asked, and every other thread
//! stands still meanwhile, this one would too.

use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::{self, Thread};
use std::time::Duration;

/// The stack of the thread, which does next to nothing.
const STACK_LEN: usize = 64 * 1024;

pub(super) struct Watchdog {
    looking: AtomicBool,
    done: AtomicBool,
    thread: OnceLock<Thread>,
}

impl Watchdog {
    pub(super) const fn new() -> Self {
        Self {
            looking: AtomicBool::new(false),
            done: AtomicBool::new(false),
            thread: OnceLock::new(),
        }
    }

    /// Starts the thread. It sleeps until [`Self::begin`]; `end` is called if
    /// [`Self::done`] does not follow within `bound`.
    pub(super) fn start(&'static self, bound: Duration, end: fn()) -> std::io::Result<()> {
        let started = thread::Builder::new()
            .name("parties-crash-watch".to_owned())
            .stack_size(STACK_LEN)
            .spawn(move || self.watch(bound, end))?;
        // It is started once.
        let _ = self.thread.set(started.thread().clone());
        Ok(())
    }

    fn watch(&self, bound: Duration, end: fn()) {
        while !self.looking.load(Ordering::Acquire) {
            thread::park();
        }
        thread::sleep(bound);
        if !self.done.load(Ordering::Acquire) {
            end();
        }
    }

    /// A crash is looked at from now on. Neither takes memory nor waits.
    pub(super) fn begin(&self) {
        self.looking.store(true, Ordering::Release);
        if let Some(thread) = self.thread.get() {
            thread.unpark();
        }
    }

    /// It was looked at to the end.
    pub(super) fn done(&self) {
        self.done.store(true, Ordering::Release);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicU32;

    const BOUND: Duration = Duration::from_millis(50);

    #[test]
    fn what_hangs_is_ended_and_what_is_done_is_not() {
        static ENDED: AtomicU32 = AtomicU32::new(0);
        static HANGS: Watchdog = Watchdog::new();
        static IS_DONE: Watchdog = Watchdog::new();
        let end = || {
            ENDED.fetch_add(1, Ordering::AcqRel);
        };
        HANGS.start(BOUND, end).expect("a thread");
        IS_DONE.start(BOUND, end).expect("a thread");
        thread::sleep(4 * BOUND);
        assert_eq!(ENDED.load(Ordering::Acquire), 0, "nothing crashed");
        IS_DONE.begin();
        IS_DONE.done();
        HANGS.begin();
        thread::sleep(20 * BOUND);
        assert_eq!(ENDED.load(Ordering::Acquire), 1);
    }
}
