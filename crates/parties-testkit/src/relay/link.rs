//! One direction of an impaired link, as a state machine without sockets.
//!
//! Port of `LinkImpairment` and `ImpairedRelay::Direction`
//! (`tests/net_impairment.h`). A packet that enters a direction passes, in
//! this order:
//!
//! 1. an outage, which drops everything while it lasts;
//! 2. bursty loss (Gilbert-Elliott: a "bad" state that is entered and left
//!    with fixed probabilities per packet, and its own loss rate inside);
//! 3. random loss, independent per packet;
//! 4. a bandwidth cap: a token bucket that drains a drop-tail queue;
//! 5. a delay line: a fixed one-way delay plus uniform jitter, which
//!    reorders packets.
//!
//! Time is an argument, in microseconds of any monotonic clock, and the
//! random numbers come from a generator seeded by the caller: the same
//! packets at the same times take the same path through a [`LinkModel`].

use core::cmp::Ordering;
use core::time::Duration;
use std::collections::{BinaryHeap, VecDeque};

/// The drop-tail queue in front of the bandwidth cap unless a scenario sets
/// another, in bytes: 256 KiB (`LinkImpairment::queue_bytes`,
/// `net_impairment.h`).
pub const DEFAULT_QUEUE_BYTES: usize = 256 * 1024;

/// The smallest depth of the token bucket, in bytes: two full packets
/// (`std::max(3000.0, ...)` in `Direction::pump`, `net_impairment.h`).
pub const MIN_BURST_BYTES: f64 = 3000.0;

/// The depth of the token bucket in seconds of the rate, where that is more
/// than [`MIN_BURST_BYTES`]: 5 ms (`net_impairment.h`).
pub const BURST_SECONDS: f64 = 0.005;

/// How many packets the delay line holds. A packet that arrives at a full
/// line is dropped and counted in [`DirectionStats::overflow_drops`]. At
/// the largest delay of the scenarios (150 ms) this is a rate of several
/// gigabits per second, so a scenario never reaches it.
pub const MAX_DELAYED_PACKETS: usize = 65_536;

/// A time during which a direction carries nothing.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Outage {
    /// How long after the impairment was set the outage begins.
    pub starts_after: Duration,
    /// How long it lasts.
    pub lasts: Duration,
}

/// What one direction of a link does to packets (`LinkImpairment`,
/// `net_impairment.h`). The default does nothing.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LinkImpairment {
    /// Random loss: the probability that a packet is dropped, 0 to 1.
    pub loss: f64,
    /// Bursty loss: the probability per packet to enter the bad state. 0
    /// turns bursty loss off.
    pub burst_enter: f64,
    /// Bursty loss: the probability per packet to leave the bad state.
    pub burst_leave: f64,
    /// Bursty loss: the probability that a packet is dropped while in the
    /// bad state.
    pub burst_loss: f64,
    /// The one-way delay, in milliseconds.
    pub delay_ms: u32,
    /// Extra delay, uniform between 0 and this many milliseconds, drawn per
    /// packet: it reorders packets.
    pub jitter_ms: u32,
    /// The bandwidth cap in bits per second. 0 means no cap.
    pub rate_bps: f64,
    /// The drop-tail queue in front of the cap, in bytes.
    pub queue_bytes: usize,
    /// The depth of the cap's token bucket, in bytes. `None` is the rule of
    /// `net_impairment.h`: 5 ms of the rate, at least 3000 bytes.
    pub burst_bytes: Option<f64>,
    /// A time during which nothing passes, counted from the moment this
    /// impairment is set. Not in `net_impairment.h`: the C++ tests have no
    /// scenario with an outage.
    pub outage: Option<Outage>,
}

impl Default for LinkImpairment {
    fn default() -> Self {
        Self::NONE
    }
}

impl LinkImpairment {
    /// A link that does nothing to packets.
    pub const NONE: Self = Self {
        loss: 0.0,
        burst_enter: 0.0,
        burst_leave: 0.0,
        burst_loss: 0.0,
        delay_ms: 0,
        jitter_ms: 0,
        rate_bps: 0.0,
        queue_bytes: DEFAULT_QUEUE_BYTES,
        burst_bytes: None,
        outage: None,
    };

    /// Loss, delay, jitter and a bandwidth cap, with 200 ms of drop-tail
    /// queue in front of the cap: `impair` of
    /// `tests/video_network_test.cpp`.
    #[must_use]
    pub fn impair(loss: f64, delay_ms: u32, jitter_ms: u32, rate_bps: f64) -> Self {
        let mut link = Self {
            loss,
            delay_ms,
            jitter_ms,
            rate_bps,
            ..Self::NONE
        };
        if rate_bps > 0.0 {
            // Truncation is the C++ conversion.
            link.queue_bytes = (rate_bps / 8.0 * 0.2) as usize;
        }
        link
    }

    /// Bursts of loss: about one burst per 100 packets, about 7 packets
    /// long, 80 % loss inside, and 0.5 % random loss besides: `bursty` of
    /// `tests/video_network_test.cpp`.
    #[must_use]
    pub const fn bursty(delay_ms: u32) -> Self {
        Self {
            delay_ms,
            burst_enter: 0.01,
            burst_leave: 0.15,
            burst_loss: 0.8,
            loss: 0.005,
            ..Self::NONE
        }
    }

    /// The same link with an outage.
    #[must_use]
    pub const fn with_outage(mut self, outage: Outage) -> Self {
        self.outage = Some(outage);
        self
    }
}

/// What a direction did with the packets it was given (`DirectionStats`,
/// `net_impairment.h`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct DirectionStats {
    /// Packets that entered the direction.
    pub offered: u64,
    /// Packets that left it toward the receiver.
    pub forwarded: u64,
    /// Bytes that left it toward the receiver.
    pub forwarded_bytes: u64,
    /// Packets dropped by random loss.
    pub random_drops: u64,
    /// Packets dropped in the bad state of bursty loss.
    pub burst_drops: u64,
    /// Packets that found the queue in front of the cap full.
    pub queue_drops: u64,
    /// Packets dropped by an outage.
    pub outage_drops: u64,
    /// Packets that found the delay line full.
    pub overflow_drops: u64,
}

impl DirectionStats {
    /// Every packet the direction dropped.
    #[must_use]
    pub const fn dropped(&self) -> u64 {
        self.random_drops
            + self.burst_drops
            + self.queue_drops
            + self.outage_drops
            + self.overflow_drops
    }
}

/// A small deterministic random-number generator (xoshiro256++ seeded with
/// SplitMix64). The C++ relay uses `std::mt19937_64`; the sequence differs,
/// the distribution does not.
#[derive(Clone, Debug)]
pub struct LinkRng {
    state: [u64; 4],
}

impl LinkRng {
    /// A generator whose sequence depends only on `seed`.
    #[must_use]
    pub fn new(seed: u64) -> Self {
        let mut z = seed;
        let mut next = || {
            z = z.wrapping_add(0x9E37_79B9_7F4A_7C15);
            let mut x = z;
            x = (x ^ (x >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
            x = (x ^ (x >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
            x ^ (x >> 31)
        };
        Self {
            state: [next(), next(), next(), next()],
        }
    }

    /// The next 64 random bits.
    pub const fn next_u64(&mut self) -> u64 {
        let [s0, s1, s2, s3] = self.state;
        let result = s0.wrapping_add(s3).rotate_left(23).wrapping_add(s0);
        let t = s1 << 17;
        let s2 = s2 ^ s0;
        let s3 = s3 ^ s1;
        let s1 = s1 ^ s2;
        let s0 = s0 ^ s3;
        self.state = [s0, s1, s2 ^ t, s3.rotate_left(45)];
        result
    }

    /// A number that is uniform in `0.0..1.0`.
    pub const fn uniform(&mut self) -> f64 {
        // The top 53 bits: every value is exact in a double.
        (self.next_u64() >> 11) as f64 / (1u64 << 53) as f64
    }
}

/// A packet in the delay line.
#[derive(Debug)]
struct Delayed {
    release_us: i64,
    /// First in, first out among equal release times.
    order: u64,
    packet: Vec<u8>,
}

impl PartialEq for Delayed {
    fn eq(&self, other: &Self) -> bool {
        self.release_us == other.release_us && self.order == other.order
    }
}

impl Eq for Delayed {}

impl PartialOrd for Delayed {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for Delayed {
    /// Reversed: the heap gives the earliest release first.
    fn cmp(&self, other: &Self) -> Ordering {
        (other.release_us, other.order).cmp(&(self.release_us, self.order))
    }
}

/// One direction of an impaired link (`ImpairedRelay::Direction`,
/// `net_impairment.h`). See the [module documentation](self).
#[derive(Debug)]
pub struct LinkModel {
    cfg: LinkImpairment,
    /// When `cfg` was set: outages count from here. `None` until the first
    /// packet or pump after a change.
    cfg_since_us: Option<i64>,
    stats: DirectionStats,
    rng: LinkRng,
    bad_state: bool,
    /// The drop-tail queue in front of the cap; at most `cfg.queue_bytes`.
    rate_queue: VecDeque<Vec<u8>>,
    rate_queued: usize,
    tokens: f64,
    /// The last refill of the bucket. `None`: the bucket was not used yet.
    tokens_at_us: Option<i64>,
    /// The delay line, after the cap; at most [`MAX_DELAYED_PACKETS`].
    delay: BinaryHeap<Delayed>,
    order: u64,
}

impl LinkModel {
    /// A direction that does nothing to packets yet.
    #[must_use]
    pub fn new(seed: u64) -> Self {
        Self {
            cfg: LinkImpairment::NONE,
            cfg_since_us: None,
            stats: DirectionStats::default(),
            rng: LinkRng::new(seed),
            bad_state: false,
            rate_queue: VecDeque::new(),
            rate_queued: 0,
            tokens: 0.0,
            tokens_at_us: None,
            delay: BinaryHeap::new(),
            order: 0,
        }
    }

    /// Changes what the direction does. Packets that are already queued or
    /// delayed keep their place; a cap that is removed releases its queue
    /// at the next [`pump`](Self::pump).
    pub const fn set(&mut self, cfg: LinkImpairment) {
        self.cfg = cfg;
        self.cfg_since_us = None;
    }

    /// What the direction does now.
    #[must_use]
    pub const fn impairment(&self) -> &LinkImpairment {
        &self.cfg
    }

    /// What the direction did so far.
    #[must_use]
    pub const fn stats(&self) -> DirectionStats {
        self.stats
    }

    /// Bytes waiting in front of the cap.
    #[must_use]
    pub const fn queued_bytes(&self) -> usize {
        self.rate_queued
    }

    /// Whether an outage is in force at `now_us`.
    fn in_outage(&mut self, now_us: i64) -> bool {
        let since_us = *self.cfg_since_us.get_or_insert(now_us);
        let Some(outage) = self.cfg.outage else {
            return false;
        };
        let elapsed = now_us.saturating_sub(since_us);
        let starts = i64::try_from(outage.starts_after.as_micros()).unwrap_or(i64::MAX);
        let lasts = i64::try_from(outage.lasts.as_micros()).unwrap_or(i64::MAX);
        elapsed >= starts && elapsed < starts.saturating_add(lasts)
    }

    /// A packet entered this direction at `now_us`.
    pub fn ingest(&mut self, packet: &[u8], now_us: i64) {
        self.stats.offered += 1;
        if self.in_outage(now_us) {
            self.stats.outage_drops += 1;
            return;
        }
        if self.cfg.burst_enter > 0.0 {
            let flip = if self.bad_state {
                self.rng.uniform() < self.cfg.burst_leave
            } else {
                self.rng.uniform() < self.cfg.burst_enter
            };
            if flip {
                self.bad_state = !self.bad_state;
            }
            if self.bad_state && self.rng.uniform() < self.cfg.burst_loss {
                self.stats.burst_drops += 1;
                return;
            }
        }
        if self.cfg.loss > 0.0 && self.rng.uniform() < self.cfg.loss {
            self.stats.random_drops += 1;
            return;
        }
        if self.cfg.rate_bps > 0.0 {
            if self.rate_queued + packet.len() > self.cfg.queue_bytes {
                self.stats.queue_drops += 1;
                return;
            }
            self.rate_queued += packet.len();
            self.rate_queue.push_back(packet.to_vec());
            return;
        }
        self.schedule(packet.to_vec(), now_us);
    }

    /// Puts a packet into the delay line.
    fn schedule(&mut self, packet: Vec<u8>, now_us: i64) {
        if self.delay.len() >= MAX_DELAYED_PACKETS {
            self.stats.overflow_drops += 1;
            return;
        }
        let mut release_us = now_us.saturating_add(i64::from(self.cfg.delay_ms) * 1000);
        if self.cfg.jitter_ms > 0 {
            // Truncation is the C++ conversion.
            let jitter = (self.rng.uniform() * f64::from(self.cfg.jitter_ms) * 1000.0) as i64;
            release_us = release_us.saturating_add(jitter);
        }
        self.delay.push(Delayed {
            release_us,
            order: self.order,
            packet,
        });
        self.order = self.order.wrapping_add(1);
    }

    /// Moves time to `now_us`: refills the token bucket, lets queued
    /// packets through the cap, and hands every packet whose delay is over
    /// to `send`, in the order of their release.
    pub fn pump(&mut self, now_us: i64, mut send: impl FnMut(&[u8])) {
        if self.cfg.rate_bps > 0.0 {
            let burst = self
                .cfg
                .burst_bytes
                .unwrap_or_else(|| MIN_BURST_BYTES.max(self.cfg.rate_bps / 8.0 * BURST_SECONDS));
            let tokens_at_us = *self.tokens_at_us.get_or_insert(now_us);
            // Exact up to 2^53 microseconds.
            let elapsed = now_us.saturating_sub(tokens_at_us) as f64;
            self.tokens = burst.min(self.tokens + elapsed * self.cfg.rate_bps / 8e6);
            self.tokens_at_us = Some(now_us);
            while let Some(front) = self.rate_queue.front() {
                // Exact: a packet is far shorter than 2^53 bytes.
                let len = front.len() as f64;
                if self.tokens < len {
                    break;
                }
                self.tokens -= len;
                if let Some(packet) = self.rate_queue.pop_front() {
                    self.rate_queued -= packet.len();
                    self.schedule(packet, now_us);
                }
            }
        } else {
            // The cap was removed while packets were queued: release them.
            while let Some(packet) = self.rate_queue.pop_front() {
                self.rate_queued -= packet.len();
                self.schedule(packet, now_us);
            }
            self.tokens_at_us = None;
        }
        while self
            .delay
            .peek()
            .is_some_and(|next| next.release_us <= now_us)
        {
            if let Some(next) = self.delay.pop() {
                send(&next.packet);
                self.stats.forwarded += 1;
                self.stats.forwarded_bytes += next.packet.len() as u64;
            }
        }
    }

    /// When the next packet leaves the delay line, if one is in it. Packets
    /// waiting in front of the cap have no time yet.
    #[must_use]
    pub fn next_release_us(&self) -> Option<i64> {
        self.delay.peek().map(|next| next.release_us)
    }
}
