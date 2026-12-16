//! The viewer side of the per-frame video streams: one
//! [`VideoFrameReorderBuffer`] per watched track, the pacing of keyframe
//! requests, and the playout queue.
//!
//! Port of `common/include/parties/video_receive_router.h` and
//! `common/src/video_receive_router.cpp`.
//!
//! **Lifecycle.** A track is [`open`](VideoReceiveRouter::open) when the
//! viewer starts watching it and [`close`](VideoReceiveRouter::close)d when
//! it stops. Frames of a track that is not open are dropped, so a buffer
//! can never outlive its watch and greet a restarted track, whose frame
//! counter starts over, with an old baseline.
//!
//! **Keyframe requests** are paced per track: a request goes out at most
//! every `backoff`, which starts at `base_backoff_ms` and doubles up to
//! `max_backoff_ms` while the track stays broken, and drops back once a
//! keyframe is delivered. Nothing is requested while a newer keyframe is
//! already arriving (its stream header was seen). Under heavy loss a big
//! keyframe can take several round trips: asking again every 500 ms would
//! force a new keyframe for every viewer before the previous one ever
//! landed.
//!
//! **Playout.** Frames leave the reorder buffer in decode order. With
//! `playout` on, each gets the time its [`VideoPlayoutClock`] picks (capture
//! spacing behind a jitter-sized delay) and waits in a queue until
//! [`poll_playout`](VideoReceiveRouter::poll_playout) finds it due. With
//! `playout` off, frames go to the sink at once.
//!
//! # 1.4 and 2.0
//!
//! The C++ names a stream by a `uint32_t` that packs the source into the
//! top bits of the publisher's user id. 2.0 has a [`TrackId`] per published
//! track, which is what the router is keyed by.
//!
//! The C++ `on_frame` takes the frame buffer and parses the 14-byte header
//! from its start, dropping a buffer too short to hold one. Here the caller
//! has decoded the stream header already (it had to, to learn the track)
//! and passes it; the frame is whatever the decode path expects, and the
//! router never looks inside.
//!
//! # Who calls what
//!
//! The C++ router is called from three threads and owns a fourth:
//!
//! | Thread | C++ calls |
//! |---|---|
//! | Transport | `on_frame_started`, `on_frame`, `on_frame_aborted` |
//! | Main | `open`, `close`, `close_all`, `set_rtt`, `tick`, `stats` |
//! | Any | `request_keyframe` |
//! | Its own playout thread | Sleeps until the next frame is due, then calls `deliver` |
//!
//! It guards its state with three mutexes (buffers, pacing, playout queue)
//! and reads the clock itself in the playout thread. None of that is here:
//! the router is a plain value with `&mut self` methods, and every time is
//! an argument. The caller owns it in one task, or puts it behind one lock,
//! and drives the playout: call
//! [`poll_playout`](VideoReceiveRouter::poll_playout) after `on_frame` and
//! again when the time it returned has come.
//!
//! A sink runs while the router is borrowed, so it cannot call back into
//! it. The C++ allows one such call, `request_keyframe` from `deliver`; the
//! owner makes it after the call into the router has returned.
//!
//! # Allocation
//!
//! With `playout` off, a frame that arrives in order goes through without
//! touching the heap. With it on, the frame enters the track's playout
//! queue, which grows to the largest backlog seen and keeps that capacity,
//! and the clock's history does the same. `open` allocates the track's
//! state; the first keyframe request of a track allocates its pacing entry.
//! `tick` allocates nothing (the C++ collects the candidates in a vector on
//! every tick).

use std::collections::{BTreeMap, VecDeque};

use parties_proto::ids::TrackId;
use parties_proto::media::VideoFrameHeader;

use crate::video_frame_reorder::{ReorderSink, VideoFrameReorderBuffer, VideoFrameReorderConfig};
use crate::video_playout::{VideoPlayoutClock, VideoPlayoutConfig};

/// The wait before the second keyframe request of a broken track, and
/// after `open` before the first, in milliseconds: 500
/// (`VideoReceiveRouterConfig::base_backoff_ms`, `video_receive_router.h`).
pub const KEYFRAME_REQUEST_BASE_BACKOFF_MS: u32 = 500;

/// The longest wait between two keyframe requests of a broken track, in
/// milliseconds: 4000 (`VideoReceiveRouterConfig::max_backoff_ms`,
/// `video_receive_router.h`).
pub const KEYFRAME_REQUEST_MAX_BACKOFF_MS: u32 = 4000;

/// A track whose playout queue grows past this many frames plays its
/// oldest frames at once: the clock is off, the sender's capture clock
/// jumped for example (`MAX_PENDING_FRAMES`, `video_receive_router.cpp`).
pub const MAX_PENDING_FRAMES: usize = 64;

/// The settings of a [`VideoReceiveRouter`] (`VideoReceiveRouterConfig`,
/// `video_receive_router.h`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct VideoReceiveRouterConfig {
    /// The bounds of each track's reorder buffer.
    pub reorder: VideoFrameReorderConfig,
    /// The first wait between keyframe requests, in milliseconds. 0 is
    /// raised to 1.
    pub base_backoff_ms: u32,
    /// The longest wait between keyframe requests, in milliseconds. A value
    /// below `base_backoff_ms` is raised to it.
    pub max_backoff_ms: u32,
    /// `true`: frames wait in the playout queue for the time their clock
    /// picks. `false`: frames go to the sink at once, unpaced.
    pub playout: bool,
    /// The settings of each track's playout clock.
    pub playout_clock: VideoPlayoutConfig,
}

impl Default for VideoReceiveRouterConfig {
    fn default() -> Self {
        Self {
            reorder: VideoFrameReorderConfig::default(),
            base_backoff_ms: KEYFRAME_REQUEST_BASE_BACKOFF_MS,
            max_backoff_ms: KEYFRAME_REQUEST_MAX_BACKOFF_MS,
            playout: true,
            playout_clock: VideoPlayoutConfig::default(),
        }
    }
}

/// Where a [`VideoReceiveRouter`] puts what it decides. The C++ takes two
/// callbacks at construction (`DeliverFn`, `SendRequestFn`).
pub trait VideoReceiveSink<F> {
    /// A frame of `track`, in decode order, to hand to the decoder now.
    fn deliver(&mut self, track: TrackId, header: &VideoFrameHeader, frame: F);

    /// Put a keyframe request for `track` on the wire. It is already paced.
    fn send_keyframe_request(&mut self, track: TrackId);
}

/// The counters of one track (`VideoReceiveRouter::Stats`,
/// `video_receive_router.h`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct VideoReceiveStats {
    /// Frames that left the reorder buffer since the track was opened.
    pub frames_delivered: u64,
    /// Keyframes among them.
    pub keyframes_delivered: u64,
    /// Keyframe requests put on the wire.
    pub requests_sent: u64,
    /// Keyframe requests suppressed by the backoff.
    pub requests_paced: u64,
    /// The current jitter cushion of the playout clock, in microseconds.
    pub playout_delay_us: i64,
    /// The jitter the playout clock measured over its window, in
    /// microseconds: what the cushion follows
    /// ([`VideoPlayoutClock::jitter_us`]).
    pub jitter_us: i64,
}

/// The pacing of one track's keyframe requests, with its two counters.
#[derive(Clone, Copy, Debug, Default)]
struct Pacing {
    /// No request before then. `None`: the next one goes out.
    next_us: Option<i64>,
    /// The wait after the next request. 0: not started, the base applies.
    backoff_us: i64,
    requests_sent: u64,
    requests_paced: u64,
}

/// What an open track owns, besides its playout queue.
#[derive(Debug)]
struct StreamState<F> {
    buffer: VideoFrameReorderBuffer<F>,
    clock: VideoPlayoutClock,
    frames_delivered: u64,
    keyframes_delivered: u64,
    playout_delay_us: i64,
    jitter_us: i64,
}

/// A frame that left the reorder buffer and waits for its playout time.
#[derive(Debug)]
struct Pending<F> {
    at_us: i64,
    header: VideoFrameHeader,
    frame: F,
}

/// The receive side of every video track a viewer watches
/// (`VideoReceiveRouter`, `video_receive_router.h`). See the
/// [module documentation](self).
///
/// `F` is the frame as the caller holds it; see
/// [`VideoFrameReorderBuffer`].
#[derive(Debug)]
pub struct VideoReceiveRouter<F> {
    cfg: VideoReceiveRouterConfig,
    streams: BTreeMap<TrackId, StreamState<F>>,
    rtt_us: u32,
    /// Kept apart from `streams`, as in C++: a request for a track that is
    /// not open is paced too, and its entry lives until the track is
    /// opened or closed.
    pacing: BTreeMap<TrackId, Pacing>,
    /// The playout queues, per track in decode order. Kept apart from
    /// `streams`, as in C++: opening a track again replaces its state and
    /// leaves its queue.
    pending: BTreeMap<TrackId, VecDeque<Pending<F>>>,
}

impl<F: AsRef<[u8]>> Default for VideoReceiveRouter<F> {
    /// A router with the default settings.
    fn default() -> Self {
        Self::new(VideoReceiveRouterConfig::default())
    }
}

impl<F: AsRef<[u8]>> VideoReceiveRouter<F> {
    /// A router that watches nothing.
    #[must_use]
    pub fn new(cfg: VideoReceiveRouterConfig) -> Self {
        let mut cfg = cfg;
        if cfg.base_backoff_ms == 0 {
            cfg.base_backoff_ms = 1;
        }
        if cfg.max_backoff_ms < cfg.base_backoff_ms {
            cfg.max_backoff_ms = cfg.base_backoff_ms;
        }
        Self {
            cfg,
            streams: BTreeMap::new(),
            rtt_us: 0,
            pacing: BTreeMap::new(),
            pending: BTreeMap::new(),
        }
    }

    // -- Watch lifecycle ----------------------------------------------------

    /// Starts watching `track`, or starts over: a track that is already
    /// open gets a new reorder buffer, clock and counters.
    ///
    /// With `Some(now_us)`, the first keyframe request waits one base
    /// backoff: subscribing already makes the server ask the publisher for
    /// a keyframe. With `None` the first request goes out as soon as one is
    /// wanted. (The C++ takes `now_us = 0` for `None`.)
    ///
    /// Frames of the track that already wait for playout stay queued, as in
    /// C++; only [`close`](Self::close) drops them.
    pub fn open(&mut self, track: TrackId, now_us: Option<i64>) {
        let mut buffer = VideoFrameReorderBuffer::new(self.cfg.reorder);
        buffer.set_rtt(self.rtt_us);
        self.streams.insert(
            track,
            StreamState {
                buffer,
                clock: VideoPlayoutClock::new(self.cfg.playout_clock),
                frames_delivered: 0,
                keyframes_delivered: 0,
                playout_delay_us: 0,
                jitter_us: 0,
            },
        );
        self.pacing.remove(&track);
        if let Some(now_us) = now_us {
            let backoff_us = base_backoff_us(&self.cfg);
            self.pacing.insert(
                track,
                Pacing {
                    next_us: Some(now_us.saturating_add(backoff_us)),
                    backoff_us,
                    requests_sent: 0,
                    requests_paced: 0,
                },
            );
        }
    }

    /// Stops watching `track`: drops its reorder buffer, the frames queued
    /// for playout and its pacing.
    pub fn close(&mut self, track: TrackId) {
        self.streams.remove(&track);
        self.pending.remove(&track);
        self.pacing.remove(&track);
    }

    /// Stops watching every track.
    pub fn close_all(&mut self) {
        self.streams.clear();
        self.pending.clear();
        self.pacing.clear();
    }

    /// Whether `track` is being watched.
    #[must_use]
    pub fn is_open(&self, track: TrackId) -> bool {
        self.streams.contains_key(&track)
    }

    /// Sets the smoothed round-trip time of the connection the frames
    /// arrive on, in microseconds. 0: unknown. It scales the hold of every
    /// reorder buffer, those of tracks opened later included.
    pub fn set_rtt(&mut self, rtt_us: u32) {
        self.rtt_us = rtt_us;
        for state in self.streams.values_mut() {
            state.buffer.set_rtt(rtt_us);
        }
    }

    // -- Transport events -----------------------------------------------------

    /// The header of a frame's stream arrived: the frame is on its way.
    pub fn on_frame_started(&mut self, track: TrackId, header: &VideoFrameHeader, now_us: i64) {
        if let Some(state) = self.streams.get_mut(&track) {
            state.buffer.on_frame_started(header, now_us);
        }
    }

    /// A complete frame arrived. Dropped when `track` is not open.
    pub fn on_frame(
        &mut self,
        track: TrackId,
        header: &VideoFrameHeader,
        frame: F,
        now_us: i64,
        sink: &mut impl VideoReceiveSink<F>,
    ) {
        let Some(state) = self.streams.get_mut(&track) else {
            return; // not watching (any more): drop
        };
        let (buffer, mut output) = output_of(
            state,
            &self.cfg,
            &mut self.pacing,
            &mut self.pending,
            track,
            now_us,
            sink,
        );
        buffer.on_frame(header, frame, now_us, &mut output);
    }

    /// A frame's stream was aborted before it completed. `frame_seq` is
    /// `None` when the stream died before its header arrived: which frame
    /// is gone is unknown then, and only a keyframe can help.
    pub fn on_frame_aborted(
        &mut self,
        track: TrackId,
        frame_seq: Option<u32>,
        now_us: i64,
        sink: &mut impl VideoReceiveSink<F>,
    ) {
        let Some(state) = self.streams.get_mut(&track) else {
            return;
        };
        if let Some(frame_seq) = frame_seq {
            let (buffer, mut output) = output_of(
                state,
                &self.cfg,
                &mut self.pacing,
                &mut self.pending,
                track,
                now_us,
                sink,
            );
            buffer.on_frame_aborted(frame_seq, now_us, &mut output);
            return;
        }
        // Which frame died is unknown: unless a keyframe is already
        // arriving, only a fresh one is certain to repair it.
        if state.buffer.keyframe_in_flight(now_us) {
            return;
        }
        request_keyframe(&mut self.pacing, &self.cfg, track, now_us, sink);
    }

    // -- Keyframe requests ----------------------------------------------------

    /// A consumer of `track`, the decoder, lost its reference: ask for a
    /// keyframe, paced like every other request.
    ///
    /// As in C++, the track need not be open: the request is paced and sent
    /// all the same, and its pacing is remembered until the track is opened
    /// or closed. Ask only for tracks that are watched.
    pub fn request_keyframe(
        &mut self,
        track: TrackId,
        now_us: i64,
        sink: &mut impl VideoReceiveSink<F>,
    ) {
        request_keyframe(&mut self.pacing, &self.cfg, track, now_us, sink);
    }

    /// Expires the gaps of the reorder buffers and sends keyframe requests,
    /// paced, for every open track that still needs one. Call it
    /// periodically.
    ///
    /// `decoder_needs_keyframe` adds tracks whose decoder waits for a
    /// keyframe that the buffer has already delivered past, after a decode
    /// discontinuity for example. It is asked only about tracks the buffer
    /// is content with and that have no keyframe arriving. Pass `|_| false`
    /// when there is nothing to add.
    pub fn tick(
        &mut self,
        now_us: i64,
        mut decoder_needs_keyframe: impl FnMut(TrackId) -> bool,
        sink: &mut impl VideoReceiveSink<F>,
    ) {
        // First the gaps of every track, then the requests of every track:
        // the order of the C++, which collects the candidates in between.
        for (&track, state) in &mut self.streams {
            let (buffer, mut output) = output_of(
                state,
                &self.cfg,
                &mut self.pacing,
                &mut self.pending,
                track,
                now_us,
                sink,
            );
            buffer.poll(now_us, &mut output);
        }
        for (&track, state) in &self.streams {
            let wants = state.buffer.should_request_keyframe(now_us)
                || (!state.buffer.keyframe_in_flight(now_us) && decoder_needs_keyframe(track));
            if wants {
                request_keyframe(&mut self.pacing, &self.cfg, track, now_us, sink);
            }
        }
    }

    /// Whether `track` is open, has no usable reference, and no keyframe is
    /// arriving for it.
    #[must_use]
    pub fn should_request_keyframe(&self, track: TrackId, now_us: i64) -> bool {
        self.streams
            .get(&track)
            .is_some_and(|state| state.buffer.should_request_keyframe(now_us))
    }

    /// The counters of `track`. All zero for a track that was never opened
    /// and never requested.
    #[must_use]
    pub fn stats(&self, track: TrackId) -> VideoReceiveStats {
        let mut stats = VideoReceiveStats::default();
        if let Some(state) = self.streams.get(&track) {
            stats.frames_delivered = state.frames_delivered;
            stats.keyframes_delivered = state.keyframes_delivered;
            stats.playout_delay_us = state.playout_delay_us;
            stats.jitter_us = state.jitter_us;
        }
        if let Some(pacing) = self.pacing.get(&track) {
            stats.requests_sent = pacing.requests_sent;
            stats.requests_paced = pacing.requests_paced;
        }
        stats
    }

    // -- Playout --------------------------------------------------------------

    /// Hands every frame whose playout time has come to the sink, per track
    /// in decode order, and returns the time at which the next one is due.
    /// `None`: nothing is queued.
    ///
    /// A track with more than [`MAX_PENDING_FRAMES`] queued plays its
    /// oldest frames at once, whatever their time.
    ///
    /// This is one pass of the loop of the C++ playout thread, which then
    /// sleeps until the returned time or until a frame is queued. The
    /// caller does the same: call it after [`on_frame`](Self::on_frame) and
    /// when the returned time has come. Nothing is queued when `playout` is
    /// off.
    pub fn poll_playout(
        &mut self,
        now_us: i64,
        sink: &mut impl VideoReceiveSink<F>,
    ) -> Option<i64> {
        let mut earliest: Option<i64> = None;
        for (&track, queue) in &mut self.pending {
            while queue
                .front()
                .is_some_and(|next| next.at_us <= now_us || queue.len() > MAX_PENDING_FRAMES)
            {
                let Some(next) = queue.pop_front() else {
                    break;
                };
                sink.deliver(track, &next.header, next.frame);
            }
            if let Some(next) = queue.front() {
                earliest = Some(earliest.map_or(next.at_us, |at_us| at_us.min(next.at_us)));
            }
        }
        earliest
    }

    /// How many frames of `track` wait for their playout time.
    #[must_use]
    pub fn pending_frames(&self, track: TrackId) -> usize {
        self.pending.get(&track).map_or(0, VecDeque::len)
    }
}

/// The first wait between keyframe requests, in microseconds.
fn base_backoff_us(cfg: &VideoReceiveRouterConfig) -> i64 {
    i64::from(cfg.base_backoff_ms) * 1000
}

/// The pacing of `VideoReceiveRouter::request_keyframe`
/// (`video_receive_router.cpp`): sends the request unless the last one for
/// the track is less than one backoff old, and doubles the backoff.
fn request_keyframe<F>(
    pacing: &mut BTreeMap<TrackId, Pacing>,
    cfg: &VideoReceiveRouterConfig,
    track: TrackId,
    now_us: i64,
    sink: &mut impl VideoReceiveSink<F>,
) {
    let entry = pacing.entry(track).or_default();
    if entry.backoff_us == 0 {
        entry.backoff_us = base_backoff_us(cfg);
    }
    if entry.next_us.is_some_and(|next_us| now_us < next_us) {
        entry.requests_paced = entry.requests_paced.wrapping_add(1);
        return;
    }
    entry.next_us = Some(now_us.saturating_add(entry.backoff_us));
    entry.backoff_us = entry
        .backoff_us
        .saturating_mul(2)
        .min(i64::from(cfg.max_backoff_ms) * 1000);
    entry.requests_sent = entry.requests_sent.wrapping_add(1);
    sink.send_keyframe_request(track);
}

/// Splits the state of one track into its reorder buffer and the sink the
/// buffer writes to, which borrows everything else a delivery or a loss
/// report touches.
fn output_of<'a, F, S>(
    state: &'a mut StreamState<F>,
    cfg: &'a VideoReceiveRouterConfig,
    pacing: &'a mut BTreeMap<TrackId, Pacing>,
    pending: &'a mut BTreeMap<TrackId, VecDeque<Pending<F>>>,
    track: TrackId,
    now_us: i64,
    sink: &'a mut S,
) -> (&'a mut VideoFrameReorderBuffer<F>, StreamOutput<'a, F, S>) {
    let StreamState {
        buffer,
        clock,
        frames_delivered,
        keyframes_delivered,
        playout_delay_us,
        jitter_us,
    } = state;
    let output = StreamOutput {
        track,
        now_us,
        cfg,
        clock,
        frames_delivered,
        keyframes_delivered,
        playout_delay_us,
        jitter_us,
        pacing,
        pending,
        sink,
    };
    (buffer, output)
}

/// What a reorder buffer's deliveries and loss reports turn into
/// (`VideoReceiveRouter::deliver_fn` and `lost_fn`,
/// `video_receive_router.cpp`).
struct StreamOutput<'a, F, S> {
    track: TrackId,
    now_us: i64,
    cfg: &'a VideoReceiveRouterConfig,
    clock: &'a mut VideoPlayoutClock,
    frames_delivered: &'a mut u64,
    keyframes_delivered: &'a mut u64,
    playout_delay_us: &'a mut i64,
    jitter_us: &'a mut i64,
    pacing: &'a mut BTreeMap<TrackId, Pacing>,
    pending: &'a mut BTreeMap<TrackId, VecDeque<Pending<F>>>,
    sink: &'a mut S,
}

impl<F, S: VideoReceiveSink<F>> ReorderSink<F> for StreamOutput<'_, F, S> {
    fn deliver(&mut self, header: &VideoFrameHeader, frame: F) {
        *self.frames_delivered = self.frames_delivered.wrapping_add(1);
        if header.is_keyframe() {
            *self.keyframes_delivered = self.keyframes_delivered.wrapping_add(1);
            // A keyframe arrived: the track is whole again, so the next gap
            // is requested at once and paced from the base.
            if let Some(pacing) = self.pacing.get_mut(&self.track) {
                pacing.next_us = None;
                pacing.backoff_us = base_backoff_us(self.cfg);
            }
        }
        if !self.cfg.playout {
            self.sink.deliver(self.track, header, frame);
            return;
        }
        let at_us = self
            .clock
            .playout_time(Some(header.capture_ts_ms), self.now_us);
        *self.playout_delay_us = self.clock.delay_us();
        *self.jitter_us = self.clock.jitter_us();
        self.pending
            .entry(self.track)
            .or_default()
            .push_back(Pending {
                at_us,
                header: *header,
                frame,
            });
    }

    fn lost(&mut self, _first_missing_seq: u32) {
        request_keyframe(self.pacing, self.cfg, self.track, self.now_us, self.sink);
    }
}
