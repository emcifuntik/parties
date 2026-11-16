//! The receive pipeline of one watched track: frame streams in, pictures
//! out.
//!
//! ```text
//!  transport threads       router thread                         decode thread
//!  ─────────────────       ─────────────                         ─────────────
//!  ReceiveInput ─► [events] ─► VideoReceiveRouter (reorder, ─► gate ─► [decode queue] ─► backlog rules
//!                              playout clock, paced keyframe                         ─► decoder (made, re-made)
//!                              requests) ─► KeyframeRequestSink                      ─► LatestFrame, PictureQueue
//! ```
//!
//! Two threads, as in the C++ (the playout thread of `VideoReceiveRouter`
//! and `App::decode_loop`): the router thread owns the ported router of
//! `parties-media` with its reorder buffer and playout clock, and releases
//! each frame at its playout time; the decode thread owns the decoder. The
//! transport's threads only queue events and never wait.
//!
//! # The rules carried over from the C++
//!
//! - **The gate** ([`decode_gate`]) in front of the decode queue: a stream
//!   waits for its first keyframe; a gap in `frame_seq` throws the queue
//!   away and asks for a keyframe.
//! - **The backlog rules** ([`decode_backlog`]) on the decode thread: trim
//!   to the newest keyframe, flush a chain too long or too old, and do not
//!   turn every flush into a keyframe request.
//! - **Recovery after a decode error** ([`DecodeRecovery`]): the queue is
//!   dropped, the gate waits for a keyframe, one is asked for; after a lost
//!   device the decoder is made anew without the vendor GPU decoders.
//! - **One keyframe request funnel**: every request (a gap the reorder
//!   buffer gave up on, a stream that died before its header, the decoder)
//!   goes through the router, which paces them with its backoff
//!   (`AppCore::send_pli`). The router's tick retries for a decoder that
//!   still waits, except while the anti-flap rule suppresses it.
//! - **Only the last frame of a batch is shown**: the decoder decodes the
//!   frames queued behind it for the reference chain, and hands out only
//!   the newest picture.
//! - **A new decoder** for a new codec or a new size.
//!
//! # Which decoder, and falling back
//!
//! The decoder comes from [`Codecs`]: with the built-in registry the
//! hardware decoders are tried first (NVDEC, AMF, Media Foundation), then
//! the software ones. Without a render device in the configuration (the
//! engine gives none today) a hardware decoder copies each picture into
//! system memory once and hands it out as NV12
//! ([`Surface::Nv12`](parties_encdec::Surface::Nv12)), the exception the
//! window needs until it can draw a texture of the decoder
//! (`docs/rust-rewrite/02-target-architecture.md` section 10).
//!
//! A backend that fails for a stream is not made again for it: one that
//! could not be made while a later one could, and one whose decoders
//! failed [`DECODE_FAILURES_BEFORE_FALLBACK`] times in a row before a
//! picture came out, are left out of the next selection
//! ([`Codecs::create_decoder_excluding`]), which then lands on the next
//! hardware decoder or on software. A software decoder is never left out:
//! it is the last resort. The stream goes on from the next keyframe, which
//! is asked for as after any decode error. A lost device leaves out every
//! vendor decoder ([`HardwareDecode::Disabled`]) as before.
//!
//! A codec no software decoder takes (H.265) has nothing to fall to: once
//! its hardware decoders have failed or are left out, a selection makes
//! nothing. The stream is then **undecodable**
//! ([`ReceiveStats::undecodable`], [`ReceiveInput::undecodable`]): it
//! shows nothing, the gate waits for a keyframe, and each keyframe tries
//! the selection again (with every backend left out that costs nothing).
//! The engine reads it to stop telling the room it decodes the codec, so
//! that the publisher switches to one it can; the first keyframe of that
//! codec makes a decoder and the stream is decodable again.
//!
//! The statistics name the decoder ([`ReceiveStats::decoder`]) and count
//! the pictures a hardware decoder copied into memory
//! ([`ReceiveStats::host_copies`]), the decode failures and the backends
//! left out; the log says which decoder was made and what failed before
//! it.
//!
//! # Copies
//!
//! The payload of a frame stays in the transport's buffer ([`Bytes`]) until
//! the decoder. `parties-encdec`'s [`EncodedFrame`] owns a `Vec`, so the
//! payload is moved into one, which copies unless the buffer is the
//! payload's own allocation; [`ReceiveStats::payload_copies`] counts the
//! copies. Pictures are not copied here: see [`crate::display`].

pub mod decode_backlog;
pub mod decode_gate;

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU8, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::JoinHandle;

use bytes::Bytes;
use parties_encdec::{
    Backend, BackendKind, Codec, DecodeRecovery, DecoderConfig, DecoderInfo, EncodedFrame,
    HardwareDecode, NativeHandle, SelectionError, VideoDecoder,
};
use parties_media::{VideoReceiveRouter, VideoReceiveRouterConfig, VideoReceiveSink};
use parties_proto::ids::TrackId;
use parties_proto::media::{KeyframeReason, KeyframeRequest, VideoFrameHeader};

use crate::clock::{now_us, wire_ms};
use crate::codecs::Codecs;
use crate::display::{DisplayFrame, LatestFrame, PictureQueue};
use crate::limits::{
    DECODE_BACKLOG_WARNING_FRAMES, DECODE_QUEUE_MAX_FRAMES, FREEZE_US, RECEIVE_EVENT_QUEUE,
    ROUTER_POLL_STEP, ROUTER_TICK_US, STATS_INTERVAL_US,
};
use crate::meter::{DurationMeter, FreezeDetector, RateMeter};
use crate::send::StartError;
use crate::stats::{ReceiveDrop, ReceiveDrops, ReceiveStats};
use crate::sync::{lock, spawn_counted};
use crate::transport::KeyframeRequestSink;
use decode_backlog::{
    StaleFlushTracker, should_resync_decode_backlog, should_resync_stale_decode_backlog,
    trim_to_latest_keyframe,
};
use decode_gate::{VideoDecodeDecision, VideoDecodeGate};

/// How many decode errors in a row, with no picture in between, make a
/// pipeline leave a hardware backend out for the rest of its stream. Three:
/// one error is a damaged frame and is followed by a keyframe; three in a
/// row from keyframes is a decoder that cannot do the stream (no session
/// left on the device, a format the driver refuses).
pub const DECODE_FAILURES_BEFORE_FALLBACK: u32 = 3;

/// How a receive pipeline starts.
#[derive(Clone, Debug)]
pub struct ReceiveConfig {
    /// The watched track.
    pub track: TrackId,
    /// The settings of the router: reorder buffer, keyframe request
    /// backoff, playout clock.
    pub router: VideoReceiveRouterConfig,
    /// How many pictures to keep for [`ReceivePipeline::pictures`]; 0 keeps
    /// none (the display reads [`ReceivePipeline::latest`]). Clamped to
    /// [`MAX_PICTURE_QUEUE`](crate::limits::MAX_PICTURE_QUEUE).
    pub picture_queue: usize,
    /// The device the renderer draws with, for decoders that hand out GPU
    /// surfaces (an `ID3D12Device` on Windows).
    pub device: Option<NativeHandle>,
    /// Whether the vendor GPU decoders may be used to begin with.
    pub hardware: HardwareDecode,
}

impl ReceiveConfig {
    /// A watch of `track` with the router's defaults and no picture queue.
    #[must_use]
    pub fn new(track: TrackId) -> Self {
        Self {
            track,
            router: VideoReceiveRouterConfig::default(),
            picture_queue: 0,
            device: None,
            hardware: HardwareDecode::Allowed,
        }
    }
}

/// [`ReceiveShared::last_shown_us`] before the first picture.
const NOTHING_SHOWN: i64 = i64::MIN;

/// A transport event, queued for the router thread.
#[derive(Debug)]
enum Event {
    Started(VideoFrameHeader),
    Complete(VideoFrameHeader, Bytes),
    Aborted(Option<u32>),
}

/// One frame waiting for the decoder.
#[derive(Debug)]
struct DecodeWork {
    header: VideoFrameHeader,
    payload: Bytes,
    arrival_us: i64,
    due_us: i64,
    /// The keyframe the gate was waiting for: the recovery point after a
    /// flush, a discontinuity or the start.
    recovery_keyframe: bool,
}

/// The decode queue and what guards it, shared by both threads.
#[derive(Debug, Default)]
struct DecodeState {
    queue: VecDeque<DecodeWork>,
    gate: VideoDecodeGate,
    stale: StaleFlushTracker,
    drops: ReceiveDrops,
}

#[derive(Debug, Default)]
struct RouterPart {
    fps_received: f64,
    bitrate_received_bps: f64,
    frames_received: u64,
    keyframes_received: u64,
    router: parties_media::VideoReceiveStats,
}

#[derive(Debug, Default)]
struct DecodePart {
    width: u32,
    height: u32,
    fps_decoded: f64,
    decoder: Option<DecoderInfo>,
    hardware_disabled: bool,
    decoders_created: u64,
    pictures_decoded: u64,
    payload_copies: u64,
    host_copies: u64,
    decode_failures: u64,
    decoders_excluded: u64,
    undecodable: Option<Codec>,
    decode_mean_us: i64,
    decode_max_us: i64,
    latency_mean_us: i64,
    freezes: FreezeDetector,
}

/// [`ReceiveShared::undecodable`] while the stream decodes.
const DECODABLE: u8 = 0;

#[derive(Debug)]
struct ReceiveShared {
    track: TrackId,
    stop: AtomicBool,
    events: Mutex<VecDeque<Event>>,
    events_ready: Condvar,
    events_dropped: AtomicU64,
    /// The round-trip time to apply. 0: unknown.
    rtt_us: AtomicU32,
    decode: Mutex<DecodeState>,
    decode_ready: Condvar,
    /// The decode thread asks the router for a keyframe (paced there).
    decoder_wants_keyframe: AtomicBool,
    latest: Arc<LatestFrame>,
    pictures: Arc<PictureQueue>,
    /// When the last picture was shown; [`NOTHING_SHOWN`] before the first.
    last_shown_us: AtomicI64,
    /// The wire number of the stream's codec while no decoder of it can be
    /// made, [`DECODABLE`] otherwise: what [`ReceiveInput::undecodable`]
    /// reads without waiting for the statistics.
    undecodable: AtomicU8,
    router_part: Mutex<RouterPart>,
    decode_part: Mutex<DecodePart>,
}

/// A clonable handle that feeds a receive pipeline: what the transport
/// calls, from any thread. Nothing here waits for the pipeline.
#[derive(Clone, Debug)]
pub struct ReceiveInput {
    shared: Arc<ReceiveShared>,
}

impl ReceiveInput {
    /// The watched track.
    #[must_use]
    pub fn track(&self) -> TrackId {
        self.shared.track
    }

    /// The header of a frame's stream arrived: the frame is on its way.
    pub fn on_frame_started(&self, header: &VideoFrameHeader) {
        self.push(Event::Started(*header));
    }

    /// A whole frame arrived: its header and its payload (the bytes after
    /// the header, up to the stream's end).
    pub fn on_frame(&self, header: &VideoFrameHeader, payload: Bytes) {
        self.push(Event::Complete(*header, payload));
    }

    /// A frame's stream was reset before it completed. `frame_seq` is
    /// `None` when it died before its header arrived.
    pub fn on_frame_aborted(&self, frame_seq: Option<u32>) {
        self.push(Event::Aborted(frame_seq));
    }

    /// The smoothed round-trip time of the connection, in microseconds; it
    /// scales the reorder buffer's hold.
    pub fn set_rtt(&self, rtt_us: u32) {
        self.shared.rtt_us.store(rtt_us, Ordering::Release);
    }

    fn push(&self, event: Event) {
        {
            let mut events = lock(&self.shared.events);
            if events.len() >= RECEIVE_EVENT_QUEUE {
                self.shared.events_dropped.fetch_add(1, Ordering::AcqRel);
                return;
            }
            events.push_back(event);
        }
        self.shared.events_ready.notify_one();
    }

    /// The latest picture slot, for the renderer.
    #[must_use]
    pub fn latest(&self) -> Arc<LatestFrame> {
        Arc::clone(&self.shared.latest)
    }

    /// The picture queue (empty unless asked for in the configuration).
    #[must_use]
    pub fn pictures(&self) -> Arc<PictureQueue> {
        Arc::clone(&self.shared.pictures)
    }

    /// The codec of the stream while no decoder of it can be made on this
    /// machine ([`ReceiveStats::undecodable`]), at once: the statistics
    /// follow within [`STATS_INTERVAL_US`]. `None` while it decodes.
    #[must_use]
    pub fn undecodable(&self) -> Option<Codec> {
        match self.shared.undecodable.load(Ordering::Acquire) {
            DECODABLE => None,
            wire => Codec::from_wire(wire),
        }
    }

    /// The statistics: the last published parts of both threads.
    #[must_use]
    pub fn stats(&self) -> ReceiveStats {
        let now = now_us();
        let router = lock(&self.shared.router_part);
        let decode = lock(&self.shared.decode_part);
        let mut drops = lock(&self.shared.decode).drops;
        drops.add_n(
            ReceiveDrop::EventQueueFull,
            self.shared.events_dropped.load(Ordering::Acquire),
        );
        ReceiveStats {
            at_us: now,
            width: decode.width,
            height: decode.height,
            fps_received: router.fps_received,
            fps_decoded: decode.fps_decoded,
            bitrate_received_bps: router.bitrate_received_bps,
            decoder: decode.decoder,
            hardware_disabled: decode.hardware_disabled,
            decoders_created: decode.decoders_created,
            frames_received: router.frames_received,
            keyframes_received: router.keyframes_received,
            pictures_decoded: decode.pictures_decoded,
            payload_copies: decode.payload_copies,
            host_copies: decode.host_copies,
            decode_failures: decode.decode_failures,
            decoders_excluded: decode.decoders_excluded,
            undecodable: decode.undecodable,
            drops,
            router: router.router,
            decode_mean_us: decode.decode_mean_us,
            decode_max_us: decode.decode_max_us,
            latency_mean_us: decode.latency_mean_us,
            freezes: decode.freezes.freezes(),
            longest_freeze_us: decode.freezes.longest_us(),
            frozen: {
                let last = self.shared.last_shown_us.load(Ordering::Acquire);
                last != NOTHING_SHOWN && now.saturating_sub(last) >= FREEZE_US
            },
        }
    }
}

/// A running receive pipeline. Stopping it, or dropping it, joins its
/// threads and empties its latest picture slot.
#[derive(Debug)]
pub struct ReceivePipeline {
    input: ReceiveInput,
    router: Option<JoinHandle<()>>,
    decode: Option<JoinHandle<()>>,
}

impl ReceivePipeline {
    /// Starts watching: the router and decode threads.
    ///
    /// # Errors
    ///
    /// [`StartError::Thread`] when a thread cannot be made. Nothing keeps
    /// running then.
    pub fn start(
        config: ReceiveConfig,
        codecs: Codecs,
        requests: Box<dyn KeyframeRequestSink>,
    ) -> Result<Self, StartError> {
        let shared = Arc::new(ReceiveShared {
            track: config.track,
            stop: AtomicBool::new(false),
            events: Mutex::new(VecDeque::with_capacity(RECEIVE_EVENT_QUEUE)),
            events_ready: Condvar::new(),
            events_dropped: AtomicU64::new(0),
            rtt_us: AtomicU32::new(0),
            decode: Mutex::new(DecodeState::default()),
            decode_ready: Condvar::new(),
            decoder_wants_keyframe: AtomicBool::new(false),
            latest: Arc::new(LatestFrame::new()),
            pictures: Arc::new(PictureQueue::new(config.picture_queue)),
            last_shown_us: AtomicI64::new(NOTHING_SHOWN),
            undecodable: AtomicU8::new(DECODABLE),
            router_part: Mutex::new(RouterPart::default()),
            decode_part: Mutex::new(DecodePart {
                hardware_disabled: config.hardware == HardwareDecode::Disabled,
                ..DecodePart::default()
            }),
        });

        let decode_shared = Arc::clone(&shared);
        let decode_core = DecodeCore::new(&config, codecs);
        let decode = spawn_counted("video-decode", move || {
            decode_loop(&decode_shared, decode_core);
        })?;

        let router_shared = Arc::clone(&shared);
        let router_config = config.router;
        let router = match spawn_counted("video-router", move || {
            router_loop(&router_shared, router_config, requests);
        }) {
            Ok(router) => router,
            Err(error) => {
                stop_threads(&shared);
                let _ = decode.join();
                return Err(StartError::Thread(error));
            }
        };

        Ok(Self {
            input: ReceiveInput { shared },
            router: Some(router),
            decode: Some(decode),
        })
    }

    /// A handle for the transport's threads.
    #[must_use]
    pub fn input(&self) -> ReceiveInput {
        self.input.clone()
    }

    /// [`ReceiveInput::undecodable`].
    #[must_use]
    pub fn undecodable(&self) -> Option<Codec> {
        self.input.undecodable()
    }

    /// Stops watching: joins the threads, drops the decoder and what was
    /// queued, and empties the latest picture slot. Idempotent.
    pub fn stop(&mut self) {
        stop_threads(&self.input.shared);
        if let Some(router) = self.router.take() {
            let _ = router.join();
        }
        if let Some(decode) = self.decode.take() {
            let _ = decode.join();
        }
        self.input.shared.latest.clear();
    }
}

impl core::ops::Deref for ReceivePipeline {
    type Target = ReceiveInput;

    fn deref(&self) -> &ReceiveInput {
        &self.input
    }
}

impl Drop for ReceivePipeline {
    fn drop(&mut self) {
        self.stop();
    }
}

fn stop_threads(shared: &ReceiveShared) {
    shared.stop.store(true, Ordering::Release);
    // Under the locks the waiters check the flag with, so that no wake-up
    // falls between a waiter's check and its wait.
    drop(lock(&shared.events));
    shared.events_ready.notify_all();
    drop(lock(&shared.decode));
    shared.decode_ready.notify_all();
}

// ---------------------------------------------------------------------------
// The router thread
// ---------------------------------------------------------------------------

/// What one call into the router produced, acted on once the router is no
/// longer borrowed.
#[derive(Default)]
struct RouterOutput {
    delivered: Vec<(VideoFrameHeader, Bytes)>,
    requests: u32,
}

impl VideoReceiveSink<Bytes> for RouterOutput {
    fn deliver(&mut self, _track: TrackId, header: &VideoFrameHeader, frame: Bytes) {
        self.delivered.push((*header, frame));
    }

    fn send_keyframe_request(&mut self, _track: TrackId) {
        self.requests = self.requests.saturating_add(1);
    }
}

fn router_loop(
    shared: &ReceiveShared,
    config: VideoReceiveRouterConfig,
    mut requests: Box<dyn KeyframeRequestSink>,
) {
    let track = shared.track;
    // How long a keyframe may sit in the reorder buffer and the playout
    // queue before the gate sees it.
    let keyframe_hold_us = if config.playout {
        i64::from(config.playout_clock.max_delay_ms) * 1000
    } else {
        0
    } + ROUTER_TICK_US;
    let mut router: VideoReceiveRouter<Bytes> = VideoReceiveRouter::new(config);
    // A keyframe the router has but the gate has not seen yet: until then
    // the gate's wait is not a reason to ask for another.
    let mut keyframe_held_until: Option<i64> = None;
    let start = now_us();
    router.open(track, Some(start));
    let mut rtt_us = 0_u32;
    let mut next_tick_us = start;
    let mut events: VecDeque<Event> = VecDeque::with_capacity(RECEIVE_EVENT_QUEUE);
    let mut output = RouterOutput::default();
    let mut received = RateMeter::new();
    let mut frames_received = 0_u64;
    let mut keyframes_received = 0_u64;
    let mut last_stats_us: Option<i64> = None;

    while !shared.stop.load(Ordering::Acquire) {
        core::mem::swap(&mut *lock(&shared.events), &mut events);
        let now = now_us();

        let rtt = shared.rtt_us.load(Ordering::Acquire);
        if rtt != rtt_us {
            rtt_us = rtt;
            router.set_rtt(rtt);
        }
        for event in events.drain(..) {
            match event {
                Event::Started(header) => router.on_frame_started(track, &header, now),
                Event::Complete(header, payload) => {
                    frames_received = frames_received.saturating_add(1);
                    if header.is_keyframe() {
                        keyframes_received = keyframes_received.saturating_add(1);
                        keyframe_held_until = Some(now.saturating_add(keyframe_hold_us));
                    }
                    received.add(now, payload.len());
                    router.on_frame(track, &header, payload, now, &mut output);
                }
                Event::Aborted(frame_seq) => {
                    router.on_frame_aborted(track, frame_seq, now, &mut output);
                }
            }
        }
        if shared.decoder_wants_keyframe.swap(false, Ordering::AcqRel) {
            router.request_keyframe(track, now, &mut output);
        }
        if now >= next_tick_us {
            next_tick_us = now.saturating_add(ROUTER_TICK_US);
            // The decoder still waits for a keyframe: ask again (paced),
            // unless the anti-flap rule holds the requests back
            // (`bridge.stream_awaiting_keyframe` of the C++).
            let keyframe_held = keyframe_held_until.is_some_and(|until| now < until);
            let decoder_waits = || {
                if keyframe_held {
                    return false;
                }
                let mut state = lock(&shared.decode);
                state.gate.awaiting_keyframe()
                    && (!state.stale.suppressed() || state.stale.take_slow_request(now))
            };
            router.tick(now, |_| decoder_waits(), &mut output);
        }
        let next_playout_us = router.poll_playout(now, &mut output);
        if act(shared, &mut router, &mut output, requests.as_mut(), now) {
            keyframe_held_until = None;
        }

        if last_stats_us.is_none_or(|last| now.saturating_sub(last) >= STATS_INTERVAL_US) {
            last_stats_us = Some(now);
            received.roll(now);
            let mut part = lock(&shared.router_part);
            part.fps_received = received.events_per_s();
            part.bitrate_received_bps = received.bits_per_s();
            part.frames_received = frames_received;
            part.keyframes_received = keyframes_received;
            part.router = router.stats(track);
        }

        // Wait for the next event or deadline. A playout deadline is near
        // whenever frames flow: sleep in short steps on the high-resolution
        // timer, since condition-variable timeouts are coarse on Windows.
        // With nothing to play out, wait for an event until the next tick.
        let now = now_us();
        let pending = !lock(&shared.events).is_empty();
        if pending {
            continue;
        }
        match next_playout_us {
            Some(due) => {
                let ahead = due.min(next_tick_us).saturating_sub(now);
                if ahead > 0 {
                    let step = ROUTER_POLL_STEP
                        .min(core::time::Duration::from_micros(ahead.unsigned_abs()));
                    std::thread::sleep(step);
                }
            }
            None => {
                let ahead = next_tick_us.saturating_sub(now).max(0).unsigned_abs();
                let events = lock(&shared.events);
                if events.is_empty() && !shared.stop.load(Ordering::Acquire) {
                    let _ = shared
                        .events_ready
                        .wait_timeout(events, core::time::Duration::from_micros(ahead));
                }
            }
        }
    }
    router.close(track);
}

/// Acts on what the router decided: frames to the decode queue through the
/// gate, keyframe requests to the wire. Returns whether a keyframe reached
/// the gate.
fn act(
    shared: &ReceiveShared,
    router: &mut VideoReceiveRouter<Bytes>,
    output: &mut RouterOutput,
    requests: &mut dyn KeyframeRequestSink,
    now: i64,
) -> bool {
    let track = shared.track;
    let mut discontinuity = false;
    let mut keyframe_seen = false;
    if !output.delivered.is_empty() {
        let mut state = lock(&shared.decode);
        for (header, payload) in output.delivered.drain(..) {
            let keyframe = header.is_keyframe();
            keyframe_seen |= keyframe;
            let recovery_keyframe = keyframe && state.gate.awaiting_keyframe();
            match state.gate.on_frame(header.frame_seq, keyframe) {
                VideoDecodeDecision::Accept => {
                    if state.queue.len() >= DECODE_QUEUE_MAX_FRAMES {
                        // The decoder makes no progress: start over at a
                        // keyframe.
                        let queued = state.queue.len() as u64;
                        state.queue.clear();
                        state.drops.add_n(ReceiveDrop::DecodeQueueFull, queued + 1);
                        state.gate.require_keyframe();
                        discontinuity = true;
                        continue;
                    }
                    state.queue.push_back(DecodeWork {
                        header,
                        payload,
                        arrival_us: now,
                        due_us: now,
                        recovery_keyframe,
                    });
                }
                VideoDecodeDecision::DropUntilKeyframe => {
                    state.drops.add(ReceiveDrop::AwaitingKeyframe);
                }
                VideoDecodeDecision::Discontinuity => {
                    let queued = state.queue.len() as u64;
                    state.queue.clear();
                    state.drops.add_n(ReceiveDrop::Discontinuity, queued + 1);
                    discontinuity = true;
                }
            }
        }
        drop(state);
        shared.decode_ready.notify_one();
    }
    if discontinuity {
        router.request_keyframe(track, now, output);
    }
    for _ in 0..core::mem::take(&mut output.requests) {
        requests.send_keyframe_request(KeyframeRequest {
            track,
            reason: KeyframeReason::LOSS,
        });
    }
    keyframe_seen
}

// ---------------------------------------------------------------------------
// The decode thread
// ---------------------------------------------------------------------------

/// The decoder in use, with what it was made for.
struct ActiveDecoder {
    decoder: Box<dyn VideoDecoder>,
    info: DecoderInfo,
    codec: Codec,
    width: u16,
    height: u16,
}

/// Everything the decode thread owns.
struct DecodeCore {
    track: TrackId,
    codecs: Codecs,
    device: Option<NativeHandle>,
    hardware: HardwareDecode,
    decoder: Option<ActiveDecoder>,
    /// The decoder produced a picture since it was made: it is warm.
    decoded_since_init: bool,
    /// Backends that failed for this stream and are not made again for
    /// it. At most one entry per backend.
    excluded: Vec<Backend>,
    /// Decode errors since the last picture, of decoders of
    /// [`Self::failing`].
    failures_in_a_row: u32,
    /// The backend the errors of [`Self::failures_in_a_row`] are of.
    failing: Option<Backend>,
    /// The stream's codec when the last selection made nothing.
    undecodable: Option<Codec>,
    decoders_created: u64,
    pictures_decoded: u64,
    payload_copies: u64,
    host_copies: u64,
    decode_failures: u64,
    decoded: RateMeter,
    decode_time: DurationMeter,
    latency: DurationMeter,
    freezes: FreezeDetector,
    last_size: (u32, u32),
    last_stats_us: Option<i64>,
}

impl DecodeCore {
    fn new(config: &ReceiveConfig, codecs: Codecs) -> Self {
        Self {
            track: config.track,
            codecs,
            device: config.device.clone(),
            hardware: config.hardware,
            decoder: None,
            decoded_since_init: false,
            excluded: Vec::with_capacity(Backend::COUNT),
            failures_in_a_row: 0,
            failing: None,
            undecodable: None,
            decoders_created: 0,
            pictures_decoded: 0,
            payload_copies: 0,
            host_copies: 0,
            decode_failures: 0,
            decoded: RateMeter::new(),
            decode_time: DurationMeter::new(),
            latency: DurationMeter::new(),
            freezes: FreezeDetector::new(),
            last_size: (0, 0),
            last_stats_us: None,
        }
    }

    /// Throws the queue away, waits for a keyframe and asks for one, after
    /// a decode error or a decoder that cannot be made
    /// (`recover_at_keyframe`). After a lost device the vendor GPU decoders
    /// are not used again for this stream.
    fn recover_at_keyframe(&mut self, shared: &ReceiveShared, reason: ReceiveDrop, lost: bool) {
        {
            let mut state = lock(&shared.decode);
            state.gate.require_keyframe();
            let queued = state.queue.len() as u64;
            state.queue.clear();
            state.drops.add_n(reason, queued + 1);
        }
        if lost {
            self.hardware = HardwareDecode::Disabled;
        }
        self.decoder = None;
        self.decoded_since_init = false;
        shared.decoder_wants_keyframe.store(true, Ordering::Release);
    }

    /// Throws the backlog away but keeps the warm decoder
    /// (`resync_warm_decoder_at_keyframe`); asks for a keyframe unless the
    /// anti-flap rule holds the request back.
    fn resync_warm_decoder(shared: &ReceiveShared, dropped: usize) {
        let request = {
            let mut state = lock(&shared.decode);
            state.gate.require_keyframe();
            let queued = state.queue.len() + dropped;
            state.queue.clear();
            state
                .drops
                .add_n(ReceiveDrop::BacklogFlushed, queued as u64);
            state.stale.on_stale_flush(now_us())
        };
        if request {
            shared.decoder_wants_keyframe.store(true, Ordering::Release);
        }
    }

    /// One batch: the backlog rules, then the frames in order.
    fn run_batch(&mut self, shared: &ReceiveShared, mut batch: VecDeque<DecodeWork>) {
        let mut found_keyframe: Option<bool> = None;
        if batch.len() > DECODE_BACKLOG_WARNING_FRAMES {
            let trim = trim_to_latest_keyframe(&mut batch, |work| work.header.is_keyframe());
            found_keyframe = Some(trim.found_keyframe);
            if trim.dropped > 0 {
                lock(&shared.decode)
                    .drops
                    .add_n(ReceiveDrop::BacklogTrimmed, trim.dropped as u64);
            }
            if should_resync_decode_backlog(
                batch.len(),
                trim.found_keyframe,
                self.decoded_since_init,
            ) {
                Self::resync_warm_decoder(shared, batch.len());
                return;
            }
        }
        if let Some(oldest) = batch.front().map(|work| work.arrival_us)
            && self.decoded_since_init
        {
            let now = now_us();
            let has_keyframe = *found_keyframe
                .get_or_insert_with(|| batch.iter().any(|work| work.header.is_keyframe()));
            if should_resync_stale_decode_backlog(oldest, now, has_keyframe, true) {
                Self::resync_warm_decoder(shared, batch.len());
                return;
            }
        }

        while let Some(work) = batch.pop_front() {
            if shared.stop.load(Ordering::Acquire) {
                return;
            }
            let made = self.ensure_decoder(&work.header);
            let undecodable = self.undecodable.map_or(DECODABLE, Codec::wire);
            if shared.undecodable.swap(undecodable, Ordering::AcqRel) != undecodable {
                // The engine hears of it before the next statistics.
                self.publish_stats(shared, now_us(), true);
            }
            if !made {
                self.recover_at_keyframe(shared, ReceiveDrop::NoDecoder, false);
                return;
            }
            // Only the last frame of the batch can reach the screen.
            let show = batch.is_empty();
            if let Err(lost) = self.decode_one(shared, work, show) {
                if !lost {
                    self.note_failure();
                }
                self.recover_at_keyframe(shared, ReceiveDrop::DecodeFailed, lost);
                return;
            }
        }
    }

    /// Counts a decode error of the current decoder, and leaves its backend
    /// out of the next selection once it failed
    /// [`DECODE_FAILURES_BEFORE_FALLBACK`] times in a row. Software
    /// backends stay: they are the last resort.
    fn note_failure(&mut self) {
        self.decode_failures = self.decode_failures.saturating_add(1);
        let Some(backend) = self.decoder.as_ref().map(|active| active.info.backend) else {
            return;
        };
        if self.failing != Some(backend) {
            self.failing = Some(backend);
            self.failures_in_a_row = 0;
        }
        self.failures_in_a_row = self.failures_in_a_row.saturating_add(1);
        if self.failures_in_a_row >= DECODE_FAILURES_BEFORE_FALLBACK
            && backend.kind() != BackendKind::Software
        {
            tracing::warn!(
                track = self.track.0,
                %backend,
                failures = self.failures_in_a_row,
                "the video decoder keeps failing: the next one is used for this stream"
            );
            self.exclude(backend);
            self.failing = None;
            self.failures_in_a_row = 0;
        }
    }

    /// Leaves `backend` out of the next selections of this stream.
    fn exclude(&mut self, backend: Backend) {
        if !self.excluded.contains(&backend) && self.excluded.len() < Backend::COUNT {
            self.excluded.push(backend);
        }
    }

    /// Makes a decoder for the frame's codec and size when the current one
    /// is for another. `false` when none can be made.
    fn ensure_decoder(&mut self, header: &VideoFrameHeader) -> bool {
        let Ok(codec) = Codec::try_from(header.codec) else {
            // Not a codec at all: the server lets no such frame through.
            self.undecodable = None;
            return false;
        };
        if self.decoder.as_ref().is_some_and(|active| {
            active.codec == codec && active.width == header.width && active.height == header.height
        }) {
            return true;
        }
        self.decoder = None;
        self.decoded_since_init = false;
        let mut config = DecoderConfig::new(codec);
        config.width = u32::from(header.width);
        config.height = u32::from(header.height);
        if config.validate().is_err() {
            config.width = 0;
            config.height = 0;
        }
        config.hardware = self.hardware;
        config.device = self.device.clone();
        match self
            .codecs
            .create_decoder_excluding(&config, &self.excluded)
        {
            Ok(created) => {
                let info = created.instance.info();
                // What could not be made while a later candidate could is
                // not tried again for this stream: a decoder that failed
                // to be made costs time on the decode thread every time.
                // A software backend that failed stays in, as the last
                // resort.
                for attempt in &created.failed {
                    tracing::info!(
                        track = self.track.0,
                        backend = %attempt.candidate.backend,
                        codec = %attempt.candidate.codec,
                        error = %attempt.error,
                        "a video decoder could not be made"
                    );
                    if attempt.candidate.backend.kind() != BackendKind::Software {
                        self.exclude(attempt.candidate.backend);
                    }
                }
                tracing::info!(
                    track = self.track.0,
                    backend = %info.backend,
                    codec = %info.codec,
                    width = header.width,
                    height = header.height,
                    hardware = info.backend.kind() != BackendKind::Software,
                    "video decoder made"
                );
                self.decoder = Some(ActiveDecoder {
                    decoder: created.instance,
                    info,
                    codec,
                    width: header.width,
                    height: header.height,
                });
                self.decoders_created = self.decoders_created.saturating_add(1);
                self.undecodable = None;
                true
            }
            Err(error) => {
                // Nothing is left out after a selection that made nothing:
                // the next keyframe tries the same candidates again. Until
                // one works the stream cannot be shown, which the engine
                // hears (`undecodable`): for a codec only hardware decodes
                // here (H.265) it stops telling the room it decodes it.
                self.undecodable = match &error {
                    SelectionError::NoBackend { .. } => Some(codec),
                    SelectionError::Config(_) => None,
                };
                match &error {
                    SelectionError::NoBackend { failed, .. } => {
                        for attempt in failed {
                            tracing::warn!(
                                track = self.track.0,
                                backend = %attempt.candidate.backend,
                                codec = %attempt.candidate.codec,
                                error = %attempt.error,
                                "a video decoder could not be made"
                            );
                        }
                    }
                    SelectionError::Config(_) => {}
                }
                tracing::warn!(track = self.track.0, %error, "no video decoder");
                false
            }
        }
    }

    /// Decodes one frame and hands out its picture when `show`. `Err(lost)`
    /// on a decode error, `lost` when the device is gone.
    fn decode_one(
        &mut self,
        shared: &ReceiveShared,
        work: DecodeWork,
        show: bool,
    ) -> Result<(), bool> {
        let Some(active) = &mut self.decoder else {
            return Err(false);
        };
        let pointer = work.payload.as_ptr();
        let data = Vec::from(work.payload);
        if data.as_ptr() != pointer {
            self.payload_copies = self.payload_copies.saturating_add(1);
        }
        let encoded = EncodedFrame {
            codec: active.codec,
            keyframe: work.header.is_keyframe(),
            timestamp: i64::from(work.header.frame_seq),
            data,
        };
        let started = now_us();
        let result = active.decoder.decode(&encoded);
        let finished = now_us();
        self.decode_time
            .add(finished, finished.saturating_sub(started));
        match result {
            Ok(picture) => {
                if let Some(picture) = picture {
                    self.decoded_since_init = true;
                    self.failures_in_a_row = 0;
                    self.failing = None;
                    self.pictures_decoded = self.pictures_decoded.saturating_add(1);
                    // A hardware decoder's picture in memory was copied off
                    // the graphics card: the recorded exception.
                    if active.info.backend.kind() != BackendKind::Software
                        && picture.surface.kind().in_memory()
                    {
                        self.host_copies = self.host_copies.saturating_add(1);
                    }
                    self.decoded.add(finished, 0);
                    if show {
                        self.show(shared, &work.header, work.due_us, picture, finished);
                    }
                }
                let mut state = lock(&shared.decode);
                if state.stale.stale_flushes_in_a_row != 0 {
                    state
                        .stale
                        .on_frame_decoded(finished, work.recovery_keyframe);
                }
                Ok(())
            }
            Err(error) => Err(error.recovery() == DecodeRecovery::RecreateWithoutHardware),
        }
    }

    fn show(
        &mut self,
        shared: &ReceiveShared,
        header: &VideoFrameHeader,
        due_us: i64,
        picture: parties_encdec::GpuFrame,
        now: i64,
    ) {
        self.last_size = (picture.width, picture.height);
        // On the sender's clock; wraps with the 32-bit milliseconds.
        let age_ms = wire_ms(now)
            .wrapping_sub(header.capture_ts_ms)
            .cast_signed();
        self.latency.add(now, i64::from(age_ms) * 1000);
        self.freezes.on_picture(now);
        shared.last_shown_us.store(now, Ordering::Release);
        let frame = Arc::new(DisplayFrame {
            track: self.track,
            frame_seq: header.frame_seq,
            capture_ts_ms: header.capture_ts_ms,
            keyframe: header.is_keyframe(),
            due_us,
            decoded_at_us: now,
            picture,
        });
        let unread = shared.latest.publish(Arc::clone(&frame));
        let pushed_out = shared.pictures.push(frame);
        if unread || pushed_out.is_some() {
            let mut state = lock(&shared.decode);
            if unread {
                state.drops.add(ReceiveDrop::PictureSuperseded);
            }
            if let Some(reason) = pushed_out {
                state.drops.add(reason);
            }
        }
    }

    fn publish_stats(&mut self, shared: &ReceiveShared, now: i64, force: bool) {
        if !force
            && self
                .last_stats_us
                .is_some_and(|last| now.saturating_sub(last) < STATS_INTERVAL_US)
        {
            return;
        }
        self.last_stats_us = Some(now);
        self.decoded.roll(now);
        self.decode_time.roll(now);
        self.latency.roll(now);
        let mut part = lock(&shared.decode_part);
        part.width = self.last_size.0;
        part.height = self.last_size.1;
        part.fps_decoded = self.decoded.events_per_s();
        part.decoder = self.decoder.as_ref().map(|active| active.info);
        part.hardware_disabled = self.hardware == HardwareDecode::Disabled;
        part.decoders_created = self.decoders_created;
        part.pictures_decoded = self.pictures_decoded;
        part.payload_copies = self.payload_copies;
        part.host_copies = self.host_copies;
        part.decode_failures = self.decode_failures;
        part.decoders_excluded = self.excluded.len() as u64;
        part.undecodable = self.undecodable;
        part.decode_mean_us = self.decode_time.mean_us();
        part.decode_max_us = self.decode_time.max_us();
        part.latency_mean_us = self.latency.mean_us();
        part.freezes = self.freezes;
    }
}

fn decode_loop(shared: &ReceiveShared, mut core: DecodeCore) {
    loop {
        let batch = {
            let mut state = lock(&shared.decode);
            while state.queue.is_empty() && !shared.stop.load(Ordering::Acquire) {
                // Woken by a frame or by stop; the timeout publishes the
                // statistics of an idle stream.
                let (next, _) = shared
                    .decode_ready
                    .wait_timeout(
                        state,
                        core::time::Duration::from_micros(STATS_INTERVAL_US.unsigned_abs()),
                    )
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                state = next;
                if state.queue.is_empty() {
                    break;
                }
            }
            if shared.stop.load(Ordering::Acquire) {
                break;
            }
            core::mem::take(&mut state.queue)
        };
        if !batch.is_empty() {
            core.run_batch(shared, batch);
        }
        core.publish_stats(shared, now_us(), false);
    }
    core.publish_stats(shared, now_us(), true);
    // The decoder is dropped here, on the thread that owned it.
}
