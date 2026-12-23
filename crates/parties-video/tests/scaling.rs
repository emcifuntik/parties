//! The send pipeline with frames "on the GPU" and a scaler, all fakes: a
//! source of texture handles that hold no texture, a scaler that hands out
//! handles of its pool, an encoder that takes only frames of its own size,
//! and a transport that delivers at once. What is checked is the pipeline's
//! part ([`parties_video::scale`]): the encode size, frames that pass
//! untouched, new encoders on a change, the bounded pool, the answers to a
//! scaler that fails. Nothing here touches a GPU.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use parties_encdec::{
    Backend, Codec, CodecSet, CreateError, D3d11Texture, EncodeError, EncodedFrame, EncoderConfig,
    EncoderFactory, EncoderInfo, GpuFrame, NativeHandle, PixelFormat, Platform, Registry, Surface,
    SurfaceLayout, VideoEncoder,
};
use parties_proto::ids::TrackId;
use parties_video::clock::now_us;
use parties_video::scale::{SCALE_POOL_TARGETS, TargetPool};
use parties_video::sizing::Scale;
use parties_video::{
    CapturedFrame, Codecs, FrameTransport, GpuScaler, OutgoingFrame, ScaleError, ScalerFactory,
    SendConfig, SendDrop, SendPipeline, SendStats, SourceError, SourceKind, SourceRequest,
    VideoSource,
};

const UHD: (u32, u32) = (3840, 2160);
/// The box `parties-core` gives for a height limit of 1080 lines.
const BOX_1080: (u32, u32) = (u16::MAX as u32 - 1, 1080);

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// One scale: from, to.
type Scaling = ((u32, u32), (u32, u32));

/// What the fakes saw.
#[derive(Default)]
struct Seen {
    /// The size of every encoder made, in order.
    encoders: Mutex<Vec<(u32, u32)>>,
    /// The distinct textures the encoders were given.
    inputs: Mutex<Vec<NativeHandle>>,
    /// Frames an encoder got of another size than its own.
    wrong_size: AtomicU64,
    /// Frames encoded.
    encoded: AtomicU64,
    /// Scalers made.
    scalers: AtomicU64,
    /// Every scale: from, to.
    scales: Mutex<Vec<Scaling>>,
    /// The size of the frames sent, as their headers say.
    sent: Mutex<Vec<(u16, u16)>>,
}

impl Seen {
    fn note_input(&self, handle: &NativeHandle) {
        let mut inputs = lock(&self.inputs);
        if !inputs.iter().any(|known| known.ptr_eq(handle)) {
            inputs.push(handle.clone());
        }
    }

    fn sent_since(&self, from: usize) -> Vec<(u16, u16)> {
        lock(&self.sent)[from..].to_vec()
    }
}

// --- Source --------------------------------------------------------------

/// Frames of one size, as Windows capture hands them out: BGRA
/// textures of a ring of four, here handles that hold a number.
struct GpuSource {
    size: (u32, u32),
    ring: Vec<NativeHandle>,
    ring_size: (u32, u32),
    next: usize,
    interval: Duration,
}

impl GpuSource {
    fn new(size: (u32, u32)) -> Self {
        Self {
            size,
            ring: Vec::new(),
            ring_size: (0, 0),
            next: 0,
            interval: Duration::from_millis(1000 / 60),
        }
    }
}

impl VideoSource for GpuSource {
    fn kind(&self) -> SourceKind {
        SourceKind::Screen
    }

    fn start(&mut self, _request: &SourceRequest) -> Result<(), SourceError> {
        Ok(())
    }

    fn next_frame(&mut self, _timeout: Duration) -> Result<Option<CapturedFrame>, SourceError> {
        std::thread::sleep(self.interval);
        let size = self.size;
        if size != self.ring_size {
            self.ring = (0..4_u64).map(NativeHandle::new).collect();
            self.ring_size = size;
        }
        let texture = self.ring[self.next % self.ring.len()].clone();
        self.next += 1;
        let capture_us = now_us();
        Ok(Some(CapturedFrame {
            frame: GpuFrame {
                timestamp: capture_us * 10,
                width: size.0,
                height: size.1,
                surface: Surface::D3d11(D3d11Texture {
                    texture,
                    layout: SurfaceLayout::uncropped(size.0, size.1, PixelFormat::Bgra8),
                }),
            },
            capture_us,
        }))
    }
}

// --- Scaler --------------------------------------------------------------

/// How the fake scaler behaves.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Behaviour {
    Works,
    /// Every scale fails with a platform error.
    Fails,
    /// The first scale reports a lost device; the scalers made after it
    /// work.
    LosesDeviceOnce,
}

struct FakeScaler {
    seen: Arc<Seen>,
    behaviour: Behaviour,
    lost: Arc<AtomicBool>,
    pool: TargetPool<NativeHandle>,
    made: u64,
}

impl GpuScaler for FakeScaler {
    fn scale(&mut self, frame: &GpuFrame, width: u32, height: u32) -> Result<GpuFrame, ScaleError> {
        match self.behaviour {
            Behaviour::Fails => {
                return Err(ScaleError::Platform {
                    operation: "VideoProcessorBlt",
                    code: 0x8007_000E,
                });
            }
            Behaviour::LosesDeviceOnce if !self.lost.swap(true, Ordering::AcqRel) => {
                return Err(ScaleError::DeviceLost);
            }
            _ => {}
        }
        lock(&self.seen.scales).push(((frame.width, frame.height), (width, height)));
        let made = &mut self.made;
        let texture = self
            .pool
            .next((width, height), || {
                *made += 1;
                Ok::<_, ScaleError>(NativeHandle::new(1_000 + *made))
            })?
            .clone();
        Ok(GpuFrame {
            timestamp: frame.timestamp,
            width,
            height,
            surface: Surface::D3d11(D3d11Texture {
                texture,
                layout: SurfaceLayout::uncropped(width, height, PixelFormat::Bgra8),
            }),
        })
    }

    fn memory_bytes(&self) -> u64 {
        self.pool.memory_bytes(4)
    }
}

/// A factory of fake scalers, or of none (`None`: it fails).
fn scalers(seen: &Arc<Seen>, behaviour: Option<Behaviour>) -> ScalerFactory {
    let seen = Arc::clone(seen);
    let lost = Arc::new(AtomicBool::new(false));
    ScalerFactory::new(move || {
        seen.scalers.fetch_add(1, Ordering::AcqRel);
        let Some(behaviour) = behaviour else {
            return Err(ScaleError::Unavailable("no video processor"));
        };
        Ok(Box::new(FakeScaler {
            seen: Arc::clone(&seen),
            behaviour,
            lost: Arc::clone(&lost),
            pool: TargetPool::new(),
            made: 0,
        }) as Box<dyn GpuScaler>)
    })
}

// --- Encoder -------------------------------------------------------------

/// An encoder of textures of exactly its size, as NVENC and AMF are.
struct TextureEncoderFactory {
    seen: Arc<Seen>,
}

impl EncoderFactory for TextureEncoderFactory {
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
        lock(&self.seen.encoders).push((config.width, config.height));
        Ok(Box::new(TextureEncoder {
            seen: Arc::clone(&self.seen),
            info: EncoderInfo {
                backend: Backend::Nvenc,
                codec,
                width: config.width,
                height: config.height,
            },
        }))
    }
}

struct TextureEncoder {
    seen: Arc<Seen>,
    info: EncoderInfo,
}

impl VideoEncoder for TextureEncoder {
    fn encode(
        &mut self,
        frame: &GpuFrame,
        force_keyframe: bool,
    ) -> Result<Option<EncodedFrame>, EncodeError> {
        let Surface::D3d11(texture) = &frame.surface else {
            return Err(EncodeError::UnsupportedSurface {
                backend: Backend::Nvenc,
                kind: frame.surface.kind(),
            });
        };
        let layout = texture.layout;
        if (layout.surface_width, layout.surface_height) != (self.info.width, self.info.height) {
            self.seen.wrong_size.fetch_add(1, Ordering::AcqRel);
            return Err(EncodeError::FrameSize {
                backend: Backend::Nvenc,
                expected_width: self.info.width,
                expected_height: self.info.height,
                width: layout.surface_width,
                height: layout.surface_height,
            });
        }
        self.seen.note_input(&texture.texture);
        self.seen.encoded.fetch_add(1, Ordering::AcqRel);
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

// --- Transport -----------------------------------------------------------

struct Delivering {
    seen: Arc<Seen>,
}

impl FrameTransport for Delivering {
    fn send_frame(&mut self, frame: OutgoingFrame) {
        lock(&self.seen.sent).push((frame.header.width, frame.header.height));
        frame.completion.delivered();
    }
}

// --- The runs ------------------------------------------------------------

struct Run {
    pipeline: SendPipeline,
    seen: Arc<Seen>,
}

impl Run {
    fn start(
        size: (u32, u32),
        scale: Scale,
        max_size: Option<(u32, u32)>,
        scaler: Option<Option<Behaviour>>,
    ) -> Self {
        let seen = Arc::new(Seen::default());
        let mut registry = Registry::new(Platform::Windows);
        registry
            .register_encoder(Box::new(TextureEncoderFactory {
                seen: Arc::clone(&seen),
            }))
            .expect("NVENC is in the chain");
        // The same fake as the software fallback: a lost device switches to
        // it, and the test sees that in the statistics.
        let registry = Arc::new(registry);
        let codecs = Codecs::new(Arc::clone(&registry), registry);
        let mut config = SendConfig::new(TrackId(1));
        config.fps = 30;
        config.preferred_codec = Codec::H264;
        config.scale = scale;
        config.max_size = max_size;
        config.device = Some(NativeHandle::new("device"));
        config.scaler = scaler.map(|behaviour| scalers(&seen, behaviour));
        let pipeline = SendPipeline::start(
            config,
            Box::new(GpuSource::new(size)),
            codecs,
            Box::new(Delivering {
                seen: Arc::clone(&seen),
            }),
        )
        .expect("starts");
        Self { pipeline, seen }
    }

    /// Runs until `done` holds for the statistics, at most five seconds.
    fn until(&self, what: &str, done: impl Fn(&SendStats, &Seen) -> bool) -> SendStats {
        let end = Instant::now() + Duration::from_secs(5);
        loop {
            std::thread::sleep(Duration::from_millis(20));
            let stats = self.pipeline.stats();
            if done(&stats, &self.seen) {
                return stats;
            }
            assert!(Instant::now() < end, "{what}: {stats:?}");
        }
    }

    fn sent(&self) -> usize {
        lock(&self.seen.sent).len()
    }
}

#[test]
fn a_4k_screen_goes_out_at_the_height_the_limit_allows() {
    let run = Run::start(
        UHD,
        Scale::Full,
        Some(BOX_1080),
        Some(Some(Behaviour::Works)),
    );
    let stats = run.until("frames scaled", |stats, _| stats.frames_sent >= 20);
    let sent = run.seen.sent_since(0);
    assert!(sent.iter().all(|&size| size == (1920, 1080)), "{sent:?}");
    assert_eq!(*lock(&run.seen.encoders), [(1920, 1080)]);
    assert_eq!(run.seen.wrong_size.load(Ordering::Acquire), 0);
    assert!(
        lock(&run.seen.scales)
            .iter()
            .all(|&scale| scale == (UHD, (1920, 1080)))
    );
    // One scaler, and a pool of four targets however many frames: the
    // encoder sees the same four textures again and again.
    assert_eq!(run.seen.scalers.load(Ordering::Acquire), 1);
    assert_eq!(lock(&run.seen.inputs).len(), SCALE_POOL_TARGETS);
    assert!(stats.gpu_frames_scaled >= 20);
    assert_eq!(
        stats.scaler_memory_bytes,
        SCALE_POOL_TARGETS as u64 * 1920 * 1080 * 4
    );
    assert!(!stats.scaler_given_up && !stats.software_fallback);
    assert_eq!(stats.drops.get(SendDrop::Convert), 0);
}

#[test]
fn a_frame_of_the_encode_size_is_not_scaled() {
    let run = Run::start(
        (1920, 1080),
        Scale::Full,
        Some(BOX_1080),
        Some(Some(Behaviour::Works)),
    );
    let stats = run.until("frames sent", |stats, _| stats.frames_sent >= 15);
    // No scaler was even made: the source's own textures reach the encoder.
    assert_eq!(run.seen.scalers.load(Ordering::Acquire), 0);
    assert!(lock(&run.seen.scales).is_empty());
    // Which of the ring's four the encoder got depends on which frames the
    // pacer let through; none of them is a scaler's target.
    let inputs = lock(&run.seen.inputs);
    assert!(!inputs.is_empty() && inputs.len() <= 4, "{}", inputs.len());
    assert!(
        inputs
            .iter()
            .all(|input| input.downcast_ref::<u64>().is_some_and(|&ring| ring < 4)),
        "only the source's ring"
    );
    drop(inputs);
    assert_eq!(stats.gpu_frames_scaled, 0);
    assert_eq!(stats.scaler_memory_bytes, 0);
    assert!(
        run.seen
            .sent_since(0)
            .iter()
            .all(|&size| size == (1920, 1080))
    );
}

#[test]
fn the_scale_setting_and_the_ceiling_make_new_encoders() {
    let run = Run::start(UHD, Scale::Full, None, Some(Some(Behaviour::Works)));
    run.until("the captured size", |stats, _| stats.frames_sent >= 5);
    // No ceiling, full scale: the frames go as they are.
    assert_eq!(run.seen.scalers.load(Ordering::Acquire), 0);

    // Half: a new encoder at half the size, frames scaled.
    let mark = run.sent();
    run.pipeline.set_scale(Scale::Half, None);
    run.until("half", |_, seen| {
        seen.sent_since(mark)
            .iter()
            .filter(|&&s| s == (1920, 1080))
            .count()
            >= 5
    });

    // A ceiling of 720 lines at full scale.
    let mark = run.sent();
    run.pipeline
        .set_scale(Scale::Full, Some((u16::MAX as u32 - 1, 720)));
    run.until("720", |_, seen| {
        seen.sent_since(mark)
            .iter()
            .filter(|&&s| s == (1280, 720))
            .count()
            >= 5
    });

    // The quarter of a 4K screen: a 4:1 reduction.
    let mark = run.sent();
    run.pipeline.set_scale(Scale::Quarter, None);
    run.until("quarter", |stats, seen| {
        seen.sent_since(mark)
            .iter()
            .filter(|&&s| s == (960, 540))
            .count()
            >= 5
            && stats.scaler_memory_bytes == 4 * 960 * 540 * 4
    });

    assert_eq!(
        *lock(&run.seen.encoders),
        [(3840, 2160), (1920, 1080), (1280, 720), (960, 540)]
    );
    // One scaler throughout; each new size emptied its pool, which never
    // held more than four targets.
    assert_eq!(run.seen.scalers.load(Ordering::Acquire), 1);
    assert_eq!(run.seen.wrong_size.load(Ordering::Acquire), 0);
}

#[test]
fn an_odd_capture_is_brought_to_even_by_the_scaler() {
    let run = Run::start((1365, 767), Scale::Full, None, Some(Some(Behaviour::Works)));
    run.until("frames sent", |stats, _| stats.frames_sent >= 5);
    // Encoders take even sizes only; the scaler pads the odd window (see
    // `parties_video::scale::placement`) instead of the encoder refusing
    // it.
    assert_eq!(*lock(&run.seen.encoders), [(1366, 768)]);
    assert!(
        lock(&run.seen.scales)
            .iter()
            .all(|&scale| scale == ((1365, 767), (1366, 768)))
    );
    assert_eq!(run.seen.wrong_size.load(Ordering::Acquire), 0);
}
#[test]
fn a_scaler_that_keeps_failing_is_given_up() {
    let run = Run::start(
        UHD,
        Scale::Full,
        Some(BOX_1080),
        Some(Some(Behaviour::Fails)),
    );
    let stats = run.until("given up", |stats, _| {
        stats.scaler_given_up && stats.frames_sent >= 5
    });
    // Ten frames lost, then the captured size, which the server refuses
    // for a member under 1080 lines: the share ends there (`parties-core`).
    assert_eq!(
        stats.drops.get(SendDrop::Convert),
        u64::from(parties_video::scale::MAX_CONSECUTIVE_SCALE_FAILURES)
    );
    assert!(
        run.seen
            .sent_since(0)
            .iter()
            .all(|&size| size == (3840, 2160)),
        "{:?}",
        run.seen.sent_since(0)
    );
    assert_eq!(*lock(&run.seen.encoders), [(1920, 1080), (3840, 2160)]);
    assert_eq!(stats.scaler_memory_bytes, 0);
    assert!(!stats.software_fallback);
}

#[test]
fn a_device_without_a_scaler_sends_the_captured_size() {
    for scaler in [Some(None), None] {
        let run = Run::start(UHD, Scale::Half, Some(BOX_1080), scaler);
        let stats = run.until("frames sent", |stats, _| stats.frames_sent >= 5);
        assert!(
            run.seen
                .sent_since(0)
                .iter()
                .all(|&size| size == (3840, 2160)),
            "{scaler:?}"
        );
        // Nothing was lost on the way, and the statistics say why.
        assert_eq!(stats.drops.get(SendDrop::Convert), 0);
        assert_eq!(stats.scaler_given_up, scaler.is_some());
        let made = run.seen.scalers.load(Ordering::Acquire);
        assert_eq!(
            made,
            u64::from(scaler.is_some()),
            "made once, then given up"
        );
    }
}

#[test]
fn a_lost_device_while_scaling_is_answered_as_the_encoders() {
    let run = Run::start(
        UHD,
        Scale::Full,
        Some(BOX_1080),
        Some(Some(Behaviour::LosesDeviceOnce)),
    );
    let stats = run.until("scaled after the loss", |stats, _| {
        stats.gpu_frames_scaled >= 10
    });
    // The frame was dropped, the next encoder came from the fallback, and
    // a new scaler took over.
    assert_eq!(stats.drops.get(SendDrop::Convert), 1);
    assert!(stats.software_fallback);
    assert_eq!(run.seen.scalers.load(Ordering::Acquire), 2);
    assert!(
        run.seen
            .sent_since(0)
            .iter()
            .all(|&size| size == (1920, 1080))
    );
    assert!(!stats.scaler_given_up);
}
