//! A source that stands still: a window nothing moves in gives no frame,
//! and a viewer who comes then asks for a keyframe that has nothing to be
//! made of. The send pipeline sends the newest frame again
//! ([`parties_video::SendPipeline`], "A source that stands still"). All
//! fakes, as in `scaling.rs`: handles that hold no texture, an encoder that
//! takes them, a transport that delivers at once.
//!
//! Found on a real machine on 2026-11-16: a viewer of a shared window that
//! did not change saw no picture at all.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use parties_encdec::{
    Backend, Codec, CodecSet, CreateError, D3d11Texture, EncodeError, EncodedFrame, EncoderConfig,
    EncoderFactory, EncoderInfo, GpuFrame, I420Frame, NativeHandle, PixelFormat, Platform,
    Registry, Surface, SurfaceLayout, VideoEncoder,
};
use parties_proto::ids::TrackId;
use parties_proto::media::VideoFlags;
use parties_video::clock::now_us;
use parties_video::keyframe::KeyframeDecision;
use parties_video::{
    CapturedFrame, Codecs, FrameTransport, OutgoingFrame, SendConfig, SendPipeline, SourceError,
    SourceKind, SourceRequest, VideoSource,
};

const SIZE: (u32, u32) = (640, 360);

/// What the transport was handed: for each frame, whether it is a
/// keyframe, and its capture time on the wire.
#[derive(Default)]
struct Sent {
    frames: Mutex<Vec<(bool, u32)>>,
}

impl Sent {
    fn frames(&self) -> Vec<(bool, u32)> {
        self.frames
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }
}

/// Where the frames of a source live.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Lives {
    OnTheGraphicsCard,
    InMemory,
}

/// A black picture in memory.
fn black() -> I420Frame {
    let (width, height) = (SIZE.0 as usize, SIZE.1 as usize);
    let luma = vec![16_u8; width * height];
    let chroma = vec![128_u8; (width / 2) * (height / 2)];
    I420Frame::from_planes(SIZE.0, SIZE.1, &luma, width, &chroma, &chroma, width / 2)
        .expect("a frame")
}

/// Gives frames while `moving` holds, as often as it is asked, and nothing
/// while it does not: a window that stops changing.
struct Window {
    moving: Arc<AtomicBool>,
    /// Frames handed out.
    given: Arc<AtomicU64>,
    /// The timestamp of each frame handed out.
    stamps: Arc<Mutex<Vec<i64>>>,
    lives: Lives,
    ring: Vec<NativeHandle>,
    /// What the pipeline said of each frame: whether it went on.
    verdicts: Arc<Mutex<Vec<bool>>>,
}

impl VideoSource for Window {
    fn last_frame_used(&mut self, used: bool) {
        self.verdicts
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(used);
    }

    fn kind(&self) -> SourceKind {
        SourceKind::Window
    }

    fn start(&mut self, _request: &SourceRequest) -> Result<(), SourceError> {
        Ok(())
    }

    fn next_frame(&mut self, timeout: Duration) -> Result<Option<CapturedFrame>, SourceError> {
        if !self.moving.load(Ordering::Acquire) {
            std::thread::sleep(timeout);
            return Ok(None);
        }
        // Faster than the pipeline's 30 frames a second, so that the pacer
        // drops some.
        std::thread::sleep(Duration::from_millis(5));
        let given = self.given.fetch_add(1, Ordering::AcqRel);
        let capture_us = now_us();
        let surface = match self.lives {
            Lives::OnTheGraphicsCard => Surface::D3d11(D3d11Texture {
                texture: self.ring[given as usize % self.ring.len()].clone(),
                layout: SurfaceLayout::uncropped(SIZE.0, SIZE.1, PixelFormat::Bgra8),
            }),
            Lives::InMemory => Surface::I420(black()),
        };
        self.stamps
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(capture_us * 10);
        Ok(Some(CapturedFrame {
            frame: GpuFrame {
                timestamp: capture_us * 10,
                width: SIZE.0,
                height: SIZE.1,
                surface,
            },
            capture_us,
        }))
    }
}

struct Encoders {
    backend: Backend,
    /// The timestamps the encoder was given, to see that they only go up.
    timestamps: Arc<Mutex<Vec<i64>>>,
}

impl EncoderFactory for Encoders {
    fn backend(&self) -> Backend {
        self.backend
    }

    fn codecs(&self) -> Option<CodecSet> {
        Some(CodecSet::of(Codec::H264))
    }

    fn create(
        &self,
        config: &EncoderConfig,
        codec: Codec,
    ) -> Result<Box<dyn VideoEncoder>, CreateError> {
        // Like the hardware encoders of Windows: no session without the
        // device of the share, whatever the pictures are made of.
        if self.backend == Backend::Nvenc && config.device.is_none() {
            return Err(CreateError::Unavailable {
                backend: self.backend,
                reason: "the configuration has no device",
            });
        }
        Ok(Box::new(Encoder {
            timestamps: Arc::clone(&self.timestamps),
            info: EncoderInfo {
                backend: self.backend,
                codec,
                width: config.width,
                height: config.height,
            },
        }))
    }
}

struct Encoder {
    timestamps: Arc<Mutex<Vec<i64>>>,
    info: EncoderInfo,
}

impl VideoEncoder for Encoder {
    fn encode(
        &mut self,
        frame: &GpuFrame,
        force_keyframe: bool,
    ) -> Result<Option<EncodedFrame>, EncodeError> {
        self.timestamps
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(frame.timestamp);
        Ok(Some(EncodedFrame {
            codec: self.info.codec,
            keyframe: force_keyframe,
            timestamp: frame.timestamp,
            data: vec![0; 64],
        }))
    }

    fn set_bitrate(&mut self, _bits_per_second: u32) {}

    fn info(&self) -> EncoderInfo {
        self.info
    }
}

struct Delivering {
    sent: Arc<Sent>,
}

impl FrameTransport for Delivering {
    fn send_frame(&mut self, frame: OutgoingFrame) {
        self.sent
            .frames
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push((
                frame.header.flags.contains(VideoFlags::KEYFRAME),
                frame.header.capture_ts_ms,
            ));
        frame.completion.delivered();
    }
}

struct Run {
    pipeline: SendPipeline,
    moving: Arc<AtomicBool>,
    given: Arc<AtomicU64>,
    stamps: Arc<Mutex<Vec<i64>>>,
    sent: Arc<Sent>,
    timestamps: Arc<Mutex<Vec<i64>>>,
    verdicts: Arc<Mutex<Vec<bool>>>,
}

impl Run {
    fn start(lives: Lives) -> Self {
        Self::start_on(lives, true)
    }

    /// A share whose encoder is given a device, or none: a hardware
    /// encoder that needs one, and a software one behind it.
    fn start_on(lives: Lives, device: bool) -> Self {
        let sent = Arc::new(Sent::default());
        let timestamps = Arc::new(Mutex::new(Vec::new()));
        let mut registry = Registry::new(Platform::Windows);
        for backend in [Backend::Nvenc, Backend::OpenH264] {
            registry
                .register_encoder(Box::new(Encoders {
                    backend,
                    timestamps: Arc::clone(&timestamps),
                }))
                .expect("a backend of the chain");
        }
        let registry = Arc::new(registry);
        let codecs = Codecs::new(Arc::clone(&registry), registry);
        let mut config = SendConfig::new(TrackId(1));
        config.fps = 30;
        config.preferred_codec = Codec::H264;
        config.device = device.then(|| NativeHandle::new("device"));
        let moving = Arc::new(AtomicBool::new(true));
        let given = Arc::new(AtomicU64::new(0));
        let stamps = Arc::new(Mutex::new(Vec::new()));
        let verdicts = Arc::new(Mutex::new(Vec::new()));
        let pipeline = SendPipeline::start(
            config,
            Box::new(Window {
                moving: Arc::clone(&moving),
                given: Arc::clone(&given),
                stamps: Arc::clone(&stamps),
                lives,
                ring: (0..4_u64).map(NativeHandle::new).collect(),
                verdicts: Arc::clone(&verdicts),
            }),
            codecs,
            Box::new(Delivering {
                sent: Arc::clone(&sent),
            }),
        )
        .expect("starts");
        Self {
            pipeline,
            moving,
            given,
            stamps,
            sent,
            timestamps,
            verdicts,
        }
    }

    fn verdicts(&self) -> Vec<bool> {
        self.verdicts
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// Waits until `done` holds, at most five seconds.
    fn until(&self, what: &str, done: impl Fn(&Self) -> bool) {
        let end = Instant::now() + Duration::from_secs(5);
        while !done(self) {
            assert!(
                Instant::now() < end,
                "{what}: sent {:?}",
                self.sent.frames()
            );
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    /// Lets the window move until some frames went out, then stops it and
    /// waits until nothing more is sent. Returns how many frames went out.
    fn stand_still(&self) -> usize {
        self.until("the first frames", |run| run.sent.frames().len() >= 10);
        self.moving.store(false, Ordering::Release);
        // What was captured last goes out; then nothing does.
        let mut sent = self.sent.frames().len();
        let mut quiet_since = Instant::now();
        let end = Instant::now() + Duration::from_secs(5);
        while quiet_since.elapsed() < Duration::from_millis(400) {
            assert!(Instant::now() < end, "the pipeline never comes to rest");
            std::thread::sleep(Duration::from_millis(20));
            let now = self.sent.frames().len();
            if now != sent {
                sent = now;
                quiet_since = Instant::now();
            }
        }
        sent
    }
}

#[test]
fn a_viewer_who_comes_to_a_still_window_gets_a_keyframe() {
    let run = Run::start(Lives::OnTheGraphicsCard);
    let before = run.stand_still();
    let given = run.given.load(Ordering::Acquire);
    // The first keyframe was the first frame; more than a second later a
    // viewer's request is not coalesced with it.
    std::thread::sleep(Duration::from_millis(1100));
    assert_eq!(
        run.sent.frames().len(),
        before,
        "a still window sends nothing"
    );

    let handle = run.pipeline.handle();
    assert_eq!(handle.request_keyframe(), KeyframeDecision::Accepted);
    run.until("the keyframe a viewer asked for", |run| {
        run.sent.frames().len() > before
    });
    let sent = run.sent.frames();
    let (keyframe, capture_ms) = sent[before];
    assert!(keyframe, "the frame sent again is a keyframe: {sent:?}");
    // It is a picture of now, not of when the window last moved.
    let (_, last_moving_ms) = sent[before - 1];
    assert!(
        capture_ms.wrapping_sub(last_moving_ms) >= 1000,
        "its time moved on: {last_moving_ms} then {capture_ms}"
    );
    // The source was not asked for it and gave nothing new.
    assert_eq!(run.given.load(Ordering::Acquire), given);
    assert!(handle.frames_repeated() >= 1);

    // One request, one frame: it is not sent again and again.
    std::thread::sleep(Duration::from_millis(500));
    assert_eq!(run.sent.frames().len(), before + 1);

    // The encoder saw times that only go up.
    let timestamps = run
        .timestamps
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .clone();
    assert!(
        timestamps.windows(2).all(|pair| pair[0] < pair[1]),
        "{timestamps:?}"
    );
}

#[test]
fn the_last_picture_of_a_window_goes_out_though_it_came_early() {
    // The window gives 200 frames a second and the share takes 30: most
    // come before their time and are held, a newer one takes the place of
    // each, and the one before the window stood still is most likely held
    // too. Viewers must be left with that one, at its deadline: not after
    // the window stood still for a while, which is the rule for a keyframe
    // that is owed and counts as a frame sent again.
    let run = Run::start(Lives::OnTheGraphicsCard);
    run.stand_still();
    let handle = run.pipeline.handle();
    let stats = run.pipeline.stats();
    let dropped = stats.drops.get(parties_video::SendDrop::Pacing);
    assert!(dropped > 0, "the pacer dropped frames: {stats:?}");
    assert_eq!(handle.frames_repeated(), 0, "nothing is sent twice");
    std::thread::sleep(Duration::from_millis(500));
    assert_eq!(handle.frames_repeated(), 0);

    // The source was told of every frame whether it went on: a screen
    // writes its next frame over one that did not, and must not do that
    // to one that is sent after all. One verdict per frame, and one more
    // for every frame that was held and went on at its deadline.
    let given = run.given.load(Ordering::Acquire);
    run.until("the statistics of the pipeline at rest", |run| {
        let stats = run.pipeline.stats();
        stats.frames_delivered == given && run.verdicts().len() as u64 == given + stats.frames_held
    });
    let stats = run.pipeline.stats();
    let verdicts = run.verdicts();
    assert_eq!(verdicts.last(), Some(&true), "the newest frame went on");
    let went_on = verdicts.iter().filter(|used| **used).count() as u64;
    assert_eq!(stats.frames_paced, went_on);
    assert!(stats.frames_held > 0, "frames went on at their deadline");
    assert_eq!(
        stats.drops.get(parties_video::SendDrop::Pacing),
        given - went_on,
        "every frame a newer one took the place of was said to be free"
    );
    // What went on at its deadline keeps the time it was captured at:
    // its sound is of that time, not of the deadline. The times the
    // encoder saw are those the source gave, and only go up.
    let timestamps = run
        .timestamps
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .clone();
    assert!(
        timestamps.windows(2).all(|pair| pair[0] < pair[1]),
        "{timestamps:?}"
    );
    let stamps = run
        .stamps
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .clone();
    assert!(
        timestamps.iter().all(|stamp| stamps.contains(stamp)),
        "{timestamps:?} of {stamps:?}"
    );
    assert_eq!(timestamps.last(), stamps.last(), "the newest picture");
}

#[test]
fn a_frame_in_memory_that_came_early_goes_out_at_its_deadline_too() {
    // Holding a frame costs no copy, whatever it is made of.
    let run = Run::start(Lives::InMemory);
    run.stand_still();
    let given = run.given.load(Ordering::Acquire);
    run.until("the statistics of the pipeline at rest", |run| {
        let stats = run.pipeline.stats();
        stats.frames_delivered == given && run.verdicts().len() as u64 == given + stats.frames_held
    });
    assert_eq!(
        run.verdicts().last(),
        Some(&true),
        "the newest frame went on"
    );
    assert_eq!(run.pipeline.handle().frames_repeated(), 0);
}

#[test]
fn frames_in_memory_are_not_kept_to_be_sent_again() {
    // A copy of every frame would be the price; the sources that stand
    // still (screens and windows) hand out textures.
    let run = Run::start(Lives::InMemory);
    let before = run.stand_still();
    std::thread::sleep(Duration::from_millis(1100));
    let handle = run.pipeline.handle();
    assert_eq!(handle.request_keyframe(), KeyframeDecision::Accepted);
    std::thread::sleep(Duration::from_millis(500));
    assert_eq!(run.sent.frames().len(), before);
    assert_eq!(handle.frames_repeated(), 0);
}

#[test]
fn pictures_in_memory_get_the_hardware_encoder_when_the_share_has_a_device() {
    // A camera hands out pictures in memory. The hardware encoder takes
    // them, on the device the share was given; without a device it makes
    // nothing, and the share is encoded in software. That was every
    // camera: its source has no device of its own
    // (`parties-core`'s `VideoHost::share_device` gives it one now).
    let backend = |device: bool| {
        let run = Run::start_on(Lives::InMemory, device);
        run.until("the first frames", |run| run.sent.frames().len() >= 3);
        run.until("the statistics", |run| {
            run.pipeline.stats().encoder.is_some()
        });
        let stats = run.pipeline.stats();
        // Neither is a fallback after a fault: it is what could be made.
        assert!(!stats.software_fallback);
        assert_eq!(stats.encoders_created, 1);
        stats.encoder.map(|encoder| encoder.backend)
    };
    assert_eq!(backend(true), Some(Backend::Nvenc));
    assert_eq!(backend(false), Some(Backend::OpenH264));
}
