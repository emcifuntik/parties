use std::cell::{Cell, RefCell};

use super::*;

/// A connection that takes everything and drains at once.
#[derive(Default)]
pub(super) struct Sink {
    pub(super) taken: RefCell<Vec<(AudioHeader, Vec<u8>)>>,
    pub(super) count: Cell<u64>,
    pub(super) refuses: Cell<bool>,
    /// Count only: for the test that allows no allocation.
    pub(super) counting: bool,
}

impl DatagramSink for Sink {
    fn free_space(&self) -> usize {
        // An empty queue, as the transport reports it.
        SEND_BUFFER - DATAGRAM_QUEUE_OVERHEAD
    }

    fn send(&self, header: &AudioHeader, payload: &[u8]) -> bool {
        if self.refuses.get() {
            return false;
        }
        self.count.set(self.count.get() + 1);
        if !self.counting {
            self.taken.borrow_mut().push((*header, payload.to_vec()));
        }
        true
    }
}
