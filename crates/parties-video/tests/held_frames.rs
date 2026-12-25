//! Encoders that hold frames and give each with a later one, as the
//! contract of `VideoEncoder::encode` lets them: what a frame waits inside
//! for the next one of the source is no lag of the computer, and an encoder
//! that keeps its frames while the source goes on is. And the hardware
//! ones, whose card is held by something else: late while it is, and not
//! afterwards.
//!
//! Real time, in debug builds, on an idle encoder: nothing here loads the
//! machine.

mod support;

use std::collections::VecDeque;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use parties_encdec::backends::media_foundation::OutputQueue;
use parties_encdec::backends::openh264::OpenH264EncoderFactory;
use parties_encdec::{
    Backend, Codec, CodecSet, CreateError, EncodeError, EncodedFrame, EncoderConfig,
    EncoderFactory, EncoderInfo, GpuFrame, VideoEncoder,
};
use parties_proto::ids::TrackId;
use parties_video::limits::ENCODER_HELD_FRAMES;
use parties_video::source::synthetic::SyntheticSource;
use parties_video::source::{SourceKind, SourceRequest, VideoSource};
use parties_video::transport::{FrameTransport, OutgoingFrame};
use parties_video::{CapturedFrame, SendDrop, SendPipeline, SendStats, SourceError};
use support::{codecs_with, h264_send};

/// How long a test may take on a busy machine to see what it needs.
const LIMIT: Duration = Duration::from_secs(60);

/// How many frames the encoder keeps inside: the test changes it.
type Held = Arc<AtomicUsize>;

fn holding(frames: usize) -> Held {
    Arc::new(AtomicUsize::new(frames))
}

/// OpenH264 (as NVENC) that gives a frame only while more than [`Held`]
/// are inside, the oldest first and one for each call, and answers at once
/// either way.
struct HoldingEncoderFactory(Held);

impl EncoderFactory for HoldingEncoderFactory {
    fn backend(&self) -> Backend {
        Backend::Nvenc
    }

    fn codecs(&self) -> Option<CodecSet> {
        Some(CodecSet::of(Codec::H264))
    }

    fn create(
        &self,
        config: &EncoderConfig,
        codec: Codec,
    ) -> Result<Box<dyn VideoEncoder>, CreateError> {
        Ok(Box::new(HoldingEncoder {
            inner: OpenH264EncoderFactory.create(config, codec)?,
            inside: VecDeque::new(),
            held: Arc::clone(&self.0),
        }))
    }
}

struct HoldingEncoder {
    inner: Box<dyn VideoEncoder>,
    inside: VecDeque<EncodedFrame>,
    held: Held,
}

impl VideoEncoder for HoldingEncoder {
    fn encode(
        &mut self,
        frame: &GpuFrame,
        force_keyframe: bool,
    ) -> Result<Option<EncodedFrame>, EncodeError> {
        self.inside
            .extend(self.inner.encode(frame, force_keyframe)?);
        Ok(if self.inside.len() > self.held.load(Ordering::Acquire) {
            self.inside.pop_front()
        } else {
            None
        })
    }

    fn set_bitrate(&mut self, bits_per_second: u32) {
        self.inner.set_bitrate(bits_per_second);
    }

    fn info(&self) -> EncoderInfo {
        EncoderInfo {
            backend: Backend::Nvenc,
            ..self.inner.info()
        }
    }
}

/// The graphics card of [`QueryingEncoder`]: the test changes it.
#[derive(Default)]
struct Card {
    /// Something else holds it: no encode is done.
    busy: AtomicBool,
    /// What each encode takes besides that of the software encoder, in
    /// milliseconds.
    encode_ms: AtomicU64,
    /// How many access units the encoder has inside, done or not.
    inside: AtomicUsize,
}

/// How long one query of [`QueryingEncoder`] waits: a frame interval of a
/// share of 60 frames a second.
const QUERY: Duration = Duration::from_millis(16);

/// How many queries in vain it makes in a call.
const EMPTY_QUERIES: u32 = 3;

/// OpenH264 (as NVENC) in the loop of the AMF encoder: a call collects
/// every unit that is owed, with a few queries that wait, puts them into
/// the queue of the hardware encoders and gives the oldest; the others are
/// taken without a frame.
struct QueryingEncoderFactory(Arc<Card>);

impl EncoderFactory for QueryingEncoderFactory {
    fn backend(&self) -> Backend {
        Backend::Nvenc
    }

    fn codecs(&self) -> Option<CodecSet> {
        Some(CodecSet::of(Codec::H264))
    }

    fn create(
        &self,
        config: &EncoderConfig,
        codec: Codec,
    ) -> Result<Box<dyn VideoEncoder>, CreateError> {
        Ok(Box::new(QueryingEncoder {
            inner: OpenH264EncoderFactory.create(config, codec)?,
            owed: VecDeque::new(),
            outputs: OutputQueue::new(),
            keyframe: false,
            card: Arc::clone(&self.0),
        }))
    }
}

struct QueryingEncoder {
    inner: Box<dyn VideoEncoder>,
    owed: VecDeque<EncodedFrame>,
    outputs: OutputQueue,
    keyframe: bool,
    card: Arc<Card>,
}

impl QueryingEncoder {
    fn collect(&mut self, empty_queries: u32) {
        for _ in 0..empty_queries {
            if !self.card.busy.load(Ordering::Acquire) {
                self.owed.drain(..).for_each(|unit| self.outputs.push(unit));
                break;
            }
            std::thread::sleep(QUERY);
        }
        self.keyframe |= self.outputs.take_keyframe_needed();
    }

    fn note_inside(&self) {
        let inside = self.owed.len() + self.outputs.len();
        self.card.inside.store(inside, Ordering::Release);
    }
}

impl VideoEncoder for QueryingEncoder {
    fn encode(
        &mut self,
        frame: &GpuFrame,
        force_keyframe: bool,
    ) -> Result<Option<EncodedFrame>, EncodeError> {
        let encode_ms = self.card.encode_ms.load(Ordering::Acquire);
        std::thread::sleep(Duration::from_millis(encode_ms));
        let keyframe = std::mem::take(&mut self.keyframe) || force_keyframe;
        self.owed.extend(self.inner.encode(frame, keyframe)?);
        self.collect(EMPTY_QUERIES);
        let unit = self.outputs.pop();
        self.note_inside();
        Ok(unit)
    }

    fn take_finished(&mut self) -> Option<EncodedFrame> {
        let unit = self.outputs.pop();
        self.note_inside();
        unit
    }

    fn ask_finished(&mut self) -> Result<(), EncodeError> {
        if !self.owed.is_empty() {
            self.collect(1);
        }
        Ok(())
    }

    fn owes_keyframe(&self) -> bool {
        self.keyframe
    }

    fn set_bitrate(&mut self, bits_per_second: u32) {
        self.inner.set_bitrate(bits_per_second);
    }

    fn info(&self) -> EncoderInfo {
        EncoderInfo {
            backend: Backend::Nvenc,
            ..self.inner.info()
        }
    }
}

/// A moving pattern that stands still while the test says so.
struct Window {
    pattern: SyntheticSource,
    still: Arc<AtomicBool>,
}

impl VideoSource for Window {
    fn kind(&self) -> SourceKind {
        self.pattern.kind()
    }

    fn start(&mut self, request: &SourceRequest) -> Result<(), SourceError> {
        self.pattern.start(request)
    }

    fn next_frame(&mut self, timeout: Duration) -> Result<Option<CapturedFrame>, SourceError> {
        if self.still.load(Ordering::Acquire) {
            std::thread::sleep(timeout);
            return Ok(None);
        }
        self.pattern.next_frame(timeout)
    }
}

/// A connection every frame arrives over at once.
struct Arrives;

impl FrameTransport for Arrives {
    fn send_frame(&mut self, frame: OutgoingFrame) {
        frame.completion.delivered();
    }
}

struct Share {
    pipeline: SendPipeline,
    still: Arc<AtomicBool>,
}

impl Share {
    /// A share of a pattern of `fps` a second on an encoder of `encoders`,
    /// set to 60 a second, once it runs.
    fn start(fps: u32, encoders: impl EncoderFactory + 'static) -> Self {
        let still = Arc::new(AtomicBool::new(false));
        let codecs = codecs_with(|registry| {
            registry
                .register_encoder(Box::new(encoders))
                .expect("NVENC is in the chain");
        });
        let window = Window {
            pattern: SyntheticSource::new(320, 180, fps),
            still: Arc::clone(&still),
        };
        let pipeline = SendPipeline::start(
            h264_send(TrackId(41), 60, 1_000_000),
            Box::new(window),
            codecs,
            Box::new(Arrives),
        )
        .expect("starts");
        let share = Self { pipeline, still };
        share.sends(30);
        share
    }

    fn until(&self, what: &str, wanted: impl Fn(&SendStats) -> bool) -> SendStats {
        let end = Instant::now() + LIMIT;
        loop {
            let stats = self.pipeline.stats();
            if wanted(&stats) {
                return stats;
            }
            assert!(Instant::now() < end, "{what}: {stats:?}");
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// Runs until `count` more frames were sent.
    fn sends(&self, count: u64) -> SendStats {
        let from = self.pipeline.stats().frames_sent;
        self.until("frames sent", |stats| stats.frames_sent >= from + count)
    }
}

#[test]
fn a_window_that_stands_still_leaves_no_stall_behind() {
    let share = Share::start(60, HoldingEncoderFactory(holding(1)));
    share.still.store(true, Ordering::Release);
    std::thread::sleep(Duration::from_secs(3));
    let still = share.pipeline.stats();
    share.still.store(false, Ordering::Release);
    let after = share.sends(60);
    println!("held over a still window: {still:?} -> {after:?}");
    assert_eq!(after.handover.stalls, 0);
    assert!(after.handover.mean_since(&still.handover) < 100_000);
}

#[test]
fn the_frames_of_a_slow_source_are_not_late_for_being_held() {
    let share = Share::start(15, HoldingEncoderFactory(holding(2)));
    let from = share.pipeline.stats();
    let after = share.sends(30);
    println!("held of a slow source: {from:?} -> {after:?}");
    // Two intervals of the source are 133 ms.
    assert!(after.handover.mean_since(&from.handover) < 100_000);
    assert_eq!(after.handover.stalls, 0);
}

#[test]
fn an_encoder_that_keeps_its_frames_while_the_source_goes_on_stalls() {
    let held = holding(1);
    let share = Share::start(30, HoldingEncoderFactory(Arc::clone(&held)));
    assert_eq!(share.pipeline.stats().handover.stalls, 0);
    // It answers every call at once, and no frame comes out.
    held.store(usize::MAX, Ordering::Release);
    let from = share.pipeline.stats();
    share.until("three seconds of the source", |stats| {
        stats.frames_submitted >= from.frames_submitted + 90
    });
    held.store(1, Ordering::Release);
    let after = share.until("a stall", |stats| stats.handover.stalls > 0);
    println!("kept while the source goes on: {from:?} -> {after:?}");
    assert_eq!(after.drops.get(SendDrop::Admission), 0);
}

#[test]
fn an_encoder_that_got_behind_in_a_hitch_catches_up_and_is_not_late() {
    for (fps, hitch_ms, encode_ms) in [
        (15, 400, 0),
        (15, 1000, 0),
        (20, 400, 0),
        (20, 1000, 0),
        (30, 400, 0),
        (30, 1000, 0),
        // It keeps step, with little time to spare.
        (30, 1000, 20),
        (60, 1000, 0),
    ] {
        let card = Arc::new(Card::default());
        card.encode_ms.store(encode_ms, Ordering::Release);
        let share = Share::start(fps, QueryingEncoderFactory(Arc::clone(&card)));
        card.busy.store(true, Ordering::Release);
        std::thread::sleep(Duration::from_millis(hitch_ms));
        let left = card.inside.load(Ordering::Acquire);
        card.busy.store(false, Ordering::Release);
        // What was captured in the hitch is late, and comes out first.
        let from = share.sends(20);
        let inside = card.inside.load(Ordering::Acquire);
        let after = share.sends(30);
        let mean_us = after.handover.mean_since(&from.handover);
        println!("{fps} a second, {hitch_ms} ms, {encode_ms} ms: {left} left, {mean_us} us");
        assert!(left >= 2, "{fps}, {hitch_ms}: {left} left");
        assert!(inside <= 1, "{fps}, {hitch_ms}: {inside} stay inside");
        assert!(
            mean_us < 100_000,
            "{fps}, {hitch_ms}, {encode_ms}: {mean_us}"
        );
        assert_eq!(after.handover.stalls, 0);
    }
}

#[test]
fn a_card_that_gives_nothing_shows_in_statistics_that_go_on() {
    let card = Arc::new(Card::default());
    let share = Share::start(30, QueryingEncoderFactory(Arc::clone(&card)));
    card.busy.store(true, Ordering::Release);
    std::thread::sleep(Duration::from_millis(500));
    let from = share.pipeline.stats();
    let after = share.until("newer statistics", |stats| {
        stats.at_us >= from.at_us + 1_000_000
    });
    assert!(after.frames_submitted > from.frames_submitted);
    assert_eq!(after.handover.frames, from.handover.frames);
}

#[test]
fn an_encoder_whose_calls_outlast_the_frame_interval_is_late() {
    let card = Arc::new(Card::default());
    let share = Share::start(30, QueryingEncoderFactory(Arc::clone(&card)));
    card.busy.store(true, Ordering::Release);
    std::thread::sleep(Duration::from_secs(1));
    card.busy.store(false, Ordering::Release);
    card.encode_ms.store(60, Ordering::Release);
    let from = share.sends(10);
    let after = share.sends(30);
    println!("calls longer than the interval: {from:?} -> {after:?}");
    // By its own encode, and no longer by those of a backlog: what tells of
    // it are the frames that found the encoder taken.
    assert!(after.handover.mean_since(&from.handover) >= 60_000);
    let superseded = after.drops.get(SendDrop::Superseded) - from.drops.get(SendDrop::Superseded);
    let paced = after.frames_paced - from.frames_paced;
    assert!(superseded * 100 >= paced * 20, "{superseded} of {paced}");
}

#[test]
fn an_encoder_that_keeps_more_frames_than_its_queue_holds_is_late() {
    let held = holding(1);
    let share = Share::start(30, HoldingEncoderFactory(Arc::clone(&held)));
    held.store(2 * ENCODER_HELD_FRAMES, Ordering::Release);
    let from = share.sends(5);
    let after = share.sends(30);
    println!("too many inside: {from:?} -> {after:?}");
    // Eight intervals of the source are 266 ms.
    assert!(after.handover.mean_since(&from.handover) > 200_000);
}
