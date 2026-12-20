//! The send pipeline of one published track: source, pacing, admission,
//! scaling, encoder, packetisation, transport.
//!
//! ```text
//!  capture thread                        encode thread
//!  ──────────────                        ─────────────
//!  source.next_frame ─► pacer ─► [latest frame slot] ─► admission (VideoSendController)
//!                                                       ─► scale (memory: here; GPU: the source's scaler)
//!                                                       ─► encoder (made, re-made, fallen back)
//!                                                       ─► frame stream ─► FrameTransport
//!  completions of the transport ─────────────────────► controller accounting, keyframes
//! ```
//!
//! Two threads, as in the C++ (the capture callback and `App::encode_loop`):
//! the capture thread never waits for the encoder, it replaces the frame the
//! encoder has not taken yet ("latest frame wins"); the encode thread owns
//! the encoder and the send controller and does everything else.
//!
//! # The rules carried over from the C++
//!
//! - **Admission before encode** (`docs/video-pipeline.md`): a frame the
//!   controller does not admit is skipped before any work; `frame_seq` is
//!   stamped after encode, so the encoder's reference chain stays intact and
//!   no keyframe is needed. This is what fixed the slow motion of 1.1: an
//!   encoder fed faster than the link drains queues without bound.
//! - **Bitrate** follows the controller's published updates, clamped to
//!   [`VIDEO_MIN_BITRATE`]..=[`VIDEO_MAX_BITRATE`], in place
//!   ([`VideoEncoder::set_bitrate`]); an encoder that asks to be made anew
//!   for it ([`VideoEncoder::needs_reinit`]) is, at most every
//!   [`ENCODER_REINIT_MIN_INTERVAL_US`]. A new encoder starts at the
//!   controller's adapted bitrate, so a decrease survives a re-creation.
//! - **Keyframes** are forced for a new encoder, after a frame was lost on
//!   the sender's side (a failed encode, a send that did not go out: the
//!   controller's request), and for viewers' requests, at most one per
//!   second ([`crate::keyframe`]). The encoders send no periodic keyframes
//!   beyond the long safety interval.
//! - **A source that stands still** gives no frame (a window nothing moves
//!   in), and a keyframe has nothing to be made of: a viewer who came then
//!   would see nothing until something moved. So the capture thread keeps
//!   the newest frame the source gave while it lives on the graphics card
//!   (a counted handle; a frame in memory would be copied every time, and
//!   the sources that stand still hand out textures), and sends it again
//!   when the source has been still for [`MAX_SOURCE_WAIT`] and a keyframe
//!   is owed.
//! - **The newest picture at the deadline** (new in 2.0; the C++ dropped a
//!   frame that came before its time): a frame the pacer does not take yet
//!   is held, a newer one takes its place, and when the deadline comes and
//!   nothing newer has, it goes on then, with the time it was captured at
//!   ([`crate::pacing`]). The picture viewers are left with is the last
//!   one captured, one frame interval after it at the latest.
//! - **A frame the server refused** for a limit of the publisher's roles
//!   is not a lost frame (this is new in 2.0: the C++ server enforced no
//!   limits). The pipeline holds, sends nothing for a second or more, and
//!   then one keyframe ([`crate::refusal`]); the send controller is not
//!   told of congestion. Lowering the target is the owner's part, which
//!   counts the holds ([`SendHandle::refusal_episodes`]).
//! - **`frame_seq`** starts at 0 with the pipeline and is never reset while
//!   it runs: a re-created encoder continues the sequence (a reset would
//!   look like a backward jump to every viewer's reorder buffer). A frame
//!   that was encoded but cannot be sent keeps its number, so viewers see
//!   the gap and wait for the keyframe that follows.
//! - **Resolution changes** (the captured size, the scale setting) make a
//!   new encoder at the new size; so do frame-rate changes, because the
//!   encoder interface has no way to change the rate in place and the rate
//!   control sizes its buffer in frame intervals.
//! - **A lost device** makes the next encoder come from the software codecs
//!   ([`crate::codecs`]); so do [`MAX_CONSECUTIVE_ENCODE_FAILURES`] failures
//!   in a row, and an encoder that cannot take the frames the source gives.
//!
//! # Departures from the C++
//!
//! - The capture time in the frame header is the time the frame was
//!   captured, carried through the encoder in the frame timestamp. The C++
//!   stamps the send time after encode ("the encode latency is steady");
//!   2.0 names the field the capture time, and an encoder that holds a frame
//!   would otherwise shift the viewers' playout.
//! - Admission is asked on the encode thread when it takes a frame, not in
//!   the capture callback: the controller is a plain value owned by one
//!   thread here. A frame the encoder is too slow for is replaced in the
//!   slot before admission sees it, which costs nothing either.
//! - Scaling of frames in system memory is done here, on the CPU
//!   ([`crate::sizing::scale_i420`]). Frames on the GPU are scaled on
//!   their device by the scaler the source gives with it
//!   ([`SendConfig::scaler`], [`crate::scale`]), to the same encode size;
//!   one already of that size goes to the encoder as it is. The C++ scales
//!   with a one-tap bilinear shader; the Direct3D 11 scaler here is a
//!   shader with a box filter, which filters properly beyond 2:1. Without a scaler
//!   (none given, or given up after failures) such frames go at their
//!   captured size, rounded to even, and neither the scale setting nor the
//!   size ceiling applies to them.

use std::fmt::Write as _;
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;

use bytes::Bytes;
use parties_encdec::{
    Attempt, BackendKind, Codec, CodecSet, EncodeError, EncodedFrame, EncoderConfig, EncoderInfo,
    GpuFrame, NativeHandle, Surface, VideoEncoder,
};
use parties_media::{
    ConnectionStatsSample, VIDEO_ADAPT_MIN_BITRATE, VIDEO_DEFAULT_BITRATE, VIDEO_MAX_BITRATE,
    VIDEO_MIN_BITRATE, VideoSendController, VideoSendControllerConfig,
};
use parties_proto::ids::TrackId;
use parties_proto::media::{VideoCodecId, VideoFlags, VideoFrameHeader, VideoLayer};
use thiserror::Error;

use crate::clock::{now_us, wire_ms};
use crate::codecs::Codecs;
use crate::delivery::{DeliveryMeter, moving_rate};
use crate::keyframe::{KeyframeDecision, KeyframeRequestGate};
use crate::limits::{
    ENCODE_TICK, ENCODER_REINIT_MIN_INTERVAL_US, ENCODER_RETRY_INTERVAL_US,
    MAX_CONSECUTIVE_ENCODE_FAILURES, MAX_FPS, MAX_SOURCE_WAIT, MIN_ENCODE_DIMENSION, MIN_FPS,
    RATE_WINDOW_US, STATS_INTERVAL_US,
};
use crate::meter::{DurationMeter, RateMeter};
use crate::pacing::{FramePacer, Paced};
use crate::refusal::{HoldDecision, RefusalHold};
use crate::scale::{GpuScaler, MAX_CONSECUTIVE_SCALE_FAILURES, ScaleError, ScalerFactory, fits};
use crate::sizing::{Scale, encode_size, even, scale_i420};
use crate::source::{CapturedFrame, SourceError, SourceRequest, VideoSource};
use crate::stats::{SendDrop, SendDrops, SendStats};
use crate::sync::{LatestSlot, lock, spawn_counted};
use crate::transport::{
    CompletionCounters, FrameCompletion, FrameTransport, NewestSeq, OutgoingFrame, pack_prefix,
};

/// The floor of a camera's adapted bitrate: a webcam stays watchable far
/// below the screen-share floor (no text to read), so congestion may push
/// it lower before frames are dropped (`reset_video_sender`,
/// `client/src/app_core.cpp`).
pub const CAMERA_MIN_BITRATE_BPS: u32 = 250_000;

/// How a send pipeline starts.
#[derive(Clone, Debug)]
pub struct SendConfig {
    /// The published track.
    pub track: TrackId,
    /// Frames per second, clamped to [`MIN_FPS`]..=[`MAX_FPS`].
    pub fps: u32,
    /// The user's ceiling, in bits per second, clamped to
    /// [`VIDEO_MIN_BITRATE`]..=[`VIDEO_MAX_BITRATE`].
    pub target_bitrate_bps: u32,
    /// The floor of the adaptation, in bits per second
    /// ([`VIDEO_ADAPT_MIN_BITRATE`] for a screen,
    /// [`CAMERA_MIN_BITRATE_BPS`] for a camera); lowered to the target when
    /// above it.
    pub min_bitrate_bps: u32,
    /// The codec to try first.
    pub preferred_codec: Codec,
    /// The codecs every viewer in the room can decode
    /// (`08-client-design.md` section 5.3).
    pub allowed_codecs: CodecSet,
    /// The scale setting.
    pub scale: Scale,
    /// The largest encode size, if any (a camera preset).
    pub max_size: Option<(u32, u32)>,
    /// The Direct3D 11 device the source's textures live on, for the
    /// encoders that take textures (Windows).
    pub device: Option<NativeHandle>,
    /// The scaler of the source's frames on the GPU, on that device
    /// ([`crate::scale`]). `None`: such frames are encoded at their
    /// captured size.
    pub scaler: Option<ScalerFactory>,
    /// Overrides of the send controller's settings; the target and the
    /// floor above win over the ones in it.
    pub controller: VideoSendControllerConfig,
}

impl SendConfig {
    /// A screen share of `track` with the defaults of the C++: 30 frames per
    /// second, 2 Mbps, AV1 preferred, every codec allowed, full scale.
    #[must_use]
    pub fn new(track: TrackId) -> Self {
        Self {
            track,
            fps: 30,
            target_bitrate_bps: VIDEO_DEFAULT_BITRATE,
            min_bitrate_bps: VIDEO_ADAPT_MIN_BITRATE,
            preferred_codec: Codec::Av1,
            allowed_codecs: CodecSet::ALL,
            scale: Scale::Full,
            max_size: None,
            device: None,
            scaler: None,
            controller: VideoSendControllerConfig::default(),
        }
    }

    /// The controller's settings for this configuration
    /// (`AppCore::reset_video_sender`).
    #[must_use]
    pub fn controller_config(&self) -> VideoSendControllerConfig {
        let target = self
            .target_bitrate_bps
            .clamp(VIDEO_MIN_BITRATE, VIDEO_MAX_BITRATE);
        VideoSendControllerConfig {
            target_bitrate_bps: target,
            min_bitrate_bps: self.min_bitrate_bps.min(target),
            ..self.controller
        }
    }
}

/// Why a send pipeline could not start.
#[derive(Debug, Error)]
pub enum StartError {
    /// The source refused to start.
    #[error("the source did not start: {0}")]
    Source(#[from] SourceError),
    /// A thread could not be made.
    #[error("a pipeline thread could not be started: {0}")]
    Thread(#[from] std::io::Error),
}

/// What the pipeline's threads share with its handles.
#[derive(Debug)]
struct SendShared {
    track: TrackId,
    stop: AtomicBool,
    slot: LatestSlot<CapturedFrame>,
    counters: Arc<CompletionCounters>,

    fps: AtomicU32,
    /// Bumped when the size settings or the codecs change.
    settings_generation: AtomicU64,
    settings: Mutex<Settings>,
    pending_target_bps: Mutex<Option<u32>>,
    connection_stats: Mutex<Option<ConnectionStatsSample>>,

    keyframe_gate: Mutex<KeyframeRequestGate>,
    keyframe_wanted: AtomicBool,
    keyframe_requests: AtomicU64,
    keyframe_requests_coalesced: AtomicU64,
    /// The encode thread owes a keyframe and has no frame to make it of:
    /// the capture thread sends the newest frame again when the source
    /// stands still.
    repeat_wanted: AtomicBool,
    /// How often the capture thread sent a frame again.
    frames_repeated: AtomicU64,
    /// How often the pipeline began to hold after a refusal.
    refusal_episodes: AtomicU64,
    /// When it last began to ([`now_us`]).
    refusal_episode_us: AtomicI64,
    /// The newest frame the server reported as refused
    /// ([`SendHandle::on_refusal_reported`]) that the encode thread has
    /// not looked at.
    reported_refused: NewestSeq,

    // The capture thread's counters.
    frames_delivered: AtomicU64,
    frames_paced: AtomicU64,
    /// Frames that were held for their deadline and went on at it.
    frames_held: AtomicU64,
    /// How often the pacer re-anchored its deadline after a stall.
    pacer_stalls: AtomicU64,
    /// The rhythm of the source's deliveries.
    delivery: Mutex<DeliveryMeter>,
    drops_pacing: AtomicU64,
    drops_too_small: AtomicU64,
    drops_superseded: AtomicU64,
    source_error: Mutex<Option<SourceError>>,

    stats: Mutex<SendStats>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Settings {
    scale: Scale,
    max_size: Option<(u32, u32)>,
    preferred_codec: Codec,
    allowed_codecs: CodecSet,
}

/// A clonable handle to a running send pipeline: what the engine and the
/// transport call from any thread. Nothing here waits for the pipeline.
#[derive(Clone, Debug)]
pub struct SendHandle {
    shared: Arc<SendShared>,
}

impl SendHandle {
    /// The published track.
    #[must_use]
    pub fn track(&self) -> TrackId {
        self.shared.track
    }

    /// A viewer asked for a keyframe (a datagram of type `0x02` from the
    /// server). Forced on the next frame unless one was forced less than a
    /// second ago ([`crate::keyframe`]).
    pub fn request_keyframe(&self) -> KeyframeDecision {
        self.shared.keyframe_requests.fetch_add(1, Ordering::AcqRel);
        let decision = lock(&self.shared.keyframe_gate).offer(now_us());
        match decision {
            KeyframeDecision::Accepted => {
                self.shared.keyframe_wanted.store(true, Ordering::Release)
            }
            KeyframeDecision::Coalesced => {
                self.shared
                    .keyframe_requests_coalesced
                    .fetch_add(1, Ordering::AcqRel);
            }
        }
        decision
    }

    /// The user moved the bitrate ceiling, in bits per second (clamped to
    /// [`VIDEO_MIN_BITRATE`]..=[`VIDEO_MAX_BITRATE`]). A lower ceiling
    /// reaches the encoder on its next frame.
    pub fn set_target_bitrate(&self, bps: u32) {
        *lock(&self.shared.pending_target_bps) =
            Some(bps.clamp(VIDEO_MIN_BITRATE, VIDEO_MAX_BITRATE));
        self.shared.slot.wake();
    }

    /// Changes the frame rate (clamped to [`MIN_FPS`]..=[`MAX_FPS`]). The
    /// encoder is made anew at the new rate.
    pub fn set_frame_rate(&self, fps: u32) {
        self.shared
            .fps
            .store(fps.clamp(MIN_FPS, MAX_FPS), Ordering::Release);
    }

    /// Changes the scale setting and the largest encode size. A change of
    /// the encode size makes a new encoder.
    pub fn set_scale(&self, scale: Scale, max_size: Option<(u32, u32)>) {
        let mut settings = lock(&self.shared.settings);
        settings.scale = scale;
        settings.max_size = max_size;
        self.shared
            .settings_generation
            .fetch_add(1, Ordering::AcqRel);
    }

    /// Changes the codecs: the room's members changed what they can decode
    /// (`03-protocol-v2.md` section 6.3). The encoder is made anew, and the
    /// switch happens at its first frame, a keyframe.
    pub fn set_codecs(&self, preferred: Codec, allowed: CodecSet) {
        let mut settings = lock(&self.shared.settings);
        settings.preferred_codec = preferred;
        settings.allowed_codecs = allowed;
        self.shared
            .settings_generation
            .fetch_add(1, Ordering::AcqRel);
    }

    /// A reading of the connection's statistics (round-trip time, loss):
    /// give one per tick of the engine while the share runs.
    pub fn on_connection_stats(&self, sample: ConnectionStatsSample) {
        *lock(&self.shared.connection_stats) = Some(sample);
    }

    /// The last published statistics.
    #[must_use]
    pub fn stats(&self) -> SendStats {
        *lock(&self.shared.stats)
    }

    /// How often the pipeline began to hold because the server refused its
    /// frames for a limit of the publisher's roles ([`crate::refusal`]).
    /// Current at once, unlike the statistics: the owner reads it to lower
    /// the target bitrate or the frame rate while the pipeline holds, so
    /// that the keyframe after the hold is encoded at the lower rate.
    #[must_use]
    pub fn refusal_episodes(&self) -> u64 {
        self.shared.refusal_episodes.load(Ordering::Acquire)
    }

    /// How often a frame was sent a second time because the source stood
    /// still and a keyframe was owed, or because the pacer had dropped the
    /// last frame before the source stood still.
    #[must_use]
    pub fn frames_repeated(&self) -> u64 {
        self.shared.frames_repeated.load(Ordering::Acquire)
    }

    /// When the pipeline last began to hold, on [`now_us`]: what the
    /// owner had sent by then is what the refusal was about.
    #[must_use]
    pub fn refusal_episode_us(&self) -> i64 {
        self.shared.refusal_episode_us.load(Ordering::Acquire)
    }

    /// The server reported that it refused frames of the track for a limit
    /// of the publisher's roles, the newest of them with this `frame_seq`
    /// (the `FramesRefused` event, `docs/rust-rewrite/03-protocol-v2.md`
    /// section 6.3). It is answered like a frame whose stream was seen to
    /// be stopped ([`FrameCompletion::refused`]), and counted once with
    /// it: a report of frames from before the keyframe of the hold that
    /// runs, or while the pipeline holds, changes nothing
    /// ([`crate::refusal`]). The report always arrives; the stop only
    /// while the frame is not acknowledged whole.
    pub fn on_refusal_reported(&self, last_frame_seq: u32) {
        self.shared.reported_refused.note(last_frame_seq);
        self.shared.slot.wake();
    }

    /// Why the source stopped, if it did. The share is over then; the
    /// engine stops the pipeline.
    #[must_use]
    pub fn source_error(&self) -> Option<SourceError> {
        lock(&self.shared.source_error).clone()
    }
}

/// A running send pipeline. Stopping it, or dropping it, joins its threads.
#[derive(Debug)]
pub struct SendPipeline {
    handle: SendHandle,
    capture: Option<JoinHandle<()>>,
    encode: Option<JoinHandle<()>>,
}

impl SendPipeline {
    /// Starts `source` and the pipeline's two threads.
    ///
    /// # Errors
    ///
    /// [`StartError`] when the source refuses to start or a thread cannot
    /// be made. Nothing keeps running then.
    pub fn start(
        config: SendConfig,
        mut source: Box<dyn VideoSource>,
        codecs: Codecs,
        transport: Box<dyn FrameTransport>,
    ) -> Result<Self, StartError> {
        let fps = config.fps.clamp(MIN_FPS, MAX_FPS);
        source.start(&SourceRequest {
            fps,
            max_size: config.max_size,
        })?;
        let shared = Arc::new(SendShared {
            track: config.track,
            stop: AtomicBool::new(false),
            slot: LatestSlot::new(),
            counters: Arc::new(CompletionCounters::default()),
            fps: AtomicU32::new(fps),
            settings_generation: AtomicU64::new(0),
            settings: Mutex::new(Settings {
                scale: config.scale,
                max_size: config.max_size,
                preferred_codec: config.preferred_codec,
                allowed_codecs: config.allowed_codecs,
            }),
            pending_target_bps: Mutex::new(None),
            connection_stats: Mutex::new(None),
            keyframe_gate: Mutex::new(KeyframeRequestGate::new()),
            keyframe_wanted: AtomicBool::new(false),
            keyframe_requests: AtomicU64::new(0),
            keyframe_requests_coalesced: AtomicU64::new(0),
            repeat_wanted: AtomicBool::new(false),
            frames_repeated: AtomicU64::new(0),
            refusal_episodes: AtomicU64::new(0),
            refusal_episode_us: AtomicI64::new(0),
            reported_refused: NewestSeq::default(),
            frames_delivered: AtomicU64::new(0),
            frames_paced: AtomicU64::new(0),
            frames_held: AtomicU64::new(0),
            pacer_stalls: AtomicU64::new(0),
            delivery: Mutex::new(DeliveryMeter::new()),
            drops_pacing: AtomicU64::new(0),
            drops_too_small: AtomicU64::new(0),
            drops_superseded: AtomicU64::new(0),
            source_error: Mutex::new(None),
            stats: Mutex::new(SendStats::default()),
        });

        let encode_shared = Arc::clone(&shared);
        let core = SendCore::new(&config, Arc::clone(&shared.counters), codecs, transport);
        let encode = spawn_counted("video-encode", move || encode_loop(&encode_shared, core))?;

        let capture_shared = Arc::clone(&shared);
        let capture = match spawn_counted("video-capture", move || {
            capture_loop(&capture_shared, source);
        }) {
            Ok(capture) => capture,
            Err(error) => {
                shared.stop.store(true, Ordering::Release);
                shared.slot.close();
                let _ = encode.join();
                return Err(StartError::Thread(error));
            }
        };

        Ok(Self {
            handle: SendHandle { shared },
            capture: Some(capture),
            encode: Some(encode),
        })
    }

    /// A handle for other threads.
    #[must_use]
    pub fn handle(&self) -> SendHandle {
        self.handle.clone()
    }

    /// Stops capturing and encoding and joins the threads. Frames already
    /// handed to the transport stay with it. Idempotent.
    pub fn stop(&mut self) {
        let shared = &self.handle.shared;
        shared.stop.store(true, Ordering::Release);
        shared.slot.close();
        // A thread that panicked has nothing left to clean up.
        if let Some(capture) = self.capture.take() {
            let _ = capture.join();
        }
        if let Some(encode) = self.encode.take() {
            let _ = encode.join();
        }
    }
}

impl core::ops::Deref for SendPipeline {
    type Target = SendHandle;

    fn deref(&self) -> &SendHandle {
        &self.handle
    }
}

impl Drop for SendPipeline {
    fn drop(&mut self) {
        self.stop();
    }
}

// ---------------------------------------------------------------------------
// The capture thread
// ---------------------------------------------------------------------------

/// Pulls frames from the source, paces them and puts them in the slot.
fn capture_loop(shared: &SendShared, mut source: Box<dyn VideoSource>) {
    let mut fps = shared.fps.load(Ordering::Acquire);
    let mut pacer = FramePacer::new(fps);
    // The newest frame the source gave, while it can be sent again for a
    // keyframe that is owed.
    let mut newest: Option<CapturedFrame> = None;
    // The frame the pacer holds for its deadline.
    let mut held: Option<CapturedFrame> = None;
    // When the source last gave a frame.
    let mut last_delivery_us: Option<i64> = None;
    while !shared.stop.load(Ordering::Acquire) {
        let wanted = shared.fps.load(Ordering::Acquire);
        if wanted != fps {
            fps = wanted;
            pacer.set_fps(fps);
            source.set_rate(fps);
        }
        // No longer than until the held frame is due.
        let timeout = pacer
            .held_due_in_us(now_us())
            .map_or(MAX_SOURCE_WAIT, |due_in| {
                Duration::from_micros(due_in.unsigned_abs()).min(MAX_SOURCE_WAIT)
            });
        match source.next_frame(timeout) {
            Ok(Some(frame)) => {
                shared.frames_delivered.fetch_add(1, Ordering::AcqRel);
                lock(&shared.delivery).on_delivery(frame.capture_us, &source.last_frame_detail());
                last_delivery_us = Some(frame.capture_us);
                // A newer frame takes the place of the held one, which the
                // source may have written this one over.
                if held.take().is_some() {
                    shared.drops_pacing.fetch_add(1, Ordering::AcqRel);
                    pacer.drop_held();
                }
                if frame.frame.width < MIN_ENCODE_DIMENSION
                    || frame.frame.height < MIN_ENCODE_DIMENSION
                {
                    shared.drops_too_small.fetch_add(1, Ordering::AcqRel);
                    source.last_frame_used(false);
                    continue;
                }
                newest = can_repeat(&frame).then(|| frame.clone());
                match pacer.offer(frame.capture_us) {
                    Paced::Send => {
                        source.last_frame_used(true);
                        shared.frames_paced.fetch_add(1, Ordering::AcqRel);
                        if shared.slot.put(frame).is_some() {
                            shared.drops_superseded.fetch_add(1, Ordering::AcqRel);
                        }
                    }
                    Paced::Hold => {
                        source.last_frame_used(false);
                        held = Some(frame);
                    }
                }
                shared.pacer_stalls.store(pacer.stalls(), Ordering::Release);
            }
            // The source gave nothing in time. The held frame goes on
            // when its deadline has come; the newest frame goes again
            // when the source stands still and a keyframe is owed that
            // nothing else would be made of.
            Ok(None) => {
                let now = now_us();
                if pacer.take_held(now) {
                    shared.pacer_stalls.store(pacer.stalls(), Ordering::Release);
                    let Some(frame) = held.take() else {
                        continue;
                    };
                    // It goes on after all: the source keeps it. With the
                    // time it was captured at, which its sound is of: a
                    // picture held for up to an interval and stamped with
                    // its deadline would be shown that much behind its
                    // sound.
                    source.last_frame_used(true);
                    shared.frames_held.fetch_add(1, Ordering::AcqRel);
                    shared.frames_paced.fetch_add(1, Ordering::AcqRel);
                    if shared.slot.put(frame).is_some() {
                        shared.drops_superseded.fetch_add(1, Ordering::AcqRel);
                    }
                    continue;
                }
                let still = held.is_none()
                    && last_delivery_us.is_none_or(|last| {
                        now.saturating_sub(last)
                            >= i64::try_from(MAX_SOURCE_WAIT.as_micros()).unwrap_or(i64::MAX)
                    });
                if !still {
                    continue;
                }
                let owed = shared.repeat_wanted.swap(false, Ordering::AcqRel)
                    || shared.keyframe_wanted.load(Ordering::Acquire);
                if owed && let Some(frame) = &newest {
                    shared.frames_repeated.fetch_add(1, Ordering::AcqRel);
                    shared.frames_paced.fetch_add(1, Ordering::AcqRel);
                    if shared.slot.put(picture_of(frame.clone(), now)).is_some() {
                        shared.drops_superseded.fetch_add(1, Ordering::AcqRel);
                    }
                }
            }
            Err(error) => {
                *lock(&shared.source_error) = Some(error);
                break;
            }
        }
    }
    source.stop();
}

/// `frame` as a picture of `now_us`: the source gave nothing newer since
/// it was captured, so it is what the source shows now. Its times move on
/// by as long as it waited, in the units of each (the timestamp of a frame
/// counts 100 ns).
fn picture_of(mut frame: CapturedFrame, now_us: i64) -> CapturedFrame {
    let waited = now_us.saturating_sub(frame.capture_us).max(0);
    frame.capture_us = frame.capture_us.saturating_add(waited);
    frame.frame.timestamp = frame
        .frame
        .timestamp
        .saturating_add(waited.saturating_mul(10));
    frame
}

/// Whether a captured frame can be kept to be sent again: one on the
/// graphics card is a counted handle, one in memory would be copied whole
/// for every frame captured.
const fn can_repeat(frame: &CapturedFrame) -> bool {
    !matches!(frame.frame.surface, Surface::I420(_) | Surface::Nv12(_))
}

// ---------------------------------------------------------------------------
// The encode thread
// ---------------------------------------------------------------------------

fn encode_loop(shared: &SendShared, mut core: SendCore) {
    while !shared.stop.load(Ordering::Acquire) {
        let frame = shared.slot.take(ENCODE_TICK);
        if shared.stop.load(Ordering::Acquire) {
            break;
        }
        let now = now_us();
        core.feedback(shared, now);
        let waited_in_vain = frame.is_none();
        if let Some(frame) = frame {
            core.process(shared, frame, now);
        }
        // A keyframe that is owed and has nothing to be made of: the
        // capture thread sends its newest frame again if the source
        // stands still. Said anew on every turn, so that a wish from
        // before a frame came (the first turn of a share is one) does not
        // stand until the source next stands still and cost a frame sent
        // twice for nothing.
        shared
            .repeat_wanted
            .store(waited_in_vain && core.owes_keyframe(), Ordering::Release);
        core.publish_stats(shared, now_us(), false);
    }
    // The encoder and the transport are dropped here, on the thread that
    // owned them.
    core.publish_stats(shared, now_us(), true);
}

/// The encoder that is in use, with what it was made for.
struct ActiveEncoder {
    encoder: Box<dyn VideoEncoder>,
    info: EncoderInfo,
    /// The size frames are scaled to before the encoder.
    width: u32,
    height: u32,
    fps: u32,
    settings_generation: u64,
}

/// The scaler of frames on the GPU, as far as the encode thread got with it.
enum ScalerState {
    /// Not made yet, or dropped after a lost device: made by the factory
    /// when a frame needs it.
    Idle,
    /// Made.
    Ready(Box<dyn GpuScaler>),
    /// None was given, or it could not be made, or failed too often: frames
    /// on the GPU go at their captured size ([`crate::scale`]).
    Unavailable,
}

/// Everything the encode thread owns.
struct SendCore {
    track: TrackId,
    counters: Arc<CompletionCounters>,
    codecs: Codecs,
    transport: Box<dyn FrameTransport>,
    device: Option<NativeHandle>,
    controller: VideoSendController,

    scaler_factory: Option<ScalerFactory>,
    scaler: ScalerState,
    /// Scale failures in a row (other than a lost device).
    scale_failures: u32,
    /// Frames scaled on the GPU.
    gpu_scaled: u64,

    encoder: Option<ActiveEncoder>,
    /// Make encoders from the software codecs from now on.
    use_software: bool,
    /// No encoder creation before then.
    retry_after_us: Option<i64>,
    /// The last re-creation for a bitrate change.
    last_reinit_us: Option<i64>,
    consecutive_failures: u32,
    /// The next encoded frame must be a keyframe.
    force_keyframe: bool,
    /// The bitrate the encoder runs at, as last published by the controller.
    bitrate_bps: u32,
    /// The ceiling the controller adapts below, as last asked for.
    target_bps: u32,
    frame_seq: u32,
    /// The answer to frames the server refused for a limit.
    refusal: RefusalHold,

    drops: SendDrops,
    frames_submitted: u64,
    frames_encoded: u64,
    frames_sent: u64,
    keyframes_sent: u64,
    encoders_created: u64,
    peak_outstanding: i64,
    sent: RateMeter,
    encode_time: DurationMeter,
    last_stats_us: Option<i64>,
    paced_at: Option<RatesAt>,
    fps_captured: f64,
    fps_delivered: f64,
    fps_moving: f64,
    moving_share: f64,
}

/// The capture thread's counts at the start of a rate window.
#[derive(Clone, Copy, Debug)]
struct RatesAt {
    at_us: i64,
    paced: u64,
    delivered: u64,
    still_us: i64,
}

impl SendCore {
    fn new(
        config: &SendConfig,
        counters: Arc<CompletionCounters>,
        codecs: Codecs,
        transport: Box<dyn FrameTransport>,
    ) -> Self {
        let controller_config = config.controller_config();
        let mut controller = VideoSendController::new(controller_config);
        let bitrate_bps = controller
            .take_bitrate_update()
            .unwrap_or_else(|| controller.bitrate_bps())
            .clamp(VIDEO_MIN_BITRATE, VIDEO_MAX_BITRATE);
        Self {
            track: config.track,
            counters,
            codecs,
            transport,
            device: config.device.clone(),
            controller,
            scaler_factory: config.scaler.clone(),
            scaler: if config.scaler.is_some() {
                ScalerState::Idle
            } else {
                ScalerState::Unavailable
            },
            scale_failures: 0,
            gpu_scaled: 0,
            encoder: None,
            use_software: false,
            retry_after_us: None,
            last_reinit_us: None,
            consecutive_failures: 0,
            force_keyframe: true,
            bitrate_bps,
            target_bps: controller_config.target_bitrate_bps,
            frame_seq: 0,
            refusal: RefusalHold::new(),
            drops: SendDrops::default(),
            frames_submitted: 0,
            frames_encoded: 0,
            frames_sent: 0,
            keyframes_sent: 0,
            encoders_created: 0,
            peak_outstanding: 0,
            sent: RateMeter::new(),
            encode_time: DurationMeter::new(),
            last_stats_us: None,
            paced_at: None,
            fps_captured: 0.0,
            fps_delivered: 0.0,
            fps_moving: 0.0,
            moving_share: 0.0,
        }
    }

    /// Takes what the transport and the engine reported, ticks the
    /// controller and applies its bitrate decision.
    fn feedback(&mut self, shared: &SendShared, now: i64) {
        let done = shared.counters.take();
        if done.bytes > 0 {
            self.controller
                .on_completed(usize::try_from(done.bytes).unwrap_or(usize::MAX));
        }
        for _ in 0..done.failed {
            self.controller.on_send_failed();
        }
        self.drops.add_n(SendDrop::SendFailed, done.failed);
        // A frame the server refused for a limit: its bytes are accounted
        // for above, and that is all the controller hears of it. The path
        // carried the frame; the answer is a hold and one keyframe.
        self.drops.add_n(SendDrop::Refused, done.refused);
        // The stops the transport saw, and what the server reported: the
        // same frames, mostly, and one episode whichever comes first.
        for newest in [done.newest_refused, shared.reported_refused.take()]
            .into_iter()
            .flatten()
        {
            if self.refusal.on_refused(newest, now) {
                shared.refusal_episode_us.store(now, Ordering::Release);
                shared.refusal_episodes.fetch_add(1, Ordering::AcqRel);
            }
        }
        if let Some(sample) = lock(&shared.connection_stats).take() {
            self.controller.on_connection_stats(now, &sample);
        }
        if let Some(target) = lock(&shared.pending_target_bps).take() {
            if target != self.target_bps {
                tracing::info!(
                    track = self.track.0,
                    from_kbps = self.target_bps / 1000,
                    to_kbps = target / 1000,
                    "the ceiling of a share's bitrate changed"
                );
            }
            self.target_bps = target;
            self.controller.set_target_bitrate(target);
        }
        self.controller.tick(now);
        self.peak_outstanding = self
            .peak_outstanding
            .max(self.controller.outstanding_bytes());
        if let Some(update) = self.controller.take_bitrate_update() {
            let update = update.clamp(VIDEO_MIN_BITRATE, VIDEO_MAX_BITRATE);
            if update != self.bitrate_bps {
                // The send controller moved the encoder's bitrate: down
                // for a queue that stands or frames it turned away, back
                // up toward the ceiling when the link is clean.
                let controller = self.controller.stats();
                tracing::info!(
                    track = self.track.0,
                    from_kbps = self.bitrate_bps / 1000,
                    to_kbps = update / 1000,
                    ceiling_kbps = self.target_bps / 1000,
                    queue_ms = controller.queue_delay_ms,
                    acknowledged_kbps = controller.goodput_bps / 1000,
                    rtt_ms = controller.rtt_us / 1000,
                    "the encoder's bitrate of a share changed"
                );
            }
            self.bitrate_bps = update;
            if let Some(active) = &mut self.encoder {
                active.encoder.set_bitrate(self.bitrate_bps);
            }
        }
        // An encoder that cannot reach the new bitrate in place is made
        // anew, not more often than every two seconds.
        if self
            .encoder
            .as_ref()
            .is_some_and(|active| active.encoder.needs_reinit())
            && self
                .last_reinit_us
                .is_none_or(|last| now.saturating_sub(last) >= ENCODER_REINIT_MIN_INTERVAL_US)
        {
            self.last_reinit_us = Some(now);
            self.encoder = None;
        }
    }

    /// One captured frame, from admission to the transport.
    /// Whether a keyframe is owed that the next frame is to be: for a new
    /// encoder, after a loss on this side, after a hold.
    fn owes_keyframe(&mut self) -> bool {
        if self.controller.take_keyframe_request() {
            self.force_keyframe = true;
        }
        self.force_keyframe
    }

    fn process(&mut self, shared: &SendShared, captured: CapturedFrame, now: i64) {
        // After a refusal nothing is encoded until the hold is over: the
        // server would refuse it, and the first frame after the hold is a
        // keyframe anyway.
        match self.refusal.decide(now) {
            HoldDecision::Hold => {
                self.drops.add(SendDrop::LimitHold);
                return;
            }
            // Asked for until a frame reaches the encoder, also when this
            // one does not (admission, no encoder).
            HoldDecision::Keyframe => self.force_keyframe = true,
            HoldDecision::Send => {}
        }
        if !self.controller.admit_frame() {
            self.drops.add(SendDrop::Admission);
            return;
        }
        let settings = *lock(&shared.settings);
        let generation = shared.settings_generation.load(Ordering::Acquire);
        let fps = shared.fps.load(Ordering::Acquire);
        let frame = captured.frame;
        // Frames in memory are scaled here, frames on the GPU by the
        // source's scaler; without one they go at their captured size (see
        // the module documentation).
        let wanted = encode_size(frame.width, frame.height, settings.scale, settings.max_size);
        let in_memory = matches!(frame.surface, Surface::I420(_));
        let scaled = in_memory || self.gpu_scaler_for(&frame, wanted);
        let (width, height) = if scaled {
            wanted
        } else {
            (
                even(frame.width).max(MIN_ENCODE_DIMENSION),
                even(frame.height).max(MIN_ENCODE_DIMENSION),
            )
        };

        let stale = self.encoder.as_ref().is_none_or(|active| {
            active.width != width
                || active.height != height
                || active.fps != fps
                || active.settings_generation != generation
        });
        if stale
            && !self.make_encoder(
                &frame, width, height, scaled, fps, settings, generation, now,
            )
        {
            self.drops.add(SendDrop::NoEncoder);
            return;
        }

        let input = if in_memory {
            prepare_in_memory(frame, width, height)
        } else if scaled {
            self.scale_on_gpu(frame, width, height)
        } else {
            Some(frame)
        };
        let Some(input) = input else {
            self.drops.add(SendDrop::Convert);
            return;
        };

        let force = core::mem::take(&mut self.force_keyframe)
            | self.controller.take_keyframe_request()
            | shared.keyframe_wanted.swap(false, Ordering::AcqRel);
        let Some(active) = &mut self.encoder else {
            return;
        };
        self.frames_submitted = self.frames_submitted.saturating_add(1);
        let started = now_us();
        let result = active.encoder.encode(&input, force);
        let finished = now_us();
        self.encode_time
            .add(finished, finished.saturating_sub(started));

        match result {
            Ok(Some(encoded)) => {
                self.consecutive_failures = 0;
                self.frames_encoded = self.frames_encoded.saturating_add(1);
                let info = active.info;
                if let Some(keyframe_seq) = self.send(encoded, info, finished)
                    && self.refusal.on_keyframe_sent(keyframe_seq, finished)
                {
                    // The keyframe of a hold answers the viewers' requests
                    // of this second as well.
                    lock(&shared.keyframe_gate).note_forced(finished);
                }
            }
            Ok(None) => {
                self.consecutive_failures = 0;
                // Rate control skipped it (a forced keyframe stays pending
                // in the encoder), or the encoder holds it. A keyframe that
                // was asked for is still owed: asked for again, it is made
                // of the next frame, also one that is sent a second time.
                self.force_keyframe |= force;
                self.drops.add(SendDrop::EncoderSkipped);
            }
            Err(error) => self.on_encode_error(&error),
        }
    }

    /// Whether a frame on the GPU will be scaled to `wanted`: one that is
    /// of that size already needs no scaler and is "scaled" as it is; one
    /// that is not needs a scaler, which is made here the first time.
    /// `false` when there is none (see the module documentation).
    fn gpu_scaler_for(&mut self, frame: &GpuFrame, wanted: (u32, u32)) -> bool {
        if fits(frame, wanted.0, wanted.1) {
            return true;
        }
        if matches!(self.scaler, ScalerState::Idle) {
            let made = self.scaler_factory.as_ref().map(ScalerFactory::create);
            self.scaler = match made {
                Some(Ok(scaler)) => ScalerState::Ready(scaler),
                // A device without a scaler, or one that was lost: the
                // frames go at their captured size from now on.
                Some(Err(_)) | None => ScalerState::Unavailable,
            };
        }
        matches!(self.scaler, ScalerState::Ready(_))
    }

    /// A frame on the GPU at `width` x `height`: as it is when it has that
    /// size, scaled otherwise. `None` when it could not be scaled; what
    /// follows a failure is in the module documentation of
    /// [`crate::scale`].
    fn scale_on_gpu(&mut self, frame: GpuFrame, width: u32, height: u32) -> Option<GpuFrame> {
        if fits(&frame, width, height) {
            return Some(frame);
        }
        let ScalerState::Ready(scaler) = &mut self.scaler else {
            return None;
        };
        match scaler.scale(&frame, width, height) {
            Ok(scaled) => {
                self.scale_failures = 0;
                self.gpu_scaled = self.gpu_scaled.saturating_add(1);
                Some(scaled)
            }
            Err(ScaleError::DeviceLost) => {
                // As for the encoder's lost device: the next encoder comes
                // from the software codecs, and the scaler is made anew.
                self.scaler = ScalerState::Idle;
                self.scale_failures = 0;
                self.encoder = None;
                self.use_software = true;
                self.force_keyframe = true;
                None
            }
            Err(_) => {
                self.scale_failures = self.scale_failures.saturating_add(1);
                if self.scale_failures >= MAX_CONSECUTIVE_SCALE_FAILURES {
                    self.scaler = ScalerState::Unavailable;
                }
                self.force_keyframe = true;
                None
            }
        }
    }

    /// Makes an encoder for the frame. `false` when none could be made.
    /// `scaled`: the frames will reach it at its own size.
    #[allow(clippy::too_many_arguments)]
    fn make_encoder(
        &mut self,
        frame: &GpuFrame,
        width: u32,
        height: u32,
        scaled: bool,
        fps: u32,
        settings: Settings,
        generation: u64,
        now: i64,
    ) -> bool {
        if self.retry_after_us.is_some_and(|after| now < after) {
            return false;
        }
        // The old one goes first: hardware encoders are a scarce resource.
        self.encoder = None;
        let mut config = EncoderConfig::new(width, height);
        config.input_width = frame.width;
        config.input_height = frame.height;
        if scaled {
            // Scaled before it, so the encoder sees frames of its own size.
            config.input_width = width;
            config.input_height = height;
        }
        config.fps = fps;
        config.bitrate = self.bitrate_bps;
        config.preferred_codec = settings.preferred_codec;
        config.allowed_codecs = settings.allowed_codecs;
        if !config.allowed_codecs.contains(config.preferred_codec) {
            // A preferred codec outside the room's set: the best allowed.
            if let Some(best) = config.allowed_codecs.iter().next() {
                config.preferred_codec = best;
            }
        }
        config.device = self.device.clone();
        match self.codecs.create_encoder(&config, self.use_software) {
            Ok(created) => {
                let info = created.instance.info();
                tracing::info!(
                    track = self.track.0,
                    backend = %info.backend,
                    codec = %info.codec,
                    width = info.width,
                    height = info.height,
                    captured_width = frame.width,
                    captured_height = frame.height,
                    scaled_before_it = scaled,
                    fps,
                    bitrate_kbps = config.bitrate / 1000,
                    ceiling_kbps = self.target_bps / 1000,
                    // What the encoder is, and why it is that: a software
                    // backend is chosen when the hardware gave up during
                    // the share, or when none could be made (each one
                    // that was tried is named with its reason).
                    software = is_software(&info),
                    after_hardware_fault = self.use_software,
                    on_device = config.device.is_some(),
                    tried_before = %tried(&created.failed),
                    "video encoder made"
                );
                self.encoder = Some(ActiveEncoder {
                    encoder: created.instance,
                    info,
                    width,
                    height,
                    fps,
                    settings_generation: generation,
                });
                self.encoders_created = self.encoders_created.saturating_add(1);
                self.retry_after_us = None;
                self.consecutive_failures = 0;
                self.force_keyframe = true;
                true
            }
            Err(error) => {
                tracing::warn!(
                    track = self.track.0,
                    %error,
                    width,
                    height,
                    software = self.use_software,
                    "no video encoder could be made"
                );
                if !self.use_software {
                    // Nothing in the primary chain worked: the software
                    // codecs are the last resort.
                    self.use_software = true;
                    return self.make_encoder(
                        frame, width, height, scaled, fps, settings, generation, now,
                    );
                }
                self.retry_after_us = Some(now.saturating_add(ENCODER_RETRY_INTERVAL_US));
                false
            }
        }
    }

    fn on_encode_error(&mut self, error: &EncodeError) {
        self.drops.add(SendDrop::EncodeFailed);
        self.controller.on_encoder_drop();
        self.force_keyframe = true;
        match error {
            EncodeError::DeviceLost { .. } | EncodeError::UnsupportedSurface { .. } => {
                self.encoder = None;
                self.use_software = true;
            }
            EncodeError::FrameSize { .. } => self.encoder = None,
            _ => {
                self.consecutive_failures = self.consecutive_failures.saturating_add(1);
                if self.consecutive_failures >= MAX_CONSECUTIVE_ENCODE_FAILURES {
                    self.encoder = None;
                    self.use_software = true;
                }
            }
        }
    }

    /// Packs an encoded frame into its stream and hands it over. Returns
    /// the sequence number of a keyframe that was handed over.
    fn send(&mut self, encoded: EncodedFrame, info: EncoderInfo, now: i64) -> Option<u32> {
        let frame_seq = self.frame_seq;
        // Stamped after encode; a frame that cannot be sent keeps its
        // number, so that viewers see the gap.
        self.frame_seq = self.frame_seq.wrapping_add(1);
        // The encoder carried the capture time in units of 100 ns.
        let capture_us = encoded.timestamp.div_euclid(10);
        let header = VideoFrameHeader {
            frame_seq,
            capture_ts_ms: wire_ms(capture_us),
            flags: if encoded.keyframe {
                VideoFlags::KEYFRAME
            } else {
                VideoFlags::EMPTY
            },
            layer: VideoLayer::BASE,
            codec: VideoCodecId::from(encoded.codec),
            width: u16::try_from(info.width).unwrap_or(u16::MAX),
            height: u16::try_from(info.height).unwrap_or(u16::MAX),
        };
        let prefix = match pack_prefix(self.track, &header, encoded.data.len()) {
            Ok(prefix) => prefix,
            Err(_) => {
                self.drops.add(SendDrop::TooLarge);
                self.controller.on_encoder_drop();
                self.force_keyframe = true;
                return None;
            }
        };
        let keyframe = encoded.keyframe;
        // The encoder's buffer becomes the payload without a copy.
        let payload = Bytes::from(encoded.data);
        let len = prefix.len() + payload.len();
        self.controller.on_enqueued(len);
        self.peak_outstanding = self
            .peak_outstanding
            .max(self.controller.outstanding_bytes());
        let completion = FrameCompletion::new(Arc::clone(&self.counters), len as u64, frame_seq);
        self.transport.send_frame(OutgoingFrame {
            track: self.track,
            header,
            prefix,
            payload,
            completion,
        });
        self.frames_sent = self.frames_sent.saturating_add(1);
        if keyframe {
            self.keyframes_sent = self.keyframes_sent.saturating_add(1);
        }
        self.sent.add(now, len);
        keyframe.then_some(frame_seq)
    }

    fn publish_stats(&mut self, shared: &SendShared, now: i64, force: bool) {
        if !force
            && self
                .last_stats_us
                .is_some_and(|last| now.saturating_sub(last) < STATS_INTERVAL_US)
        {
            return;
        }
        self.last_stats_us = Some(now);
        self.sent.roll(now);
        self.encode_time.roll(now);
        let paced = shared.frames_paced.load(Ordering::Acquire);
        let delivered = shared.frames_delivered.load(Ordering::Acquire);
        let delivery = lock(&shared.delivery).stats(now);
        match self.paced_at {
            Some(at) if now.saturating_sub(at.at_us) >= RATE_WINDOW_US => {
                let window = now.saturating_sub(at.at_us);
                let frames = paced.saturating_sub(at.paced) as f64;
                self.fps_captured = frames * 1e6 / window as f64;
                self.fps_delivered =
                    delivered.saturating_sub(at.delivered) as f64 * 1e6 / window as f64;
                // The part of the window in which the source moved, and
                // the rate over that part alone.
                (self.moving_share, self.fps_moving) = moving_rate(
                    window,
                    delivery.still_us.saturating_sub(at.still_us),
                    paced.saturating_sub(at.paced),
                );
                self.paced_at = Some(RatesAt {
                    at_us: now,
                    paced,
                    delivered,
                    still_us: delivery.still_us,
                });
            }
            Some(_) => {}
            None => {
                self.paced_at = Some(RatesAt {
                    at_us: now,
                    paced,
                    delivered,
                    still_us: delivery.still_us,
                });
            }
        }
        let mut drops = self.drops;
        drops.add_n(
            SendDrop::Pacing,
            shared.drops_pacing.load(Ordering::Acquire),
        );
        drops.add_n(
            SendDrop::TooSmall,
            shared.drops_too_small.load(Ordering::Acquire),
        );
        drops.add_n(
            SendDrop::Superseded,
            shared.drops_superseded.load(Ordering::Acquire),
        );
        let (width, height) = self
            .encoder
            .as_ref()
            .map_or((0, 0), |active| (active.info.width, active.info.height));
        let stats = SendStats {
            at_us: now,
            width,
            height,
            target_fps: shared.fps.load(Ordering::Acquire),
            target_bitrate_bps: self.target_bps,
            fps_delivered: self.fps_delivered,
            fps_captured: self.fps_captured,
            fps_moving: self.fps_moving,
            moving_share: self.moving_share,
            delivery,
            fps_sent: self.sent.events_per_s(),
            bitrate_sent_bps: self.sent.bits_per_s(),
            encoder: self.encoder.as_ref().map(|active| active.info),
            software_fallback: self.use_software,
            encoders_created: self.encoders_created,
            frames_delivered: delivered,
            frames_paced: paced,
            frames_repeated: shared.frames_repeated.load(Ordering::Acquire),
            frames_held: shared.frames_held.load(Ordering::Acquire),
            pacer_stalls: shared.pacer_stalls.load(Ordering::Acquire),
            frames_submitted: self.frames_submitted,
            frames_encoded: self.frames_encoded,
            frames_sent: self.frames_sent,
            keyframes_sent: self.keyframes_sent,
            keyframe_requests: shared.keyframe_requests.load(Ordering::Acquire),
            keyframe_requests_coalesced: shared.keyframe_requests_coalesced.load(Ordering::Acquire),
            refusal_episodes: shared.refusal_episodes.load(Ordering::Acquire),
            holding: self.refusal.holding(),
            drops,
            encode_mean_us: self.encode_time.mean_us(),
            encode_max_us: self.encode_time.max_us(),
            controller: self.controller.stats(),
            peak_outstanding_bytes: self.peak_outstanding,
            gpu_frames_scaled: self.gpu_scaled,
            scaler_memory_bytes: match &self.scaler {
                ScalerState::Ready(scaler) => scaler.memory_bytes(),
                ScalerState::Idle | ScalerState::Unavailable => 0,
            },
            scaler_given_up: self.scaler_factory.is_some()
                && matches!(self.scaler, ScalerState::Unavailable),
        };
        *lock(&shared.stats) = stats;
    }
}

/// Whether an encoder is a software one, whatever made the pipeline take
/// it.
fn is_software(info: &EncoderInfo) -> bool {
    info.backend.kind() == BackendKind::Software
}

/// The candidates a selection tried before the one it made, each with why
/// it was not made, for the log: "NVENC AV1: ..., AMF AV1: ...". Empty
/// when the first one worked.
fn tried(failed: &[Attempt]) -> String {
    let mut text = String::new();
    for attempt in failed {
        if !text.is_empty() {
            text.push_str("; ");
        }
        let _ = write!(
            text,
            "{} {}: {}",
            attempt.candidate.backend, attempt.candidate.codec, attempt.error
        );
    }
    text
}

/// A frame in memory as the encoder takes it: scaled to the encode size.
/// `None` when it cannot be scaled.
fn prepare_in_memory(frame: GpuFrame, width: u32, height: u32) -> Option<GpuFrame> {
    match &frame.surface {
        Surface::I420(planes) if planes.width() != width || planes.height() != height => {
            let scaled = scale_i420(planes, width, height).ok()?;
            Some(GpuFrame::from_i420(scaled, frame.timestamp))
        }
        _ => Some(frame),
    }
}
