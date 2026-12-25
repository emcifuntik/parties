//! A hitch of the graphics card, through the real send pipeline: something
//! else holds the card for a moment, and the frames given to the encoder
//! meanwhile are done all at once afterwards. All of them go out then, in
//! order, and the share is as late as before the hitch; also when the
//! window stands still and no further frame comes.
//!
//! All fakes, as in `still_source.rs`: handles that hold no texture, a
//! transport that delivers at once, and an encoder with the loops of the
//! hardware ones around their real queue. Real time; nothing here loads
//! the machine.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use parties_encdec::backends::media_foundation::OutputQueue;
use parties_encdec::limits::MAX_QUEUED_OUTPUTS;
use parties_encdec::{
    Backend, Codec, CodecSet, CreateError, D3d11Texture, EncodeError, EncodedFrame, EncoderConfig,
    EncoderFactory, EncoderInfo, GpuFrame, NativeHandle, PixelFormat, Platform, Registry, Surface,
    SurfaceLayout, VideoEncoder,
};
use parties_media::{ConnectionStatsSample, VIDEO_DEFAULT_BITRATE};
use parties_proto::ids::TrackId;
use parties_proto::media::VideoFlags;
use parties_video::clock::now_us;
use parties_video::limits::ENCODE_TICK;
use parties_video::refusal::REFUSAL_HOLD_US;
use parties_video::{
    CapturedFrame, Codecs, FrameCompletion, FrameTransport, OutgoingFrame, SendConfig, SendDrop,
    SendPipeline, SourceError, SourceKind, SourceRequest, VideoSource,
};

const SIZE: (u32, u32) = (640, 360);

/// How long a query of the encoder, or its wait for a unit, takes at most:
/// a frame interval of a share of 60 frames a second.
const QUERY: Duration = Duration::from_millis(16);

/// How many queries in vain a call of AMF makes.
const EMPTY_QUERIES: u32 = 3;

/// How the encoder hears that a frame is done.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Hears {
    /// AMF: by asking.
    WhenItAsks,
    /// Media Foundation: the transform says so.
    ByItself,
}

const BOTH: [Hears; 2] = [Hears::WhenItAsks, Hears::ByItself];

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// A frame the transport was handed.
#[derive(Clone, Copy, Debug)]
struct Sent {
    seq: u32,
    keyframe: bool,
    capture_ms: u32,
    /// How many frames the encoder had been given by then.
    given: usize,
    at: Instant,
}

/// What a test sees and changes.
#[derive(Default)]
struct World {
    /// The window gives frames.
    moving: AtomicBool,
    /// Something else holds the card: no frame is done.
    busy: AtomicBool,
    /// The capture time of every frame the encoder was given.
    given: Mutex<Vec<u32>>,
    /// Which of them were to be keyframes.
    keyframes_asked: Mutex<Vec<usize>>,
    /// How many of its calls gave nothing.
    gave_nothing: AtomicU64,
    /// The encoder wants to be made anew.
    wants_anew: AtomicBool,
    /// The capture time of the newest picture of the window.
    newest: AtomicU32,
    /// The size of a frame, 64 bytes if none is set.
    frame_bytes: AtomicUsize,
    /// The connection is slow to answer: a frame is acknowledged only when
    /// the encoder is given a later one.
    answers_late: AtomicBool,
    unanswered: Mutex<Vec<FrameCompletion>>,
    /// How often it was asked without a frame.
    asked: AtomicU64,
    sent: Mutex<Vec<Sent>>,
}

/// A window that gives `fps` frames a second while it moves.
struct Window {
    world: Arc<World>,
    interval: Duration,
    due: Instant,
    ring: Vec<NativeHandle>,
}

impl VideoSource for Window {
    fn kind(&self) -> SourceKind {
        SourceKind::Window
    }

    fn start(&mut self, _request: &SourceRequest) -> Result<(), SourceError> {
        Ok(())
    }

    fn next_frame(&mut self, timeout: Duration) -> Result<Option<CapturedFrame>, SourceError> {
        let wait = self.due.saturating_duration_since(Instant::now());
        std::thread::sleep(wait.min(timeout));
        if wait > timeout || !self.world.moving.load(Ordering::Acquire) {
            std::thread::sleep(timeout.saturating_sub(wait));
            return Ok(None);
        }
        self.due = Instant::now() + self.interval;
        self.ring.rotate_left(1);
        let capture_us = now_us();
        self.world
            .newest
            .store(wire_ms(capture_us * 10), Ordering::Release);
        Ok(Some(CapturedFrame {
            frame: GpuFrame {
                timestamp: capture_us * 10,
                width: SIZE.0,
                height: SIZE.1,
                surface: Surface::D3d11(D3d11Texture {
                    texture: self.ring[0].clone(),
                    layout: SurfaceLayout::uncropped(SIZE.0, SIZE.1, PixelFormat::Bgra8),
                }),
            },
            capture_us,
        }))
    }
}

struct Encoders(Arc<World>, Hears);

impl EncoderFactory for Encoders {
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
        self.0.wants_anew.store(false, Ordering::Release);
        Ok(Box::new(Encoder {
            world: Arc::clone(&self.0),
            hears: self.1,
            inside: VecDeque::new(),
            outputs: OutputQueue::new(),
            keyframe: false,
            info: EncoderInfo {
                backend: Backend::Nvenc,
                codec,
                width: config.width,
                height: config.height,
            },
        }))
    }
}

struct Encoder {
    world: Arc<World>,
    hears: Hears,
    inside: VecDeque<EncodedFrame>,
    outputs: OutputQueue,
    keyframe: bool,
    info: EncoderInfo,
}

impl Encoder {
    /// What is done goes into the queue. Returns whether the card did it.
    fn collect(&mut self) -> bool {
        let done = !self.world.busy.load(Ordering::Acquire);
        if done {
            self.inside
                .drain(..)
                .for_each(|unit| self.outputs.push(unit));
            self.keyframe |= self.outputs.take_keyframe_needed();
        }
        done
    }

    /// Asks up to `queries` times, waiting for each answer.
    fn query(&mut self, queries: u32) {
        for _ in 0..queries {
            if self.collect() {
                return;
            }
            std::thread::sleep(QUERY);
        }
    }
}

impl VideoEncoder for Encoder {
    fn encode(
        &mut self,
        frame: &GpuFrame,
        force_keyframe: bool,
    ) -> Result<Option<EncodedFrame>, EncodeError> {
        for answered in lock(&self.world.unanswered).drain(..) {
            answered.delivered();
        }
        let index = {
            let mut given = lock(&self.world.given);
            given.push(wire_ms(frame.timestamp));
            given.len() - 1
        };
        if force_keyframe {
            lock(&self.world.keyframes_asked).push(index);
        }
        self.inside.push_back(EncodedFrame {
            codec: self.info.codec,
            keyframe: std::mem::take(&mut self.keyframe) || force_keyframe,
            timestamp: frame.timestamp,
            data: vec![0; self.world.frame_bytes.load(Ordering::Acquire).max(64)],
        });
        match self.hears {
            Hears::WhenItAsks => self.query(EMPTY_QUERIES),
            // It waits for a unit only while there is none, and what it was
            // just given is not done yet.
            Hears::ByItself if self.outputs.is_empty() => self.query(1),
            Hears::ByItself => {}
        }
        let unit = self.outputs.pop();
        if unit.is_none() {
            self.world.gave_nothing.fetch_add(1, Ordering::AcqRel);
        }
        Ok(unit)
    }

    fn take_finished(&mut self) -> Option<EncodedFrame> {
        if self.hears == Hears::ByItself {
            self.collect();
        }
        self.outputs.pop()
    }

    fn ask_finished(&mut self) -> Result<(), EncodeError> {
        self.world.asked.fetch_add(1, Ordering::AcqRel);
        if self.hears == Hears::WhenItAsks && !self.inside.is_empty() {
            self.query(1);
        }
        Ok(())
    }

    fn owes_keyframe(&self) -> bool {
        self.keyframe
    }

    fn needs_reinit(&self) -> bool {
        self.world.wants_anew.load(Ordering::Acquire)
    }

    fn set_bitrate(&mut self, _bits_per_second: u32) {}

    fn info(&self) -> EncoderInfo {
        self.info
    }
}

/// The capture time on the wire of a frame with this timestamp.
fn wire_ms(timestamp: i64) -> u32 {
    (timestamp / 10_000) as u32
}

struct Delivering(Arc<World>);

impl FrameTransport for Delivering {
    fn send_frame(&mut self, frame: OutgoingFrame) {
        let given = lock(&self.0.given).len();
        lock(&self.0.sent).push(Sent {
            seq: frame.header.frame_seq,
            keyframe: frame.header.flags.contains(VideoFlags::KEYFRAME),
            capture_ms: frame.header.capture_ts_ms,
            given,
            at: Instant::now(),
        });
        if self.0.answers_late.load(Ordering::Acquire) {
            lock(&self.0.unanswered).push(frame.completion);
        } else {
            frame.completion.delivered();
        }
    }
}

struct Share {
    pipeline: SendPipeline,
    world: Arc<World>,
}

impl Share {
    /// A share of a window of `fps` a second, once it runs.
    fn start(hears: Hears, fps: u32) -> Self {
        let world = Arc::new(World::default());
        world.moving.store(true, Ordering::Release);
        let mut registry = Registry::new(Platform::Windows);
        registry
            .register_encoder(Box::new(Encoders(Arc::clone(&world), hears)))
            .expect("a backend of the chain");
        let registry = Arc::new(registry);
        let mut config = SendConfig::new(TrackId(1));
        config.fps = 60;
        config.preferred_codec = Codec::H264;
        let pipeline = SendPipeline::start(
            config,
            Box::new(Window {
                world: Arc::clone(&world),
                interval: Duration::from_secs(1) / fps,
                due: Instant::now(),
                ring: (0..4_u64).map(NativeHandle::new).collect(),
            }),
            Codecs::new(Arc::clone(&registry), registry),
            Box::new(Delivering(Arc::clone(&world))),
        )
        .expect("starts");
        let share = Self { pipeline, world };
        share.until("the first frames", |share| share.sent().len() >= 10);
        share
    }

    fn sent(&self) -> Vec<Sent> {
        lock(&self.world.sent).clone()
    }

    fn given(&self) -> Vec<u32> {
        lock(&self.world.given).clone()
    }

    /// Something else takes the card until the encoder was given `frames`.
    /// Returns how many it had been given before.
    fn hold_the_card_for(&self, frames: usize) -> usize {
        self.world.busy.store(true, Ordering::Release);
        let before = self.given().len();
        self.until("the frames of the hitch", |share| {
            share.given().len() >= before + frames
        });
        before
    }

    /// Waits until `done` holds, at most five seconds.
    fn until(&self, what: &str, done: impl Fn(&Self) -> bool) {
        let end = Instant::now() + Duration::from_secs(5);
        while !done(self) {
            assert!(
                Instant::now() < end,
                "{what}: {} given, sent {:?}",
                self.given().len(),
                self.sent()
            );
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// Stops the window and waits until every frame it gave is out. Every
    /// one was sent once, in order.
    fn everything_is_out(&self, what: &str) {
        self.world.moving.store(false, Ordering::Release);
        self.until(what, |share| {
            let given = share.given();
            std::thread::sleep(Duration::from_millis(50));
            share.sent().len() == given.len() && share.given() == given
        });
        let sent = self.sent();
        let captured: Vec<u32> = sent.iter().map(|frame| frame.capture_ms).collect();
        assert_eq!(captured, self.given(), "{what}");
        assert!(
            sent.iter().map(|frame| frame.seq).eq(0..sent.len() as u32),
            "{what}: {sent:?}"
        );
    }
}

#[test]
fn what_a_hitch_left_goes_out_at_once_and_the_share_is_as_late_as_before() {
    for hears in BOTH {
        for (fps, frames) in [(60, 3), (60, 6), (15, 3), (15, 5)] {
            let what = format!("{hears:?}, {fps} a second, {frames} frames");
            let share = Share::start(hears, fps);
            share.hold_the_card_for(frames);
            share.world.busy.store(false, Ordering::Release);
            let released = share.given().len();
            share.until(&what, |share| share.given().len() >= released + 20);
            share.everything_is_out(&what);
            // How many frames had gone in after each when it came out. One
            // that was given while the card was being released may still
            // have been among those of the hitch.
            let after = &share.sent()[released + 1..];
            let late = after
                .iter()
                .zip(released + 2..)
                .map(|(frame, place)| frame.given - place)
                .max();
            assert!(late <= Some(1), "{what}: {late:?} frames late");
            // Nothing of it is taken for a loss, or for a jam of the path.
            let stats = share.pipeline.stats();
            assert_eq!(stats.keyframes_sent, 1, "{what}");
            for reason in [SendDrop::Admission, SendDrop::EncodeFailed] {
                assert_eq!(stats.drops.get(reason), 0, "{what}: {stats:?}");
            }
            share.until("statistics without a late frame", |share| {
                let stats = share.pipeline.stats();
                stats.frames_encoded == stats.frames_submitted
                    && stats.drops.get(SendDrop::EncoderSkipped) == 0
            });
        }
    }
}

#[test]
fn the_last_pictures_of_a_window_that_stopped_in_a_hitch_come_without_another() {
    for hears in BOTH {
        let what = format!("{hears:?}");
        let share = Share::start(hears, 30);
        share.hold_the_card_for(4);
        share.world.moving.store(false, Ordering::Release);
        // The card is held for a while longer, and no frame comes.
        std::thread::sleep(Duration::from_millis(300));
        let given = share.given().len();
        assert!(share.sent().len() < given, "{what}");
        let released = Instant::now();
        share.world.busy.store(false, Ordering::Release);
        share.everything_is_out(&what);
        assert_eq!(share.given().len(), given, "{what}: no frame came after it");
        let last = share.sent()[given - 1].at - released;
        println!("{what}: the last picture {last:?} after the card was free");
        assert!(last < Duration::from_millis(500), "{what}: {last:?}");

        // The share is at rest: it asks on the turns it makes anyway.
        let asked = share.world.asked.load(Ordering::Acquire);
        let from = Instant::now();
        std::thread::sleep(Duration::from_millis(500));
        let turns = from.elapsed().as_millis() / ENCODE_TICK.as_millis();
        let asked = share.world.asked.load(Ordering::Acquire) - asked;
        assert!(u128::from(asked) <= turns + 2, "{what}: {asked} in {turns}");
    }
}

#[test]
fn a_hitch_too_long_for_the_queue_ends_in_a_keyframe_also_of_a_still_window() {
    for hears in BOTH {
        let what = format!("{hears:?}");
        let share = Share::start(hears, 60);
        let before = share.hold_the_card_for(MAX_QUEUED_OUTPUTS + 3);
        share.world.moving.store(false, Ordering::Release);
        std::thread::sleep(Duration::from_millis(100));
        let given = share.given();
        assert_eq!(share.sent().len(), before, "{what}: nothing is done yet");
        share.world.busy.store(false, Ordering::Release);
        share.until(&what, |share| {
            share.sent().last().is_some_and(|last| last.keyframe)
        });
        // The oldest were given up, and the last picture came again.
        let sent = &share.sent()[before..];
        let (again, late) = sent.split_last().expect("frames");
        let late: Vec<u32> = late.iter().map(|frame| frame.capture_ms).collect();
        assert_eq!(late, given[given.len() - MAX_QUEUED_OUTPUTS..], "{what}");
        assert!(Some(&again.capture_ms) > given.last(), "{what}");
        assert_eq!(share.pipeline.stats().refusal_episodes, 0, "{what}");
    }
}

#[test]
fn a_keyframe_that_comes_late_is_not_asked_for_again() {
    for hears in BOTH {
        let what = format!("{hears:?}");
        let share = Share::start(hears, 60);
        share.world.moving.store(false, Ordering::Release);
        share.everything_is_out(&what);
        // A viewer comes to the still window while the card is held: the
        // picture is given again, and its call ends without a unit.
        std::thread::sleep(Duration::from_millis(1100));
        let before = share.sent().len();
        let in_vain = share.world.gave_nothing.load(Ordering::Acquire);
        share.world.busy.store(true, Ordering::Release);
        let _ = share.pipeline.request_keyframe();
        share.until("a call in vain", |share| {
            share.world.gave_nothing.load(Ordering::Acquire) > in_vain
        });
        share.world.busy.store(false, Ordering::Release);
        share.until(&what, |share| share.sent().len() > before);
        let answer = share.sent()[before];
        assert!(answer.keyframe, "{what}: {answer:?}");
        // From then on none is asked for. Those from before may be several:
        // the picture is given again for as long as none came out.
        std::thread::sleep(Duration::from_millis(400));
        let asked = lock(&share.world.keyframes_asked).clone();
        assert!(
            asked.iter().all(|index| *index < answer.given),
            "{what}: {asked:?}, {answer:?}"
        );
    }
}

#[test]
fn the_picture_after_a_burst_is_not_lost_to_it() {
    /// A tenth of a second of the bitrate.
    const FRAME: usize = VIDEO_DEFAULT_BITRATE as usize / 80;
    for hears in BOTH {
        let what = format!("{hears:?}");
        let share = Share::start(hears, 60);
        // With a round trip of 400 ms, 520 ms of the bitrate may be under
        // way. The burst is 600, and none of it is acknowledged before the
        // next picture has gone in.
        share.pipeline.on_connection_stats(ConnectionStatsSample {
            rtt_us: 400_000,
            ..ConnectionStatsSample::default()
        });
        share.world.answers_late.store(true, Ordering::Release);
        share.world.frame_bytes.store(FRAME, Ordering::Release);
        share.hold_the_card_for(6);
        share.world.busy.store(false, Ordering::Release);
        let released = share.given().len();
        share.until("a picture after the burst", |share| {
            share.given().len() > released + 1
        });
        share.everything_is_out(&what);
        // The window stopped, and its last picture arrived.
        let newest = share.world.newest.load(Ordering::Acquire);
        let last = share.sent().last().map(|last| last.capture_ms);
        assert_eq!(last, Some(newest), "{what}");
        let now = now_us();
        share.until("statistics of all of it", |share| {
            share.pipeline.stats().at_us > now
        });
        let refused = share.pipeline.stats().drops.get(SendDrop::Admission);
        assert_eq!(refused, 0, "{what}");
    }
}

#[test]
fn the_last_picture_comes_also_when_the_encoder_is_made_anew_with_it_inside() {
    for hears in BOTH {
        let what = format!("{hears:?}");
        let share = Share::start(hears, 30);
        share.hold_the_card_for(4);
        share.world.moving.store(false, Ordering::Release);
        share.world.wants_anew.store(true, Ordering::Release);
        share.until("another encoder", |share| {
            !share.world.wants_anew.load(Ordering::Acquire)
        });
        share.world.busy.store(false, Ordering::Release);
        share.until(&what, |share| {
            let newest = share.world.newest.load(Ordering::Acquire);
            let last = *share.sent().last().expect("frames");
            last.keyframe && last.capture_ms >= newest
        });
    }
}

#[test]
fn what_comes_late_into_a_hold_is_not_sent() {
    for hears in BOTH {
        let what = format!("{hears:?}");
        let share = Share::start(hears, 30);
        let before = share.hold_the_card_for(4);
        // The server refused the last frame that was sent.
        let refused = share.sent()[before - 1].seq;
        share.pipeline.on_refusal_reported(refused);
        share.until("the hold", |share| share.pipeline.refusal_episodes() == 1);
        let held = Instant::now();
        share.world.busy.store(false, Ordering::Release);
        share.until("the keyframe after it", |share| share.sent().len() > before);
        let next = share.sent()[before];
        assert!(next.keyframe, "{what}: {next:?}");
        let waited = (next.at - held).as_micros() as i64;
        assert!(waited > REFUSAL_HOLD_US / 2, "{what}: {waited} us");
        // The late ones keep their numbers: viewers see that they miss.
        assert!(next.seq >= before as u32 + 4, "{what}: {next:?}");
        assert_eq!(share.pipeline.refusal_episodes(), 1, "{what}");
    }
}
