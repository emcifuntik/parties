//! The gate that bounds how long real-time datagrams wait in the
//! transport's datagram send queue.
//!
//! Port of `common/include/parties/datagram_backlog.h` (1.3). It is shared
//! by the client and by the server's per-peer fan-out, and knows no
//! transport.
//!
//! Why it exists: a QUIC stack that keeps every datagram handed to it until
//! it can be written, and writes datagrams ahead of all stream data, lets
//! the queue grow without bound when the congestion window collapses below
//! the offered media rate (heavy loss, bufferbloat, a rebound NAT waiting
//! for path validation). Voice then arrives later and later, and every
//! reliable stream starves behind it: the control stream with mute and
//! deafen updates, video, file transfers. Acknowledgements bypass
//! congestion control, so the connection never times out and nothing
//! recovers on its own.
//!
//! The sender asks [`DatagramSendBacklog::admit`] before each **media**
//! datagram and drops the datagram while the queue is too long or its head
//! has waited too long. To the receiver a drop looks like ordinary packet
//! loss (FEC and concealment in the jitter buffer), and end-to-end latency
//! stays bounded. Bounding the queue alone does not unblock the streams:
//! while the offered media rate exceeds what the path carries, every
//! datagram admitted into an empty queue again goes out first. So once a
//! drop episode has drained the queue, media is held off a little longer
//! and the stream data that waited behind it gets the path.
//!
//! Accounting covers **every** datagram on the connection, media or not:
//!
//! | Call | When |
//! |---|---|
//! | [`on_queued`](DatagramSendBacklog::on_queued) | Before the datagram is handed to the transport |
//! | [`on_send_failed`](DatagramSendBacklog::on_send_failed) | The hand-over failed: nothing was queued |
//! | [`on_dequeued`](DatagramSendBacklog::on_dequeued) | The first indication that takes the datagram out of the queue: written into a packet (with how long it waited), or given up without being written (`None`) |
//!
//! # Who calls what
//!
//! The C++ type is lock-free: its fields are atomics and every member may be
//! called from any thread, the sender and the transport's worker in
//! particular; a race between them only makes the estimate briefly
//! approximate (at worst one extra drop or admission). This port is a plain
//! value with `&mut self` methods. The caller owns it and serialises the
//! calls: one task that owns the connection's datagram path, or a lock
//! around the gate.

/// How many datagrams may be queued before media is refused, on the client:
/// 32 per connection (the default of `DatagramBacklogLimits::max_queued` in
/// `datagram_backlog.h`; `client/src/net_client_msquic.cpp` passes the same
/// value).
pub const DATAGRAM_BACKLOG_MAX_QUEUED_CLIENT: i32 = 32;

/// How many datagrams may be queued before media is refused, on the server:
/// 64 per peer (`Session::dgram_backlog`, `server/include/server/session.h`).
pub const DATAGRAM_BACKLOG_MAX_QUEUED_SERVER: i32 = 64;

/// The longest estimated wait of the oldest queued datagram before media is
/// refused, in microseconds: 200 ms (`DatagramBacklogLimits::max_delay_us`,
/// `datagram_backlog.h`).
pub const DATAGRAM_BACKLOG_MAX_DELAY_US: i64 = 200_000;

/// How long media stays refused after a drop episode has drained the queue,
/// in microseconds: 100 ms (`DatagramBacklogLimits::holdoff_us`,
/// `datagram_backlog.h`).
pub const DATAGRAM_BACKLOG_HOLDOFF_US: i64 = 100_000;

/// The limits of a [`DatagramSendBacklog`] (`DatagramBacklogLimits`,
/// `datagram_backlog.h`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct DatagramBacklogLimits {
    /// Datagrams handed to the transport and not yet written. Media is
    /// refused once this many are queued.
    pub max_queued: i32,
    /// The estimated wait of the oldest queued datagram, in microseconds.
    /// Media is refused once the head has waited this long.
    pub max_delay_us: i64,
    /// How long media is refused after a drop episode has drained the
    /// queue, in microseconds. 0 or less: no holdoff.
    pub holdoff_us: i64,
}

impl DatagramBacklogLimits {
    /// The limits of the client: 32 datagrams, 200 ms, 100 ms holdoff.
    pub const CLIENT: Self = Self {
        max_queued: DATAGRAM_BACKLOG_MAX_QUEUED_CLIENT,
        max_delay_us: DATAGRAM_BACKLOG_MAX_DELAY_US,
        holdoff_us: DATAGRAM_BACKLOG_HOLDOFF_US,
    };

    /// The limits of the server toward one peer: 64 datagrams, 200 ms,
    /// 100 ms holdoff.
    pub const SERVER: Self = Self {
        max_queued: DATAGRAM_BACKLOG_MAX_QUEUED_SERVER,
        max_delay_us: DATAGRAM_BACKLOG_MAX_DELAY_US,
        holdoff_us: DATAGRAM_BACKLOG_HOLDOFF_US,
    };
}

impl Default for DatagramBacklogLimits {
    /// The defaults of the C++ struct, which are [`Self::CLIENT`].
    fn default() -> Self {
        Self::CLIENT
    }
}

/// The admission gate of one connection's datagram send queue
/// (`DatagramSendBacklog`, `datagram_backlog.h`). See the
/// [module documentation](self).
#[derive(Clone, Debug, Default)]
pub struct DatagramSendBacklog {
    limits: DatagramBacklogLimits,
    /// Datagrams handed to the transport and not yet indicated. A caller
    /// that reports more departures than arrivals drives it below zero, as
    /// in C++; everything at or below zero counts as empty.
    queued: i32,
    /// The last dequeue, or the entry into an empty queue.
    last_progress_us: i64,
    /// The wait of the last datagram written.
    last_wait_us: i64,
    /// Media is refused until then. `None`: no holdoff was ever started.
    holdoff_until_us: Option<i64>,
    /// Media was refused since the queue last drained.
    dropping: bool,
    /// Media datagrams refused since construction.
    dropped: u64,
}

impl DatagramSendBacklog {
    /// A gate with the given limits and an empty queue.
    #[must_use]
    pub const fn new(limits: DatagramBacklogLimits) -> Self {
        Self {
            limits,
            queued: 0,
            last_progress_us: 0,
            last_wait_us: 0,
            holdoff_until_us: None,
            dropping: false,
            dropped: 0,
        }
    }

    /// Whether one more media datagram may be queued at `now_us`. A refusal
    /// is counted in [`dropped`](Self::dropped).
    #[must_use = "a refused datagram must be dropped, not sent"]
    pub fn admit(&mut self, now_us: i64) -> bool {
        if self.holdoff_until_us.is_some_and(|until| now_us < until) {
            return self.refuse();
        }
        if self.queued <= 0 {
            // First chance after a drop episode emptied the queue: give the
            // stream data that waited behind it the path before media
            // competes for it again.
            let was_dropping = core::mem::replace(&mut self.dropping, false);
            if was_dropping && self.limits.holdoff_us > 0 {
                self.holdoff_until_us = Some(now_us.saturating_add(self.limits.holdoff_us));
                return self.refuse();
            }
            return true;
        }
        if self.queued < self.limits.max_queued
            && self.head_wait_us(now_us) < self.limits.max_delay_us
        {
            // Recovered without draining (a burst hit the count cap, for
            // example): the path kept up, no holdoff needed.
            self.dropping = false;
            return true;
        }
        self.dropping = true;
        self.refuse()
    }

    /// A datagram, media or not, is about to be handed to the transport.
    pub fn on_queued(&mut self, now_us: i64) {
        // Entering an empty queue makes this datagram the head: its wait
        // starts now and the previous busy period's wait no longer applies.
        if self.queued <= 0 {
            self.last_progress_us = now_us;
            self.last_wait_us = 0;
        }
        self.queued = self.queued.wrapping_add(1);
    }

    /// The hand-over announced with [`on_queued`](Self::on_queued) failed:
    /// nothing was queued.
    pub fn on_send_failed(&mut self) {
        self.leave();
    }

    /// A datagram left the queue at `now_us`: written into a packet after
    /// waiting `Some(waited_us)`, or given up without being written
    /// (`None`; a cancel, for example). A negative wait is no sample
    /// either, which is how the C++ caller spells `None`.
    pub fn on_dequeued(&mut self, now_us: i64, waited_us: Option<i64>) {
        self.last_progress_us = now_us;
        if let Some(waited_us) = waited_us
            && waited_us >= 0
        {
            self.last_wait_us = waited_us;
        }
        self.leave();
    }

    /// The connection is gone: the transport has indicated, or will never
    /// indicate, every datagram it held. Keeps [`dropped`](Self::dropped),
    /// which is cumulative.
    pub fn reset(&mut self) {
        self.queued = 0;
        self.last_progress_us = 0;
        self.last_wait_us = 0;
        self.holdoff_until_us = None;
        self.dropping = false;
    }

    /// Datagrams handed to the transport and not yet indicated.
    #[must_use]
    pub const fn queued(&self) -> i32 {
        self.queued
    }

    /// A lower bound on how long the oldest queued datagram has been
    /// waiting, in microseconds: the wait of the last one written, or the
    /// time since the queue last made progress (a stalled queue reports no
    /// departure at all). 0 when the queue is empty.
    #[must_use]
    pub fn head_wait_us(&self, now_us: i64) -> i64 {
        if self.queued <= 0 {
            return 0;
        }
        let stalled = now_us.saturating_sub(self.last_progress_us);
        self.last_wait_us.max(stalled)
    }

    /// Media datagrams refused by [`admit`](Self::admit) since construction.
    #[must_use]
    pub const fn dropped(&self) -> u64 {
        self.dropped
    }

    /// The limits the gate was built with.
    #[must_use]
    pub const fn limits(&self) -> &DatagramBacklogLimits {
        &self.limits
    }

    fn refuse(&mut self) -> bool {
        self.dropped = self.dropped.wrapping_add(1);
        false
    }

    fn leave(&mut self) {
        // The queue drained: whatever congestion made it wait is over.
        if self.queued <= 1 {
            self.last_wait_us = 0;
        }
        self.queued = self.queued.wrapping_sub(1);
    }
}
