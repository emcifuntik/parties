//! The datagram backlog gate of a session, on a transport that does not
//! say when a datagram leaves its send queue.
//!
//! The 1.x client died of a datagram queue without a bound: voice piled up
//! behind a path that did not drain, arrived later and later, and starved
//! the control stream. `parties_media::DatagramSendBacklog` is the fix,
//! ported: it refuses media while the queue is too long or its head has
//! waited too long, and for a holdoff after such an episode. It has to be
//! told when each datagram entered the queue and when it left.
//!
//! `parties-transport` reports the first by construction and not the
//! second. What it does report is how many bytes its datagram send buffer
//! has free. That buffer is a queue: datagrams leave from the old end,
//! written into a packet or dropped to make room. So a shadow of it that
//! remembers when each datagram was queued can tell from the free space
//! alone which datagrams have left, and how long they waited.
//! [`QueueShadow`] is that shadow; [`DatagramGate`] puts it in front of
//! the ported gate. `parties_testkit::dgram` does the same for the test
//! server; this is the copy the client runs.
//!
//! The waits are upper bounds: a departure is noticed at the next send.
//! Voice sends 50 datagrams a second, so the error is at most 20 ms.
//!
//! Nothing here touches a connection: the free space and the time are
//! arguments.

use std::collections::VecDeque;

use parties_media::{DatagramBacklogLimits, DatagramSendBacklog};

/// How many bytes the QUIC library counts for a queued datagram besides
/// its payload: its queue entry, which is one reference-counted buffer.
/// `parties-transport` does not export the number, so it is repeated here
/// as `parties-testkit` repeats it. Should the library count differently
/// one day, the shadow is off by a few bytes per datagram: a departure is
/// then noticed one datagram early or late, which the gate tolerates.
pub(crate) const DATAGRAM_QUEUE_OVERHEAD: usize = 4 * size_of::<usize>();

/// A datagram in the shadow.
#[derive(Clone, Copy, Debug)]
struct Shadowed {
    queued_us: i64,
    /// Payload bytes plus [`DATAGRAM_QUEUE_OVERHEAD`].
    cost: usize,
}

/// A shadow of the transport's datagram send queue. It holds at most
/// `capacity / DATAGRAM_QUEUE_OVERHEAD` entries: what the transport's
/// queue itself can hold.
#[derive(Clone, Debug)]
pub(crate) struct QueueShadow {
    capacity: usize,
    entries: VecDeque<Shadowed>,
    used: usize,
}

impl QueueShadow {
    /// A shadow of an empty queue of `capacity` bytes. Its entries are
    /// allocated here, once: following a datagram allocates nothing.
    pub(crate) fn new(capacity: usize) -> Self {
        Self {
            capacity,
            entries: VecDeque::with_capacity(capacity / DATAGRAM_QUEUE_OVERHEAD + 1),
            used: 0,
        }
    }

    /// How many datagrams the shadow believes are queued.
    pub(crate) fn len(&self) -> usize {
        self.entries.len()
    }

    /// The transport reports `free` bytes of space at `now_us`. Calls
    /// `departed` with the wait of every datagram that left the queue
    /// since the last observation, oldest first.
    pub(crate) fn observe(&mut self, free: usize, now_us: i64, mut departed: impl FnMut(i64)) {
        if free == 0 {
            // The report saturates at zero: the queue is full to within
            // one datagram, and nothing more can be told.
            return;
        }
        let used = self
            .capacity
            .saturating_sub(DATAGRAM_QUEUE_OVERHEAD)
            .saturating_sub(free);
        while self.used > used {
            let Some(head) = self.entries.pop_front() else {
                self.used = 0;
                break;
            };
            self.used = self.used.saturating_sub(head.cost);
            departed(now_us.saturating_sub(head.queued_us));
        }
    }

    /// A datagram of `len` bytes was handed to the transport at `now_us`.
    /// Calls `evicted` once for every older datagram the transport dropped
    /// to make room for it.
    pub(crate) fn push(&mut self, len: usize, now_us: i64, mut evicted: impl FnMut()) {
        let cost = len.saturating_add(DATAGRAM_QUEUE_OVERHEAD);
        while self.used.saturating_add(cost) > self.capacity {
            let Some(head) = self.entries.pop_front() else {
                break;
            };
            self.used = self.used.saturating_sub(head.cost);
            evicted();
        }
        self.entries.push_back(Shadowed {
            queued_us: now_us,
            cost,
        });
        self.used = self.used.saturating_add(cost);
    }
}

/// The datagram send path of one connection: the ported gate, told about
/// departures by the shadow.
#[derive(Clone, Debug)]
pub(crate) struct DatagramGate {
    shadow: QueueShadow,
    backlog: DatagramSendBacklog,
    /// Datagrams the transport dropped from the old end of its queue.
    evicted: u64,
}

impl DatagramGate {
    /// The gate of a connection whose datagram send buffer holds
    /// `send_buffer` bytes, with the limits of the client: 32 datagrams,
    /// 200 ms, 100 ms holdoff.
    pub(crate) fn new(send_buffer: usize) -> Self {
        Self {
            shadow: QueueShadow::new(send_buffer),
            backlog: DatagramSendBacklog::new(DatagramBacklogLimits::CLIENT),
            evicted: 0,
        }
    }

    /// Whether one more media datagram may be handed to the transport,
    /// which reports `free` bytes of space in its send buffer. `true`
    /// counts the datagram as queued: [`DatagramGate::sent`] or
    /// [`DatagramGate::failed`] must follow.
    #[must_use = "a refused datagram must be dropped, not sent"]
    pub(crate) fn admit(&mut self, free: usize, now_us: i64) -> bool {
        let backlog = &mut self.backlog;
        self.shadow.observe(free, now_us, |waited_us| {
            backlog.on_dequeued(now_us, Some(waited_us));
        });
        if !self.backlog.admit(now_us) {
            return false;
        }
        self.backlog.on_queued(now_us);
        true
    }

    /// The transport took the admitted datagram of `len` bytes.
    pub(crate) fn sent(&mut self, len: usize, now_us: i64) {
        let backlog = &mut self.backlog;
        let evicted = &mut self.evicted;
        self.shadow.push(len, now_us, || {
            *evicted = evicted.saturating_add(1);
            // Given up without being written: no wait to report.
            backlog.on_dequeued(now_us, None);
        });
    }

    /// The transport did not take the admitted datagram.
    pub(crate) fn failed(&mut self) {
        self.backlog.on_send_failed();
    }

    /// Media datagrams the gate refused.
    pub(crate) const fn refused(&self) -> u64 {
        self.backlog.dropped()
    }

    /// Datagrams the transport dropped from the old end of its queue to
    /// make room for a newer one.
    pub(crate) const fn evicted(&self) -> u64 {
        self.evicted
    }

    /// How many datagrams are believed to wait in the transport.
    pub(crate) fn queued(&self) -> usize {
        self.shadow.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A send buffer the way the QUIC library keeps it: bounded in bytes,
    /// each datagram costing its length plus the overhead, dropping the
    /// oldest to make room, and reporting its free space less one entry.
    struct Transport {
        capacity: usize,
        queue: VecDeque<usize>,
    }

    impl Transport {
        fn new(capacity: usize) -> Self {
            Self {
                capacity,
                queue: VecDeque::new(),
            }
        }

        fn used(&self) -> usize {
            self.queue
                .iter()
                .map(|len| len + DATAGRAM_QUEUE_OVERHEAD)
                .sum()
        }

        fn free(&self) -> usize {
            self.capacity
                .saturating_sub(self.used())
                .saturating_sub(DATAGRAM_QUEUE_OVERHEAD)
        }

        fn send(&mut self, len: usize) {
            while self.used() + len + DATAGRAM_QUEUE_OVERHEAD > self.capacity {
                if self.queue.pop_front().is_none() {
                    break;
                }
            }
            self.queue.push_back(len);
        }

        /// The path takes `count` datagrams.
        fn drain(&mut self, count: usize) {
            for _ in 0..count {
                self.queue.pop_front();
            }
        }
    }

    const MS: i64 = 1_000;

    #[test]
    fn the_shadow_follows_the_queue_from_its_free_space() {
        let mut transport = Transport::new(32 * 1024);
        let mut shadow = QueueShadow::new(32 * 1024);
        let mut waits = Vec::new();
        for packet in 0..10 {
            let now = packet * 20 * MS;
            shadow.observe(transport.free(), now, |waited| waits.push(waited));
            transport.send(100);
            shadow.push(100, now, || panic!("nothing is evicted"));
        }
        assert!(waits.is_empty());
        assert_eq!(shadow.len(), 10);

        // The path takes four: the next observation says which, and how
        // long they waited.
        transport.drain(4);
        shadow.observe(transport.free(), 200 * MS, |waited| waits.push(waited));
        assert_eq!(waits, [200 * MS, 180 * MS, 160 * MS, 140 * MS]);
        assert_eq!(shadow.len(), 6);

        transport.drain(6);
        waits.clear();
        shadow.observe(transport.free(), 300 * MS, |waited| waits.push(waited));
        assert_eq!(waits.len(), 6);
        assert_eq!(shadow.len(), 0);
    }

    #[test]
    fn the_shadow_evicts_when_the_transport_does() {
        // Room for exactly four datagrams of 100 bytes.
        let capacity = 4 * (100 + DATAGRAM_QUEUE_OVERHEAD);
        let mut transport = Transport::new(capacity);
        let mut shadow = QueueShadow::new(capacity);
        let mut evicted = 0;
        for packet in 0..10 {
            transport.send(100);
            shadow.push(100, packet * MS, || evicted += 1);
            assert_eq!(shadow.len(), transport.queue.len());
        }
        assert_eq!(evicted, 6);
        assert_eq!(shadow.len(), 4);
    }

    #[test]
    fn a_path_that_keeps_up_is_never_refused() {
        let mut transport = Transport::new(32 * 1024);
        let mut gate = DatagramGate::new(32 * 1024);
        for packet in 0..500 {
            let now = packet * 20 * MS;
            assert!(gate.admit(transport.free(), now));
            transport.send(120);
            gate.sent(120, now);
            // Written into a packet before the next one comes.
            transport.drain(1);
        }
        assert_eq!((gate.refused(), gate.evicted()), (0, 0));
    }

    #[test]
    fn a_path_that_does_not_drain_is_gated_by_age_and_then_held_off() {
        let mut transport = Transport::new(32 * 1024);
        let mut gate = DatagramGate::new(32 * 1024);
        let mut admitted = 0;
        // Two seconds of voice into a path that takes nothing.
        for packet in 0..100 {
            let now = packet * 20 * MS;
            if gate.admit(transport.free(), now) {
                admitted += 1;
                transport.send(120);
                gate.sent(120, now);
            }
        }
        // The head has waited 200 ms after ten packets: the rest is
        // refused, and the queue stays that short.
        assert!((10..=11).contains(&admitted), "{admitted} admitted");
        assert_eq!(gate.refused(), 100 - admitted);
        assert_eq!(gate.queued(), admitted as usize);

        // The path comes back and takes everything. Media is held off for
        // 100 ms so that the streams behind it get the path first.
        transport.drain(100);
        let resumed = 2_000 * MS;
        assert!(!gate.admit(transport.free(), resumed));
        assert_eq!(gate.queued(), 0);
        assert!(!gate.admit(transport.free(), resumed + 99 * MS));
        assert!(gate.admit(transport.free(), resumed + 100 * MS));
        transport.send(120);
        gate.sent(120, resumed + 100 * MS);
    }

    #[test]
    fn a_datagram_the_transport_refuses_is_not_counted_as_queued() {
        let transport = Transport::new(32 * 1024);
        let mut gate = DatagramGate::new(32 * 1024);
        for packet in 0..100 {
            assert!(gate.admit(transport.free(), packet * 20 * MS));
            gate.failed();
        }
        assert_eq!(gate.queued(), 0);
        assert_eq!(gate.refused(), 0);
    }
}
