//! The reader that waits for the next picture of a slot.
//!
//! A picture slot ([`LatestFrame`](crate::LatestFrame), and the one of the
//! user's own share in the client engine) is written by a thread of a
//! pipeline and read by one reader, which must learn of a picture at once.
//! [`WaitingReader`] is the part of such a slot that wakes it: a
//! [`Waker`] and nothing of a runtime, so whatever runs the reader decides
//! what waiting is.
//!
//! No wake-up is lost, in whichever order the two sides come: the reader
//! registers first and looks at the slot after that, the writer changes the
//! slot first and wakes after that. A picture that comes before the reader
//! has registered is therefore found by its look, and one that comes later
//! wakes it.

use core::task::{Context, Poll, Waker};
use std::sync::Mutex;

use crate::sync::lock;

/// The one reader of a slot that waits for a picture. The last one that
/// registered is the one that is woken.
#[derive(Debug, Default)]
pub struct WaitingReader {
    waker: Mutex<Option<Waker>>,
}

impl WaitingReader {
    /// Ready when `arrived` finds in the slot what the reader waits for;
    /// otherwise the reader of `context` is woken by the next
    /// [`wake`](Self::wake). `arrived` may take the lock of the slot: none
    /// is held while it runs.
    pub fn poll(&self, context: &Context<'_>, arrived: impl FnOnce() -> bool) -> Poll<()> {
        let before = lock(&self.waker).replace(context.waker().clone());
        // Dropped without the lock: what a waker frees is not this slot's
        // to know.
        drop(before);
        if arrived() {
            Poll::Ready(())
        } else {
            Poll::Pending
        }
    }

    /// Wakes the reader that waits, once for each time it registered. The
    /// writer calls it after it has changed the slot and released the
    /// slot's lock: the reader takes that lock when it wakes.
    pub fn wake(&self) {
        let waiting = lock(&self.waker).take();
        if let Some(waker) = waiting {
            waker.wake();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::waiting_slot::CountedWakes;

    #[test]
    fn what_comes_between_the_look_and_the_wait_is_not_lost() {
        let reader = WaitingReader::default();
        let wakes = CountedWakes::new();
        // The writer comes at the last moment there is before the reader
        // rests: the reader is registered by then.
        let waits = reader.poll(&wakes.context(), || {
            reader.wake();
            false
        });
        assert!(waits.is_pending());
        assert_eq!(wakes.count(), 1);
    }

    #[test]
    fn a_reader_is_woken_once_for_each_time_it_waits() {
        let reader = WaitingReader::default();
        reader.wake();
        let wakes = CountedWakes::new();
        for waited in 1..=2 {
            assert!(reader.poll(&wakes.context(), || false).is_pending());
            assert_eq!(wakes.count(), waited - 1);
            reader.wake();
            reader.wake();
            assert_eq!(wakes.count(), waited);
        }
    }
}
