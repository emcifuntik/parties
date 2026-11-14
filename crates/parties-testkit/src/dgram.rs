//! Sending datagrams with the 1.3 backlog gate, on a transport that does
//! not say when a datagram leaves its queue.
//!
//! `parties_media::DatagramSendBacklog` needs to know when each datagram
//! was handed to the transport and when it left the send queue. MsQuic
//! reports the second; the QUIC library of 2.0 does not. What it does
//! report is how many bytes its datagram send buffer has free. Because that
//! buffer is a queue (datagrams leave from the old end, whether they are
//! written into a packet or dropped to make room), a shadow of it that
//! remembers when each datagram was queued can tell, from the free space
//! alone, which datagrams have left and how long they waited.
//! [`QueueShadow`] is that shadow, without a transport; [`DatagramOut`] puts
//! it between a sender and a connection.
//!
//! The waits it reports are upper bounds: a departure is noticed at the
//! next send, not when it happens. Voice sends 50 datagrams a second, so
//! the error is at most 20 ms.

use std::collections::VecDeque;
use std::sync::{Mutex, PoisonError};

use parties_media::{DatagramBacklogLimits, DatagramSendBacklog};
use parties_proto::bytes::Bytes;

use crate::clock::now_us;
use crate::stack::{Conn, DATAGRAM_QUEUE_OVERHEAD};

/// How media datagrams are admitted to a connection's send queue.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DatagramPolicy {
    /// Every datagram is handed to the transport. Its send buffer, bounded
    /// in bytes and dropping the oldest, is the only limit: the proposal of
    /// `docs/rust-rewrite/03-protocol-v2.md` section 6.2 without the age
    /// check.
    TransportOnly,
    /// The ported gate of 1.3 on top: media is refused while the queue
    /// holds too many datagrams or its oldest has waited too long, and for
    /// a holdoff after such an episode.
    AgeGate(DatagramBacklogLimits),
}

/// A datagram in the shadow of the transport's send queue.
#[derive(Clone, Copy, Debug)]
struct Shadowed {
    queued_us: i64,
    /// Payload bytes plus the transport's bookkeeping per datagram.
    cost: usize,
}

/// A shadow of the transport's datagram send queue, kept from what the
/// transport reports as free space. See the [module documentation](self).
///
/// It holds at most `capacity / overhead` entries: what the transport's
/// queue itself can hold.
#[derive(Clone, Debug)]
pub struct QueueShadow {
    capacity: usize,
    overhead: usize,
    entries: VecDeque<Shadowed>,
    used: usize,
}

impl QueueShadow {
    /// A shadow of an empty queue of `capacity` bytes in which every
    /// datagram costs its length plus `overhead` bytes.
    #[must_use]
    pub const fn new(capacity: usize, overhead: usize) -> Self {
        Self {
            capacity,
            overhead,
            entries: VecDeque::new(),
            used: 0,
        }
    }

    /// How many datagrams the shadow believes are queued.
    #[must_use]
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Whether the shadow believes the queue is empty.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// How long the oldest queued datagram has waited at `now_us`.
    #[must_use]
    pub fn head_wait_us(&self, now_us: i64) -> i64 {
        self.entries
            .front()
            .map_or(0, |head| now_us.saturating_sub(head.queued_us))
    }

    /// The transport reports `free` bytes of space at `now_us`. Calls
    /// `departed` with the wait of every datagram that left the queue since
    /// the last observation, oldest first.
    pub fn observe(&mut self, free: usize, now_us: i64, mut departed: impl FnMut(i64)) {
        if free == 0 {
            // The transport's report saturates at zero: the queue is full
            // to within one datagram, and nothing more can be told.
            return;
        }
        let used = self
            .capacity
            .saturating_sub(self.overhead)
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

    /// A datagram of `len` bytes is handed to the transport at `now_us`.
    /// Calls `evicted` once for every older datagram the transport drops to
    /// make room for it.
    pub fn push(&mut self, len: usize, now_us: i64, mut evicted: impl FnMut()) {
        let cost = len.saturating_add(self.overhead);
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

/// What a [`DatagramOut`] did with the datagrams it was given.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct DatagramOutStats {
    /// Datagrams handed to the transport.
    pub queued: u64,
    /// Media datagrams the gate refused.
    pub refused: u64,
    /// Datagrams the transport dropped from the old end of its queue to
    /// make room for a newer one.
    pub evicted: u64,
    /// Datagrams the transport did not take.
    pub failed: u64,
}

#[derive(Debug)]
struct OutState {
    shadow: QueueShadow,
    gate: Option<DatagramSendBacklog>,
    stats: DatagramOutStats,
}

/// The datagram send path of one connection: the transport's queue, its
/// shadow and, with [`DatagramPolicy::AgeGate`], the ported gate.
#[derive(Debug)]
pub struct DatagramOut {
    conn: Conn,
    state: Mutex<OutState>,
}

impl DatagramOut {
    /// The send path of `conn`, whose datagram send buffer holds
    /// `send_buffer` bytes.
    #[must_use]
    pub fn new(conn: Conn, send_buffer: usize, policy: DatagramPolicy) -> Self {
        let gate = match policy {
            DatagramPolicy::TransportOnly => None,
            DatagramPolicy::AgeGate(limits) => Some(DatagramSendBacklog::new(limits)),
        };
        Self {
            conn,
            state: Mutex::new(OutState {
                shadow: QueueShadow::new(send_buffer, DATAGRAM_QUEUE_OVERHEAD),
                gate,
                stats: DatagramOutStats::default(),
            }),
        }
    }

    /// The connection.
    #[must_use]
    pub const fn conn(&self) -> &Conn {
        &self.conn
    }

    /// Sends a media datagram, unless the gate refuses it. Returns whether
    /// it was handed to the transport.
    pub fn send_media(&self, datagram: Bytes) -> bool {
        self.send(datagram, true)
    }

    /// Sends a datagram that is control, not media (a keyframe request):
    /// the gate counts it and never refuses it.
    pub fn send_control(&self, datagram: Bytes) -> bool {
        self.send(datagram, false)
    }

    /// What happened to the datagrams so far.
    #[must_use]
    pub fn stats(&self) -> DatagramOutStats {
        self.state
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .stats
    }

    fn send(&self, datagram: Bytes, media: bool) -> bool {
        let now = now_us();
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        let OutState {
            shadow,
            gate,
            stats,
        } = &mut *state;

        let free = self.conn.datagram_send_buffer_space();
        shadow.observe(free, now, |waited_us| {
            if let Some(gate) = gate.as_mut() {
                gate.on_dequeued(now, Some(waited_us));
            }
        });
        if media
            && let Some(gate) = gate.as_mut()
            && !gate.admit(now)
        {
            stats.refused += 1;
            return false;
        }

        let len = datagram.len();
        if let Some(gate) = gate.as_mut() {
            gate.on_queued(now);
        }
        if self.conn.send_datagram(datagram).is_err() {
            if let Some(gate) = gate.as_mut() {
                gate.on_send_failed();
            }
            stats.failed += 1;
            return false;
        }
        shadow.push(len, now, || {
            stats.evicted += 1;
            if let Some(gate) = gate.as_mut() {
                // Given up without being written: no wait to report.
                gate.on_dequeued(now, None);
            }
        });
        stats.queued += 1;
        true
    }
}
