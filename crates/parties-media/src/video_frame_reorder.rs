//! The reorder buffer for frames that arrive on per-frame streams.
//!
//! Port of `common/include/parties/video_frame_reorder.h` and
//! `common/src/video_frame_reorder.cpp`. The server runs one per published
//! track before it forwards, a viewer one per watched track before it
//! decodes.
//!
//! Per-frame streams complete independently, so frame N+1 can finish before
//! a frame N that lost a packet. The decode path needs frames strictly in
//! `frame_seq` order, so this buffer:
//!
//! - retains bounded startup deltas until the first keyframe establishes
//!   order;
//! - delivers a frame at once when it is the next expected one, then drains
//!   any consecutive held frames;
//! - holds newer complete frames while an older one is missing. The streams
//!   are reliable, so a missing frame is almost always a retransmission
//!   still in flight: the hold scales with the round-trip time of the path
//!   ([`set_rtt`](VideoFrameReorderBuffer::set_rtt)), from `min_hold_ms` up
//!   to `max_hold_ms`;
//! - on timeout, abort of the missing frame, or overflow, reports the gap
//!   once through [`ReorderSink::lost`] so that the owner requests a
//!   keyframe, but keeps holding: whichever of the late frame or a keyframe
//!   arrives first resumes delivery without advancing over broken deltas;
//! - does not report a gap while a newer keyframe is already arriving
//!   ([`on_frame_started`](VideoFrameReorderBuffer::on_frame_started) saw
//!   its header): that keyframe repairs the gap, and a keyframe request
//!   would only force another one;
//! - remembers aborted frames ahead of the chain, so that reaching one
//!   fails fast;
//! - delivers a held keyframe at once: nothing before a keyframe matters;
//! - ignores duplicates and frames older than the last delivered one; a
//!   restarted track, whose counter starts over, needs an explicit
//!   [`reset`](VideoFrameReorderBuffer::reset);
//! - when over its bounds, drops the newest held frames: the oldest ones
//!   are what a late retransmission needs to resume.
//!
//! All comparisons of `frame_seq` are wrap-safe
//! ([`video_seq_newer`], [`video_seq_distance`]).
//!
//! # Allocation
//!
//! A frame that arrives in order is handed to the sink without touching the
//! heap, as in C++. A frame that has to be held goes into a queue that
//! grows to the largest number of frames ever held (at most
//! `max_held_frames + 1` entries) and keeps that capacity; the C++ allocates
//! a map node per held frame and rebuilds the map whenever the chain
//! advances. The list of aborted frames grows to
//! [`MAX_ABORTED_TRACKED`] entries.
//!
//! # Who calls what
//!
//! Not thread-safe, in C++ as here: the owner serialises every call.

use std::collections::VecDeque;

use parties_proto::media::VideoFrameHeader;

use crate::video_common::{video_seq_distance, video_seq_newer};

/// The shortest hold for a missing frame, and the hold while the round-trip
/// time is unknown, in milliseconds: 150
/// (`VideoFrameReorderConfig::min_hold_ms`, `video_frame_reorder.h`).
pub const REORDER_MIN_HOLD_MS: u32 = 150;

/// The longest hold for a missing frame, in milliseconds: 1500
/// (`VideoFrameReorderConfig::max_hold_ms`, `video_frame_reorder.h`).
pub const REORDER_MAX_HOLD_MS: u32 = 1500;

/// How many round trips a missing frame is held for: 3
/// (`VideoFrameReorderConfig::rtt_hold_factor`, `video_frame_reorder.h`).
pub const REORDER_RTT_HOLD_FACTOR: u32 = 3;

/// What is added to the round trips of the hold, in milliseconds: 100
/// (`VideoFrameReorderConfig::hold_extra_ms`, `video_frame_reorder.h`).
pub const REORDER_HOLD_EXTRA_MS: u32 = 100;

/// How many frames may be held: 240
/// (`VideoFrameReorderConfig::max_held_frames`, `video_frame_reorder.h`).
pub const REORDER_MAX_HELD_FRAMES: usize = 240;

/// How many bytes of frames may be held: 8 MiB
/// (`VideoFrameReorderConfig::max_bytes`, `video_frame_reorder.h`).
pub const REORDER_MAX_BYTES: usize = 8 * 1024 * 1024;

/// How many aborted frames ahead of the chain are remembered: 64. The
/// oldest entry makes room for a new one (`MAX_ABORTED_TRACKED`,
/// `video_frame_reorder.cpp`).
pub const MAX_ABORTED_TRACKED: usize = 64;

/// A keyframe stream that has been arriving for this many holds is presumed
/// stuck and no longer keeps keyframe requests quiet: 4 (`4 * hold_us()` in
/// `VideoFrameReorderBuffer::keyframe_in_flight`, `video_frame_reorder.cpp`).
pub const KEYFRAME_IN_FLIGHT_TRUST_HOLDS: i64 = 4;

/// The shortest time a keyframe stream that is arriving is trusted, in
/// microseconds: 2 s (`int64_t{2'000'000}` in
/// `VideoFrameReorderBuffer::keyframe_in_flight`, `video_frame_reorder.cpp`).
pub const KEYFRAME_IN_FLIGHT_TRUST_MIN_US: i64 = 2_000_000;

/// The bounds of a [`VideoFrameReorderBuffer`] (`VideoFrameReorderConfig`,
/// `video_frame_reorder.h`).
///
/// The hold for a missing frame is `rtt_hold_factor x RTT + hold_extra_ms`,
/// clamped to `min_hold_ms..=max_hold_ms`; it is `min_hold_ms` until the
/// round-trip time is known.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct VideoFrameReorderConfig {
    /// The shortest hold, in milliseconds.
    pub min_hold_ms: u32,
    /// The longest hold, in milliseconds. A value below `min_hold_ms` is
    /// raised to it.
    pub max_hold_ms: u32,
    /// How many round trips the hold covers.
    pub rtt_hold_factor: u32,
    /// What is added to the round trips, in milliseconds.
    pub hold_extra_ms: u32,
    /// How many frames may be held; beyond it the newest are dropped. 0 is
    /// raised to 1.
    pub max_held_frames: usize,
    /// How many bytes of frames may be held.
    pub max_bytes: usize,
}

impl Default for VideoFrameReorderConfig {
    fn default() -> Self {
        Self {
            min_hold_ms: REORDER_MIN_HOLD_MS,
            max_hold_ms: REORDER_MAX_HOLD_MS,
            rtt_hold_factor: REORDER_RTT_HOLD_FACTOR,
            hold_extra_ms: REORDER_HOLD_EXTRA_MS,
            max_held_frames: REORDER_MAX_HELD_FRAMES,
            max_bytes: REORDER_MAX_BYTES,
        }
    }
}

/// Where a [`VideoFrameReorderBuffer`] puts what it decides. The C++ takes
/// two callbacks per call (`DeliverFn`, `LostFn`); a sink cannot call back
/// into the buffer, which is borrowed while it runs.
pub trait ReorderSink<F> {
    /// The next frame in decode order, with the header it arrived with.
    fn deliver(&mut self, header: &VideoFrameHeader, frame: F);

    /// The reference chain is broken at `first_missing_seq`: a hold timed
    /// out, the frame's stream was aborted, or the buffer overflowed. No
    /// more deltas are delivered until that frame or a keyframe arrives, so
    /// the owner requests a keyframe.
    ///
    /// Called once per broken chain, and not while a newer keyframe is
    /// already arriving. A gap closed by a keyframe is **not** reported:
    /// the keyframe re-anchors the decoder by itself, and the server
    /// deliberately resumes a throttled viewer at a keyframe, so that is
    /// the normal recovery path.
    fn lost(&mut self, first_missing_seq: u32);
}

/// A complete frame waiting for an older one.
#[derive(Debug)]
struct Held<F> {
    /// `video_seq_distance(frame_seq, base)`, where the base was the last
    /// delivered frame when the key was computed. The queue is sorted by
    /// it. See [`VideoFrameReorderBuffer::rekey`].
    key: i64,
    header: VideoFrameHeader,
    frame: F,
    /// The length of `frame`, as counted in `held_bytes`.
    bytes: usize,
    arrived_us: i64,
}

/// The newest keyframe whose stream started and has not completed.
#[derive(Clone, Copy, Debug)]
struct InflightKeyframe {
    seq: u32,
    since_us: i64,
}

/// The reorder buffer of one video track (`VideoFrameReorderBuffer`,
/// `video_frame_reorder.h`). See the [module documentation](self).
///
/// `F` is the frame as the caller holds it: the whole stream buffer, or
/// whatever the decode or forwarding path expects. The buffer never looks
/// inside; it counts `frame.as_ref().len()` bytes against `max_bytes`.
///
/// Invariants between calls:
///
/// - before the first keyframe, only bounded delta frames are held;
/// - once there is a baseline, every held frame is newer than the last
///   delivered one, and so is every remembered abort;
/// - `held_bytes` is the sum of the held frames' lengths, and both bounds
///   of the configuration hold;
/// - a reported loss implies that a keyframe is awaited (the report is
///   cleared whenever delivery resumes).
#[derive(Debug)]
pub struct VideoFrameReorderBuffer<F> {
    cfg: VideoFrameReorderConfig,
    rtt_us: u32,
    have_last: bool,
    awaiting_keyframe: bool,
    /// `lost` was called for the current recovery.
    loss_reported: bool,
    last_delivered: u32,
    /// Sorted by `key`, oldest first.
    held: VecDeque<Held<F>>,
    held_bytes: usize,
    /// When the wait for the current gap started: the earliest arrival
    /// among the held frames. `None` when nothing is held.
    gap_since_us: Option<i64>,
    inflight_key: Option<InflightKeyframe>,
    /// Aborted frames ahead of the chain; pruned as the chain moves.
    aborted: Vec<u32>,
}

impl<F: AsRef<[u8]>> Default for VideoFrameReorderBuffer<F> {
    /// A buffer with the default bounds.
    fn default() -> Self {
        Self::new(VideoFrameReorderConfig::default())
    }
}

impl<F: AsRef<[u8]>> VideoFrameReorderBuffer<F> {
    /// An empty buffer that waits for a keyframe.
    #[must_use]
    pub fn new(cfg: VideoFrameReorderConfig) -> Self {
        let mut cfg = cfg;
        if cfg.max_held_frames == 0 {
            cfg.max_held_frames = 1;
        }
        if cfg.max_hold_ms < cfg.min_hold_ms {
            cfg.max_hold_ms = cfg.min_hold_ms;
        }
        Self {
            cfg,
            rtt_us: 0,
            have_last: false,
            awaiting_keyframe: true,
            loss_reported: false,
            last_delivered: 0,
            held: VecDeque::new(),
            held_bytes: 0,
            gap_since_us: None,
            inflight_key: None,
            aborted: Vec::new(),
        }
    }

    /// Sets the smoothed round-trip time of the path the frames arrive on,
    /// in microseconds. 0: unknown.
    pub const fn set_rtt(&mut self, rtt_us: u32) {
        self.rtt_us = rtt_us;
    }

    /// The hold for a missing frame at the current round-trip time, in
    /// microseconds.
    #[must_use]
    pub fn hold_us(&self) -> i64 {
        let mut hold = i64::from(self.cfg.min_hold_ms) * 1000;
        if self.rtt_us > 0 {
            let scaled = i64::from(self.rtt_us)
                .saturating_mul(i64::from(self.cfg.rtt_hold_factor))
                .saturating_add(i64::from(self.cfg.hold_extra_ms) * 1000);
            hold = hold.max(scaled);
        }
        hold.min(i64::from(self.cfg.max_hold_ms) * 1000)
    }

    /// The first bytes of a frame's stream arrived, its header: the frame
    /// is on its way. Only keyframes matter here.
    pub fn on_frame_started(&mut self, header: &VideoFrameHeader, now_us: i64) {
        if !header.is_keyframe() {
            return;
        }
        let seq = header.frame_seq;
        if self.have_last && !video_seq_newer(seq, self.last_delivered) {
            return;
        }
        if self
            .inflight_key
            .is_none_or(|key| video_seq_newer(seq, key.seq))
        {
            self.inflight_key = Some(InflightKeyframe {
                seq,
                since_us: now_us,
            });
        }
    }

    /// A complete frame arrived. `header` is the header of `frame`.
    pub fn on_frame(
        &mut self,
        header: &VideoFrameHeader,
        frame: F,
        now_us: i64,
        sink: &mut impl ReorderSink<F>,
    ) {
        let seq = header.frame_seq;

        // Old frames never move the baseline back, keyframes included: a
        // restarted track is announced explicitly and its owner calls
        // `reset`.
        if self.have_last && !video_seq_newer(seq, self.last_delivered) {
            return;
        }

        // A small delta can finish before its much larger first keyframe.
        // Keep those successors without committing a decode baseline:
        // otherwise the delayed keyframe would be discarded as stale.
        if !self.have_last {
            if !header.is_keyframe() {
                if self.held.is_empty() {
                    self.last_delivered = seq;
                }
                if self.hold(header, frame, now_us) {
                    self.bound_held();
                }
                return;
            }
            let mut released = 0_usize;
            self.held.retain(|held| {
                let keep = video_seq_newer(held.header.frame_seq, seq);
                if !keep {
                    released = released.saturating_add(held.bytes);
                }
                keep
            });
            self.held_bytes = self.held_bytes.saturating_sub(released);
            self.have_last = true;
            self.awaiting_keyframe = false;
            self.loss_reported = false;
            self.last_delivered = seq;
            self.aborted.clear();
            self.rekey();
            self.deliver_one(header, frame, sink);
            self.drain(now_us, sink);
            return;
        }

        // The expected next frame: deliver and release anything queued
        // behind it. It also closes a gap that already requested a
        // keyframe: the chain from the last delivered frame is intact, so a
        // late retransmission resumes playback.
        if seq == self.last_delivered.wrapping_add(1) {
            self.awaiting_keyframe = false;
            self.loss_reported = false;
            self.last_delivered = seq;
            self.deliver_one(header, frame, sink);
            self.drain(now_us, sink);
            return;
        }

        // Newer than the expected frame: there is a gap in front of it.
        if header.is_keyframe() {
            // Nothing before a keyframe is needed: throw away every held
            // frame that is not newer than it and resume from it. The gap
            // is not reported: the keyframe re-anchors the decoder by
            // itself, and this is exactly how the server resumes a
            // throttled viewer.
            let key = self.key_for(seq);
            let end = self.held.partition_point(|held| held.key <= key);
            let released = self
                .held
                .drain(..end)
                .fold(0_usize, |sum, held| sum.saturating_add(held.bytes));
            self.held_bytes = self.held_bytes.saturating_sub(released);
            self.awaiting_keyframe = false;
            self.loss_reported = false;
            self.last_delivered = seq;
            self.deliver_one(header, frame, sink);
            self.drain(now_us, sink);
            return;
        }

        // A delta frame behind a gap: hold it until the gap closes or
        // expires.
        let was_empty = self.held.is_empty();
        if !self.hold(header, frame, now_us) {
            return; // a duplicate of a held frame
        }
        if was_empty {
            // The wait for the missing frame starts now.
            self.gap_since_us = Some(now_us);
        }
        if self.over_bounds() {
            self.require_keyframe(now_us, sink);
            self.bound_held();
        } else if self.next_is_aborted() {
            self.require_keyframe(now_us, sink);
        }
    }

    /// The stream that carried `frame_seq` was aborted before it completed:
    /// the frame will never arrive. Enters keyframe recovery when that
    /// breaks the chain.
    pub fn on_frame_aborted(
        &mut self,
        frame_seq: u32,
        now_us: i64,
        sink: &mut impl ReorderSink<F>,
    ) {
        // The keyframe we were counting on is gone: whoever waits on it
        // must ask again.
        let lost_inflight_key = self.inflight_key.is_some_and(|key| key.seq == frame_seq);
        if lost_inflight_key {
            self.inflight_key = None;
        }

        if !self.have_last {
            return; // the owner's keyframe retry covers startup
        }

        if frame_seq == self.last_delivered.wrapping_add(1) {
            // No successor can be decoded without a fresh random-access
            // point.
            self.require_keyframe(now_us, sink);
            if lost_inflight_key {
                self.report_loss(sink);
            }
            return;
        }

        if !video_seq_newer(frame_seq, self.last_delivered) {
            return; // already behind us
        }

        if lost_inflight_key && self.awaiting_keyframe {
            self.report_loss(sink);
        }

        // A held frame cannot be aborted (it completed), but be tolerant.
        let key = self.key_for(frame_seq);
        if let Ok(index) = self.held.binary_search_by_key(&key, |held| held.key) {
            if let Some(held) = self.held.remove(index) {
                self.held_bytes = self.held_bytes.saturating_sub(held.bytes);
            }
            self.gap_since_us = self.earliest_arrival();
            return;
        }
        // Ahead of the chain: remember it, so that reaching it fails at
        // once instead of waiting out the hold.
        if !self.aborted.contains(&frame_seq) {
            if self.aborted.len() >= MAX_ABORTED_TRACKED {
                self.aborted.remove(0);
            }
            self.aborted.push(frame_seq);
        }
    }

    /// The timer-driven give-up for gaps at the tail, where no newer frame
    /// arrives to notice them. Call it periodically; every tick of the
    /// owner is fine.
    pub fn poll(&mut self, now_us: i64, sink: &mut impl ReorderSink<F>) {
        let hold = self.hold_us();
        if !self.have_last {
            let mut released = 0_usize;
            self.held.retain(|held| {
                let keep = now_us.saturating_sub(held.arrived_us) < hold;
                if !keep {
                    released = released.saturating_add(held.bytes);
                }
                keep
            });
            self.held_bytes = self.held_bytes.saturating_sub(released);
            self.gap_since_us = self.earliest_arrival();
            return;
        }
        if self.awaiting_keyframe {
            // The keyframe we stayed quiet for never completed: ask now.
            // Held deltas stay: a recovery keyframe older than them resumes
            // from them (dropping them would break the chain right after
            // that keyframe).
            if !self.loss_reported && !self.keyframe_in_flight(now_us) {
                self.report_loss(sink);
            }
            return;
        }
        if !self.held.is_empty()
            && self
                .gap_since_us
                .is_some_and(|since| now_us.saturating_sub(since) >= hold)
        {
            self.require_keyframe(now_us, sink);
        }
    }

    /// Forgets everything and waits for a keyframe: the watch stopped or
    /// the track restarted. The round-trip time and the bounds stay.
    pub fn reset(&mut self) {
        self.have_last = false;
        self.awaiting_keyframe = true;
        self.loss_reported = false;
        self.last_delivered = 0;
        self.held.clear();
        self.held_bytes = 0;
        self.gap_since_us = None;
        self.inflight_key = None;
        self.aborted.clear();
    }

    /// How many frames are held.
    #[must_use]
    pub fn held_frames(&self) -> usize {
        self.held.len()
    }

    /// How many bytes of frames are held.
    #[must_use]
    pub const fn held_bytes(&self) -> usize {
        self.held_bytes
    }

    /// Whether a keyframe has been delivered since the last reset.
    #[must_use]
    pub const fn has_baseline(&self) -> bool {
        self.have_last
    }

    /// Whether there is no usable reference: the buffer waits for a
    /// keyframe.
    #[must_use]
    pub const fn needs_keyframe(&self) -> bool {
        !self.have_last || self.awaiting_keyframe
    }

    /// Whether a keyframe newer than the last delivered frame is arriving
    /// right now. A keyframe stream that has been arriving for
    /// [`KEYFRAME_IN_FLIGHT_TRUST_HOLDS`] holds, and at least
    /// [`KEYFRAME_IN_FLIGHT_TRUST_MIN_US`], is presumed stuck and no longer
    /// counts, so that the owner asks for another one.
    #[must_use]
    pub fn keyframe_in_flight(&self, now_us: i64) -> bool {
        let Some(key) = self.inflight_key else {
            return false;
        };
        let trust_us = self
            .hold_us()
            .saturating_mul(KEYFRAME_IN_FLIGHT_TRUST_HOLDS)
            .max(KEYFRAME_IN_FLIGHT_TRUST_MIN_US);
        now_us.saturating_sub(key.since_us) < trust_us
    }

    /// Whether the owner should send a keyframe request, again if need be:
    /// one is needed and none is already on its way. The owner paces the
    /// requests.
    #[must_use]
    pub fn should_request_keyframe(&self, now_us: i64) -> bool {
        self.needs_keyframe() && !self.keyframe_in_flight(now_us)
    }

    /// The sequence number of the last frame delivered. Before the first
    /// keyframe it has no meaning.
    #[must_use]
    pub const fn last_delivered(&self) -> u32 {
        self.last_delivered
    }

    /// The position of `seq` relative to the last delivered frame. Held
    /// frames are strictly newer than it once there is a baseline, so they
    /// all lie in the half-range ahead of it and their wrap-safe order is
    /// the order of their keys (1 to 2^31 - 1).
    fn key_for(&self, seq: u32) -> i64 {
        i64::from(video_seq_distance(seq, self.last_delivered))
    }

    /// Computes every key again against the last delivered frame and
    /// restores the order. The base moves whenever the chain advances, so
    /// every operation that advances it ends here. Between two calls the
    /// keys may be stale, which is why [`Self::drain`] matches the held
    /// frames by their sequence numbers and uses the keys for the order
    /// only.
    fn rekey(&mut self) {
        if self.held.is_empty() {
            return;
        }
        let base = self.last_delivered;
        for held in &mut self.held {
            held.key = i64::from(video_seq_distance(held.header.frame_seq, base));
        }
        // Distinct sequence numbers have distinct keys, so an unstable sort
        // is exact; it sorts in place.
        self.held
            .make_contiguous()
            .sort_unstable_by_key(|held| held.key);
    }

    /// Puts a frame among the held ones. `false`: a frame with that
    /// sequence number is already held, and `frame` is dropped.
    fn hold(&mut self, header: &VideoFrameHeader, frame: F, now_us: i64) -> bool {
        let key = self.key_for(header.frame_seq);
        let Err(index) = self.held.binary_search_by_key(&key, |held| held.key) else {
            return false;
        };
        let bytes = frame.as_ref().len();
        self.held_bytes = self.held_bytes.saturating_add(bytes);
        self.held.insert(
            index,
            Held {
                key,
                header: *header,
                frame,
                bytes,
                arrived_us: now_us,
            },
        );
        true
    }

    fn over_bounds(&self) -> bool {
        self.held.len() > self.cfg.max_held_frames || self.held_bytes > self.cfg.max_bytes
    }

    fn earliest_arrival(&self) -> Option<i64> {
        self.held.iter().map(|held| held.arrived_us).min()
    }

    fn next_is_aborted(&self) -> bool {
        self.aborted.contains(&self.last_delivered.wrapping_add(1))
    }

    fn deliver_one(&mut self, header: &VideoFrameHeader, frame: F, sink: &mut impl ReorderSink<F>) {
        // A keyframe in flight that is not newer than this frame is of no
        // use any more.
        if self
            .inflight_key
            .is_some_and(|key| !video_seq_newer(key.seq, header.frame_seq))
        {
            self.inflight_key = None;
        }
        sink.deliver(header, frame);
    }

    /// Delivers the held frames that follow the last delivered one without
    /// a gap, then restores the invariants.
    fn drain(&mut self, now_us: i64, sink: &mut impl ReorderSink<F>) {
        while self
            .held
            .front()
            .is_some_and(|held| held.header.frame_seq == self.last_delivered.wrapping_add(1))
        {
            let Some(held) = self.held.pop_front() else {
                break;
            };
            self.held_bytes = self.held_bytes.saturating_sub(held.bytes);
            self.last_delivered = held.header.frame_seq;
            self.deliver_one(&held.header, held.frame, sink);
        }
        self.rekey();
        self.gap_since_us = self.earliest_arrival();
        let last_delivered = self.last_delivered;
        self.aborted
            .retain(|&seq| video_seq_newer(seq, last_delivered));
        if self.next_is_aborted() {
            self.require_keyframe(now_us, sink);
        }
    }

    fn require_keyframe(&mut self, now_us: i64, sink: &mut impl ReorderSink<F>) {
        if self.awaiting_keyframe {
            return;
        }
        self.awaiting_keyframe = true;
        self.loss_reported = false;
        // A newer keyframe is already arriving: it repairs this gap by
        // itself.
        if !self.keyframe_in_flight(now_us) {
            self.report_loss(sink);
        }
    }

    fn report_loss(&mut self, sink: &mut impl ReorderSink<F>) {
        if self.loss_reported || !self.awaiting_keyframe {
            return;
        }
        self.loss_reported = true;
        sink.lost(self.last_delivered.wrapping_add(1));
    }

    /// Drops held frames until both bounds hold again.
    fn bound_held(&mut self) {
        while self.over_bounds() {
            // Before the first keyframe the newest deltas are the useful
            // ones; after it the oldest are, since a late retransmission
            // resumes from them.
            let victim = if self.have_last {
                self.held.pop_back()
            } else {
                self.held.pop_front()
            };
            let Some(victim) = victim else {
                break;
            };
            self.held_bytes = self.held_bytes.saturating_sub(victim.bytes);
        }
        self.gap_since_us = self.earliest_arrival();
    }
}
