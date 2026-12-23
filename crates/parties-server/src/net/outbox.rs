//! The outbox of a session: the control frames the world wrote for it and
//! its connection has not written to the control stream yet
//! (`docs/architecture/03-protocol-v2.md` section 9, "Outbox per
//! connection"; `docs/architecture/06-server-design.md` section 2).
//!
//! The world never waits for a connection. It pushes encoded frames; the
//! queue is bounded in bytes, each frame costing its length and
//! [`OUTBOX_FRAME_OVERHEAD`](super::limits::OUTBOX_FRAME_OVERHEAD). Nothing
//! on the control stream may be dropped (every event has a sequence number
//! and a gap makes the client resynchronize), so a push over the bound
//! closes the session with `SLOW_CONSUMER` at once and forgets what was
//! queued. A frame counts against the bound until it has been written, not
//! only until the writer took it.
//!
//! [`OutboxQueue`] is the pure queue; [`Outbox`] wraps it with a lock that
//! is never held across an `await` and a wakeup for the writer.

use std::collections::VecDeque;
use std::sync::{Mutex, PoisonError};

use core::time::Duration;
use parties_proto::bytes::Bytes;
use parties_proto::codes::CloseCode;

use tokio::sync::Notify;
use tokio::time::Instant;

/// What a push did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Push {
    /// The frame is queued.
    Queued,
    /// The frame did not fit: the session is now closed with
    /// `SLOW_CONSUMER`, and what was queued is gone.
    Overflow,
    /// The outbox was already closed; the frame is dropped.
    Closed,
}

/// What the writer is to do next.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Next {
    /// Write this frame, then call [`OutboxQueue::written`].
    Frame(Bytes),
    /// Everything queued has been written: finish the control stream, give
    /// the client a moment to read it, and close with the code.
    Finish(CloseCode),
    /// Close at once with the code: nothing more is written.
    Abort(CloseCode),
    /// Nothing to do yet.
    Wait,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum State {
    Open,
    /// Write what is queued, then close.
    Closing(CloseCode),
    /// Close without writing anything more.
    Aborted(CloseCode),
}

/// A bounded queue of encoded control frames. See the
/// [module documentation](self).
#[derive(Debug)]
pub struct OutboxQueue {
    frames: VecDeque<Bytes>,
    /// The cost of every frame queued, the one being written included.
    cost: usize,
    limit: usize,
    overhead: usize,
    state: State,
    /// The front frame was handed to the writer and is being written.
    writing: bool,
}

impl OutboxQueue {
    /// An empty queue of at most `limit` bytes, where each frame costs its
    /// length plus `overhead`.
    #[must_use]
    pub const fn new(limit: usize, overhead: usize) -> Self {
        Self {
            frames: VecDeque::new(),
            cost: 0,
            limit,
            overhead,
            state: State::Open,
            writing: false,
        }
    }

    /// What the frames queued cost, the one being written included.
    #[must_use]
    pub const fn cost(&self) -> usize {
        self.cost
    }

    /// How many frames are queued.
    #[must_use]
    pub fn len(&self) -> usize {
        self.frames.len()
    }

    /// Whether no frame is queued.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.frames.is_empty()
    }

    /// The code the outbox was closed with, if it was.
    #[must_use]
    pub const fn closed(&self) -> Option<CloseCode> {
        match self.state {
            State::Open => None,
            State::Closing(code) | State::Aborted(code) => Some(code),
        }
    }

    /// Queues a frame.
    pub fn push(&mut self, frame: Bytes) -> Push {
        if self.state != State::Open {
            return Push::Closed;
        }
        let cost = frame.len().saturating_add(self.overhead);
        if self.cost.saturating_add(cost) > self.limit {
            self.abort(CloseCode::SlowConsumer);
            return Push::Overflow;
        }
        self.cost += cost;
        self.frames.push_back(frame);
        Push::Queued
    }

    /// Closes after what is queued has been written. A queue that is
    /// already closed keeps its first code.
    pub fn close(&mut self, code: CloseCode) {
        if self.state == State::Open {
            self.state = State::Closing(code);
        }
    }

    /// Closes at once: what is queued is dropped. A queue that was closing
    /// gracefully is aborted with the new code; one that was aborted keeps
    /// its code.
    pub fn abort(&mut self, code: CloseCode) {
        if !matches!(self.state, State::Aborted(_)) {
            self.state = State::Aborted(code);
        }
        self.frames.clear();
        self.cost = 0;
        self.writing = false;
    }

    /// What the writer is to do next.
    pub fn next_step(&mut self) -> Next {
        if let State::Aborted(code) = self.state {
            return Next::Abort(code);
        }
        if let Some(frame) = self.frames.front() {
            self.writing = true;
            return Next::Frame(frame.clone());
        }
        match self.state {
            State::Closing(code) => Next::Finish(code),
            State::Open | State::Aborted(_) => Next::Wait,
        }
    }

    /// The frame [`OutboxQueue::next_step`] handed out has been written.
    pub fn written(&mut self) {
        if !self.writing {
            return;
        }
        self.writing = false;
        if let Some(frame) = self.frames.pop_front() {
            self.cost = self
                .cost
                .saturating_sub(frame.len().saturating_add(self.overhead));
        }
    }
}

/// An [`OutboxQueue`] shared by the world and a connection's writer.
#[derive(Debug)]
pub struct Outbox {
    queue: Mutex<OutboxQueue>,
    wake: Notify,
    /// When a graceful close was asked for.
    closing_since: Mutex<Option<Instant>>,
}

impl Outbox {
    /// An empty outbox of at most `limit` bytes.
    #[must_use]
    pub fn new(limit: usize, overhead: usize) -> Self {
        Self {
            queue: Mutex::new(OutboxQueue::new(limit, overhead)),
            wake: Notify::new(),
            closing_since: Mutex::new(None),
        }
    }

    fn with<R>(&self, f: impl FnOnce(&mut OutboxQueue) -> R) -> R {
        // A writer that panicked holding the lock left a consistent queue:
        // every method finishes its change before it returns.
        let mut queue = self.queue.lock().unwrap_or_else(PoisonError::into_inner);
        f(&mut queue)
    }

    /// Queues a frame and wakes the writer.
    pub fn push(&self, frame: Bytes) -> Push {
        let push = self.with(|queue| queue.push(frame));
        self.wake.notify_one();
        push
    }

    /// Closes after what is queued, and wakes the writer.
    pub fn close(&self, code: CloseCode) {
        self.with(|queue| queue.close(code));
        self.closing_since
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get_or_insert_with(Instant::now);
        self.wake.notify_one();
    }

    /// Closes at once, and wakes the writer.
    pub fn abort(&self, code: CloseCode) {
        self.with(|queue| queue.abort(code));
        self.wake.notify_one();
    }

    /// The code the outbox was closed with, if it was.
    #[must_use]
    pub fn closed(&self) -> Option<CloseCode> {
        self.with(|queue| queue.closed())
    }

    /// What the frames queued cost.
    #[must_use]
    pub fn cost(&self) -> usize {
        self.with(|queue| queue.cost())
    }

    /// Waits for something for the writer to do.
    pub async fn next(&self) -> Next {
        loop {
            let notified = self.wake.notified();
            match self.with(OutboxQueue::next_step) {
                Next::Wait => notified.await,
                next => return next,
            }
        }
    }

    /// The frame [`Outbox::next`] handed out has been written.
    pub fn written(&self) {
        self.with(OutboxQueue::written);
    }

    /// Waits until the writer has to stop whatever it is writing: the
    /// outbox was aborted, or it was closed `linger` ago and the client
    /// has still not read what was queued. Returns the close code.
    pub async fn interrupted(&self, linger: Duration) -> CloseCode {
        loop {
            let notified = self.wake.notified();
            let state = self.with(|queue| queue.state);
            match state {
                State::Aborted(code) => return code,
                State::Closing(code) => {
                    let since = *self
                        .closing_since
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner);
                    let since = since.unwrap_or_else(Instant::now);
                    // An abort meanwhile wins over the linger.
                    tokio::select! {
                        () = tokio::time::sleep_until(since + linger) => return code,
                        () = notified => {}
                    }
                }
                State::Open => notified.await,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(len: usize) -> Bytes {
        Bytes::from(vec![7; len])
    }

    #[test]
    fn frames_come_out_in_order_and_count_until_written() {
        let mut queue = OutboxQueue::new(1000, 10);
        assert_eq!(queue.push(frame(100)), Push::Queued);
        assert_eq!(queue.push(frame(200)), Push::Queued);
        assert_eq!(queue.cost(), 320);
        assert_eq!(queue.next_step(), Next::Frame(frame(100)));
        // Taken, not written: still counted, and handed out again.
        assert_eq!(queue.cost(), 320);
        assert_eq!(queue.next_step(), Next::Frame(frame(100)));
        queue.written();
        assert_eq!(queue.cost(), 210);
        assert_eq!(queue.next_step(), Next::Frame(frame(200)));
        queue.written();
        assert_eq!(queue.next_step(), Next::Wait);
        assert_eq!(queue.cost(), 0);
    }

    #[test]
    fn a_frame_over_the_bound_closes_with_slow_consumer_and_frees_everything() {
        let mut queue = OutboxQueue::new(1000, 10);
        for _ in 0..9 {
            assert_eq!(queue.push(frame(100)), Push::Queued);
        }
        assert_eq!(queue.cost(), 990);
        assert_eq!(queue.push(frame(1)), Push::Overflow);
        assert_eq!(queue.cost(), 0);
        assert!(queue.is_empty());
        assert_eq!(queue.closed(), Some(CloseCode::SlowConsumer));
        assert_eq!(queue.next_step(), Next::Abort(CloseCode::SlowConsumer));
        assert_eq!(queue.push(frame(1)), Push::Closed);
    }

    #[test]
    fn many_tiny_frames_cost_their_overhead() {
        let mut queue = OutboxQueue::new(640, 64);
        for _ in 0..10 {
            assert_eq!(queue.push(Bytes::new()), Push::Queued);
        }
        assert_eq!(queue.push(Bytes::new()), Push::Overflow);
    }

    #[test]
    fn a_graceful_close_writes_what_is_queued_first() {
        let mut queue = OutboxQueue::new(1000, 0);
        queue.push(frame(1));
        queue.close(CloseCode::Kicked);
        // Closing keeps the first code.
        queue.close(CloseCode::Normal);
        assert_eq!(queue.push(frame(1)), Push::Closed);
        assert_eq!(queue.next_step(), Next::Frame(frame(1)));
        queue.written();
        assert_eq!(queue.next_step(), Next::Finish(CloseCode::Kicked));
        // An abort overrides a graceful close.
        queue.abort(CloseCode::SlowConsumer);
        assert_eq!(queue.next_step(), Next::Abort(CloseCode::SlowConsumer));
        queue.abort(CloseCode::Normal);
        assert_eq!(queue.next_step(), Next::Abort(CloseCode::SlowConsumer));
    }

    #[test]
    fn written_without_a_frame_handed_out_does_nothing() {
        let mut queue = OutboxQueue::new(1000, 0);
        queue.push(frame(5));
        queue.written();
        assert_eq!(queue.len(), 1);
        assert_eq!(queue.cost(), 5);
    }
}
