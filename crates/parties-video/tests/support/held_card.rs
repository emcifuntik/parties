//! A share whose encoder keeps frames inside while something else holds the
//! graphics card: a window, an encoder with the loops of the hardware ones
//! around their real queue, a transport, and what a test sees of them.
//!
//! Handles that hold no texture; real time. A hitch is counted in frames and
//! ends on the thread of the encoder, never by the clock of the test.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use parties_encdec::backends::media_foundation::OutputQueue;
use parties_encdec::{
    Backend, Codec, CodecSet, CreateError, D3d11Texture, EncodeError, EncodedFrame, EncoderConfig,
    EncoderFactory, EncoderInfo, GpuFrame, NativeHandle, PixelFormat, Platform, Registry, Surface,
    SurfaceLayout, VideoEncoder,
};
use parties_proto::ids::TrackId;
use parties_proto::media::VideoFlags;
use parties_video::clock::now_us;
use parties_video::{
    CapturedFrame, Codecs, FrameCompletion, FrameTransport, OutgoingFrame, SendConfig,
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
pub enum Hears {
    /// AMF: by asking.
    WhenItAsks,
    /// Media Foundation: the transform says so.
    ByItself,
}

pub const BOTH: [Hears; 2] = [Hears::WhenItAsks, Hears::ByItself];

pub fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// A frame the transport was handed.
#[derive(Clone, Copy, Debug)]
pub struct Sent {
    pub seq: u32,
    pub keyframe: bool,
    pub capture_ms: u32,
    pub bytes: usize,
    /// How many frames the encoder had been given by then.
    pub given: usize,
    pub at_us: i64,
}

/// What ends the frames of a hitch.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum After {
    /// The card is free again.
    TheCardIsFree,
    /// The window stops, and the card stays held until the test frees it.
    TheWindowStops,
}

/// Something else takes the card. The encoder begins and ends it, so that
/// a test that is late changes nothing.
#[derive(Default)]
struct Hitch {
    wanted: Option<(usize, After)>,
    running: Option<(usize, After)>,
    /// The place of its first frame among those given.
    from: Option<usize>,
}

/// When the server acknowledges a frame.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Answers {
    #[default]
    AtOnce,
    /// When the encoder is given a later one.
    WithTheNext,
    Never,
}

/// What a test sees and changes.
#[derive(Default)]
pub struct World {
    /// The window gives frames.
    pub moving: AtomicBool,
    /// It has seen that it is to give none, and gave its last before that.
    stopped: AtomicBool,
    /// The capture time of its newest picture.
    newest: AtomicU32,
    /// Something else holds the card: no frame is done.
    pub busy: AtomicBool,
    hitch: Mutex<Hitch>,
    /// The capture time of every frame the encoder was given.
    given: Mutex<Vec<u32>>,
    /// Which of them were to be keyframes.
    pub keyframes_asked: Mutex<Vec<usize>>,
    /// How often it was asked without a frame.
    pub asked: AtomicU64,
    /// The encoder wants to be made anew.
    pub wants_anew: AtomicBool,
    /// The size of a frame, 64 bytes if none is set.
    pub frame_bytes: AtomicUsize,
    pub answers: Mutex<Answers>,
    unanswered: Mutex<Vec<FrameCompletion>>,
    sent: Mutex<Vec<Sent>>,
}

impl World {
    /// The encoder is given a frame.
    fn on_given(&self, capture_ms: u32, keyframe: bool) {
        if *lock(&self.answers) == Answers::WithTheNext {
            for answered in lock(&self.unanswered).drain(..) {
                answered.delivered();
            }
        }
        let index = {
            let mut given = lock(&self.given);
            given.push(capture_ms);
            given.len() - 1
        };
        if keyframe {
            lock(&self.keyframes_asked).push(index);
        }
        let mut hitch = lock(&self.hitch);
        if let Some(wanted) = hitch.wanted.take() {
            hitch.running = Some(wanted);
            hitch.from = Some(index);
            self.busy.store(true, Ordering::Release);
        }
    }

    /// The call that gave it a frame is over.
    fn on_encoded(&self) {
        let mut hitch = lock(&self.hitch);
        let Some((frames, after)) = hitch.running else {
            return;
        };
        hitch.running = (frames > 1).then_some((frames - 1, after));
        if frames == 1 {
            match after {
                After::TheCardIsFree => self.busy.store(false, Ordering::Release),
                After::TheWindowStops => self.moving.store(false, Ordering::Release),
            }
        }
    }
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
        let moving = self.world.moving.load(Ordering::Acquire);
        if wait > timeout || !moving {
            std::thread::sleep(timeout.saturating_sub(wait));
            self.world.stopped.store(!moving, Ordering::Release);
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
        self.world
            .on_given(wire_ms(frame.timestamp), force_keyframe);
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
        self.world.on_encoded();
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
            bytes: frame.prefix.len() + frame.payload.len(),
            at_us: now_us(),
        });
        if *lock(&self.0.answers) == Answers::AtOnce {
            frame.completion.delivered();
        } else {
            lock(&self.0.unanswered).push(frame.completion);
        }
    }
}

pub struct Share {
    pub pipeline: SendPipeline,
    pub world: Arc<World>,
}

impl Share {
    /// A share of a window of `fps` a second, once it runs.
    pub fn start(hears: Hears, fps: u32) -> Self {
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

    pub fn sent(&self) -> Vec<Sent> {
        lock(&self.world.sent).clone()
    }

    pub fn given(&self) -> Vec<u32> {
        lock(&self.world.given).clone()
    }

    /// Something else takes the card for the next `frames` the encoder is
    /// given. Returns, once that is over, how many it had been given before.
    pub fn hitch(&self, frames: usize, after: After) -> usize {
        self.hitch_from_the_next(frames, after);
        self.hitch_is_over()
    }

    /// The same, and does not wait for it.
    pub fn hitch_from_the_next(&self, frames: usize, after: After) {
        let mut hitch = lock(&self.world.hitch);
        hitch.from = None;
        hitch.wanted = Some((frames, after));
    }

    /// Waits for the end of a hitch. Returns how many frames the encoder had
    /// been given before it.
    pub fn hitch_is_over(&self) -> usize {
        self.until("the frames of the hitch", |share| {
            let hitch = lock(&share.world.hitch);
            hitch.from.is_some() && hitch.running.is_none()
        });
        let from = lock(&self.world.hitch).from;
        from.expect("it began")
    }

    /// Stops the window and waits until the encoder was given its last
    /// picture. Returns when that was captured.
    pub fn stop_the_window(&self) -> u32 {
        self.world.moving.store(false, Ordering::Release);
        self.until("the last picture of the window", |share| {
            share.world.stopped.load(Ordering::Acquire)
                && share.given().last() >= Some(&share.world.newest.load(Ordering::Acquire))
        });
        self.world.newest.load(Ordering::Acquire)
    }

    /// Waits until `done` holds, at most five seconds.
    pub fn until(&self, what: &str, done: impl Fn(&Self) -> bool) {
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
    pub fn everything_is_out(&self, what: &str) {
        let last = self.stop_the_window();
        self.until(what, |share| share.sent().len() >= share.given().len());
        let sent = self.sent();
        let captured: Vec<u32> = sent.iter().map(|frame| frame.capture_ms).collect();
        assert_eq!(captured, self.given(), "{what}");
        assert_eq!(captured.last(), Some(&last), "{what}");
        assert!(
            sent.iter().map(|frame| frame.seq).eq(0..sent.len() as u32),
            "{what}: {sent:?}"
        );
    }
}
