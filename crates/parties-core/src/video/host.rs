//! Where sources and codecs come from: the seam to the platform
//! (`docs/architecture/08-client-design.md` sections 2 and 5).
//!
//! The engine captures through [`VideoSource`], the trait of
//! `parties-video`, and encodes and decodes through its [`Codecs`]. The
//! shell supplies both as a [`VideoHost`]
//! ([`PlatformServices::video_host`](crate::PlatformServices::video_host)).
//!
//! | Host | Sources | Codecs | State |
//! |---|---|---|---|
//! | [`VideoHost::synthetic`] | Test patterns | Software | The default: what a headless client and every test run on. It opens no device and no GPU |
//! | [`VideoHost::system`] (Windows) | Windows Graphics Capture, Media Foundation cameras, test patterns | Hardware first; H.265 decoded while a hardware decoder of it can be made | Shared a real monitor and decoded it with NVDEC (2026-11-15); windows and cameras have not run. Its tests need the screen, a camera and the GPU; its H.265 probe ran in `parties-encdec`'s hardware tests |
//! | [`VideoHost::system`] (macOS) | ScreenCaptureKit, test patterns; no cameras yet | As on Windows | Its tests need the screen |
//! | [`VideoHost::patterns`] | Test patterns | As `system` | A trial that watches as a user does and shows nothing of the machine |
//!
//! Making a host touches nothing: no device is listed, opened or asked for
//! before a caller lists the targets or starts a share, a codec only
//! hardware decodes ([`VideoHost::with_hardware_decode`]) is probed when a
//! session is first in a voice room, and the encoders are looked for when
//! a caller first asks which there are ([`EncoderSurvey`]).

use core::time::Duration;
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::Instant;

use tokio::sync::watch;

use parties_encdec::limits::MAX_FRAME_DIMENSION;
use parties_encdec::{Codec, CodecSet, DrawingCard, NativeHandle};
use parties_proto::limits::TRACK_PREVIEW_INTERVAL;
use parties_video::limits::{MAX_FPS, MIN_ENCODE_DIMENSION, MIN_FPS};
use parties_video::source::synthetic::{self, SyntheticSource};
use parties_video::source::thumbnail::{thumbnail_from_i420, thumbnail_size};
use parties_video::stream_audio::StreamAudioProvider;
use parties_video::{
    Codecs, DrawingCardSource, PreviewReaderFactory, ProbedEncoder, ScalerFactory, SourceError,
    VideoSource, graphics_adapters, probe_encoder,
};

use super::camera::{Camera, cameras_of};
use super::capability::{HardwareCodecs, adjusted};
use super::thumbnail::{Thumbnail, ThumbnailError};
use super::{ShareKind, ShareSource, ShareTargets, SyntheticPattern, SyntheticTarget};

/// A source that was opened for a share.
pub struct OpenedSource {
    /// The source. The send pipeline starts it.
    pub source: Box<dyn VideoSource>,
    /// The device the source's pictures live on, for the encoders that
    /// take them where they are (a Direct3D 11 device on Windows). `None`
    /// for pictures in system memory.
    pub device: Option<NativeHandle>,
    /// The scaler of the source's pictures on that device, so that the
    /// scale setting and the height the limits leave apply to them
    /// (`parties_video::scale`). `None` for pictures in system memory,
    /// which the pipeline scales itself; a source on the GPU without one
    /// sends its pictures at their captured size, and a share of a picture
    /// higher than the limits allow then ends when the server refuses its
    /// size.
    pub scaler: Option<ScalerFactory>,
    /// The reader of the source's pictures on that device for the user's
    /// own preview: a small copy in memory at a bounded size and rate
    /// (parties_video::preview). None for pictures in system memory,
    /// which are previewed as they are; a source on the GPU without one
    /// is previewed without a picture.
    pub preview: Option<PreviewReaderFactory>,
}

impl core::fmt::Debug for OpenedSource {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("OpenedSource")
            .field("kind", &self.source.kind())
            .field("device", &self.device.is_some())
            .field("scaler", &self.scaler.is_some())
            .field("preview", &self.preview.is_some())
            .finish()
    }
}

/// The things a platform can capture.
///
/// The calls run on the blocking pool of the engine's runtime or on a
/// thread of their own, never on a session's task: listing windows and
/// opening a capture may take their time.
pub trait VideoSources: Send + Sync + 'static {
    /// What can be shared right now.
    fn targets(&self) -> ShareTargets;

    /// The window the user works in right now, for a share that starts
    /// without a picker; `None` when the window in front is none a picker
    /// would list: the desktop, or a window of this program. A host that
    /// says nothing more has none.
    ///
    /// # Errors
    ///
    /// Why it cannot be told: the user does not let the program record the
    /// screen ([`SourceError::NotAllowed`]).
    fn active_window(&self) -> Result<Option<ShareSource>, SourceError> {
        Ok(None)
    }

    /// The cameras, each with the modes it offers, for a page that
    /// chooses one outside a room. No screen and no window is listed for
    /// it. A host that says nothing more lists the cameras of
    /// [`VideoSources::targets`] without modes, and the test patterns
    /// that stand for a camera.
    fn cameras(&self) -> Vec<Camera> {
        cameras_of(&self.targets())
    }

    /// A device like the one a share of a screen hands its encoder
    /// ([`OpenedSource::device`]), made for the look at the encoders of
    /// the machine ([`EncoderSurvey::probe`]): the hardware encoders of
    /// Windows make nothing without one. `None`, the default, where a
    /// share has none. Nothing is captured with it.
    fn encoder_device(&self) -> Option<NativeHandle> {
        None
    }

    /// Opens a source for a share. It is not started: the send pipeline
    /// does that.
    ///
    /// # Errors
    ///
    /// Why the source cannot be captured here.
    fn open(&self, source: &ShareSource) -> Result<OpenedSource, SourceError>;

    /// A small picture of a source as it is now, for a share picker
    /// ([`Thumbnails`](super::Thumbnails)): at most 432 x 244, its aspect
    /// kept. It opens no capture and leaves nothing open. A host that
    /// takes none says so, which is what this does.
    ///
    /// # Errors
    ///
    /// Why there is no picture ([`ThumbnailError`]).
    fn thumbnail(&self, source: &ShareSource) -> Result<Thumbnail, ThumbnailError> {
        let _ = source;
        Err(ThumbnailError::Unavailable(
            "this host takes no pictures of what it lists",
        ))
    }

    /// The icon of the application a source belongs to, when there is
    /// one: a window's. None here.
    fn icon(&self, source: &ShareSource) -> Option<Thumbnail> {
        let _ = source;
        None
    }

    /// How [`thumbnail`](Self::thumbnail) takes its pictures, for the
    /// log.
    fn thumbnail_backend(&self) -> &'static str {
        "none"
    }
}

/// The sources of a client without capture devices: test patterns. A
/// screen, a window or a camera is refused with
/// [`SourceError::Unavailable`].
#[derive(Clone, Copy, Debug, Default)]
pub struct SyntheticSources;

impl SyntheticSources {
    /// The patterns a picker lists: one to share as a screen, one as a
    /// camera.
    #[must_use]
    pub fn patterns() -> Vec<SyntheticTarget> {
        vec![
            SyntheticTarget {
                name: "Test pattern".to_owned(),
                pattern: SyntheticPattern {
                    kind: ShareKind::Screen,
                    width: 1280,
                    height: 720,
                    fps: 30,
                    detail: 0,
                },
            },
            SyntheticTarget {
                name: "Test pattern (camera)".to_owned(),
                pattern: SyntheticPattern {
                    kind: ShareKind::Camera,
                    width: 640,
                    height: 360,
                    fps: 30,
                    detail: 0,
                },
            },
        ]
    }

    /// Opens a test pattern.
    ///
    /// # Errors
    ///
    /// [`SourceError::Unavailable`] for anything but a pattern, and for a
    /// pattern of a size no encoder takes.
    pub fn open_pattern(source: &ShareSource) -> Result<OpenedSource, SourceError> {
        let ShareSource::Synthetic(pattern) = source else {
            return Err(SourceError::Unavailable(
                "this client has no capture devices",
            ));
        };
        // Checked here: the pattern is drawn before `parties-video` looks
        // at its size.
        let sides = MIN_ENCODE_DIMENSION..=MAX_FRAME_DIMENSION;
        if !sides.contains(&pattern.width) || !sides.contains(&pattern.height) {
            return Err(SourceError::Unavailable(
                "a pattern of this size cannot be encoded",
            ));
        }
        let fps = pattern.fps.clamp(MIN_FPS, MAX_FPS);
        Ok(OpenedSource {
            source: Box::new(
                SyntheticSource::new(pattern.width, pattern.height, fps)
                    .with_detail(pattern.detail),
            ),
            device: None,
            scaler: None,
            preview: None,
        })
    }

    /// The small picture of a test pattern: the pattern itself, drawn at
    /// the size of a thumbnail, as it would be `elapsed` after a share of
    /// it started. Two pictures a moment apart differ, as two of a
    /// screen do.
    ///
    /// # Errors
    ///
    /// [`ThumbnailError::Unavailable`] for anything but a pattern, and
    /// for a pattern without a size.
    pub fn pattern_thumbnail(
        source: &ShareSource,
        elapsed: Duration,
    ) -> Result<Thumbnail, ThumbnailError> {
        let ShareSource::Synthetic(pattern) = source else {
            return Err(ThumbnailError::Unavailable(
                "this client has no capture devices",
            ));
        };
        let (width, height) = thumbnail_size(pattern.width, pattern.height).ok_or(
            ThumbnailError::Unavailable("a pattern of this size has no picture"),
        )?;
        let fps = u128::from(pattern.fps.clamp(MIN_FPS, MAX_FPS));
        let index = u32::try_from(elapsed.as_millis() * fps / 1000 % u128::from(u32::MAX))
            .unwrap_or_default();
        let frame = synthetic::render_detailed(index, width, height, pattern.detail)
            .map_err(|_| ThumbnailError::Unavailable("the pattern cannot be drawn"))?;
        thumbnail_from_i420(&frame)
            .ok_or(ThumbnailError::Unavailable("the pattern cannot be drawn"))
    }

    /// The time since the first picture of a pattern was asked for in
    /// this process: what the pictures of the patterns move by.
    fn pattern_clock() -> Duration {
        static STARTED: OnceLock<Instant> = OnceLock::new();
        STARTED.get_or_init(Instant::now).elapsed()
    }
}

impl VideoSources for SyntheticSources {
    fn targets(&self) -> ShareTargets {
        ShareTargets {
            synthetic: Self::patterns(),
            ..ShareTargets::default()
        }
    }

    /// The pattern that stands for a screen, whatever is in front.
    fn active_window(&self) -> Result<Option<ShareSource>, SourceError> {
        Ok(Self::patterns()
            .into_iter()
            .map(|target| target.pattern)
            .find(|pattern| pattern.kind == ShareKind::Screen)
            .map(ShareSource::Synthetic))
    }

    fn open(&self, source: &ShareSource) -> Result<OpenedSource, SourceError> {
        Self::open_pattern(source)
    }

    fn thumbnail(&self, source: &ShareSource) -> Result<Thumbnail, ThumbnailError> {
        Self::pattern_thumbnail(source, Self::pattern_clock())
    }

    fn thumbnail_backend(&self) -> &'static str {
        "test pattern"
    }
}

/// Whether a hardware decoder of a codec can be made on this machine. It
/// runs on the blocking pool of the engine's runtime, once per run and
/// codec, and again after a withdrawal (`video::capability`): it may load
/// a driver and take a moment.
pub type HardwareDecodeProbe = Arc<dyn Fn(Codec) -> bool + Send + Sync>;

/// The codecs a host tells rooms it decodes only while a hardware decoder
/// of them can be made, and where each stands. Shared by the clones of a
/// host and by every session of an engine.
pub(crate) struct DecodeOffer {
    hardware: Mutex<HardwareCodecs>,
    probe: Option<HardwareDecodeProbe>,
    /// The governed codecs that are available now.
    offered: watch::Sender<CodecSet>,
}

impl DecodeOffer {
    fn new(governed: CodecSet, probe: Option<HardwareDecodeProbe>) -> Self {
        Self {
            hardware: Mutex::new(HardwareCodecs::new(governed)),
            probe,
            offered: watch::Sender::new(CodecSet::EMPTY),
        }
    }

    fn hardware(&self) -> MutexGuard<'_, HardwareCodecs> {
        self.hardware.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Whether any codec is governed: a host without one probes nothing.
    pub(crate) fn governs(&self) -> bool {
        self.probe.is_some() && !self.hardware().governed().is_empty()
    }

    /// What a session tells its room it decodes, of `given` (what its
    /// caller gave): every governed codec in it exactly when it is offered.
    pub(crate) fn adjust(&self, given: CodecSet) -> CodecSet {
        let governed = self.hardware().governed();
        adjusted(given, governed, *self.offered.borrow())
    }

    /// Told when the offered codecs change.
    pub(crate) fn subscribe(&self) -> watch::Receiver<CodecSet> {
        self.offered.subscribe()
    }

    /// Starts the probes that are due, each on the blocking pool of the
    /// current runtime. A probe that panics leaves its codec probing: it
    /// is not offered for the rest of the run.
    pub(crate) fn probe_due(self: &Arc<Self>) {
        let Some(probe) = &self.probe else {
            return;
        };
        let due = self.hardware().due(Instant::now());
        for codec in due.iter() {
            let offer = Arc::clone(self);
            let probe = Arc::clone(probe);
            drop(tokio::task::spawn_blocking(move || {
                let found = probe(codec);
                offer.probed(codec, found);
            }));
        }
    }

    fn probed(&self, codec: Codec, found: bool) {
        let mut hardware = self.hardware();
        hardware.probed(codec, found, Instant::now());
        self.publish(&hardware);
    }

    /// A watched stream of `codec` cannot be decoded. Returns whether the
    /// codec was withdrawn: only an offered one is.
    pub(crate) fn withdraw(&self, codec: Codec) -> bool {
        let mut hardware = self.hardware();
        let withdrawn = hardware.withdraw(codec, Instant::now());
        if withdrawn {
            tracing::warn!(%codec, "a watched stream cannot be decoded: the codec is withdrawn");
            self.publish(&hardware);
        }
        withdrawn
    }

    fn publish(&self, hardware: &HardwareCodecs) {
        let offered = hardware.offered();
        self.offered.send_if_modified(|current| {
            let changed = *current != offered;
            *current = offered;
            changed
        });
    }
}

/// The encoder a share of a screen gets on this machine, for each codec a
/// user can prefer: what a settings page names before anything is shared.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct EncoderSurvey {
    /// One entry for each codec of [`EncoderSurvey::CODECS`] an encoder
    /// could be made for, in that order. Empty on a machine that encodes
    /// nothing.
    pub encoders: Vec<ProbedEncoder>,
}

impl EncoderSurvey {
    /// The codecs a share can be set to prefer, best first.
    pub const CODECS: [Codec; 3] = [Codec::Av1, Codec::H265, Codec::H264];

    /// The encoder of a share that prefers `codec`, when every member of
    /// its room decodes everything. Its codec is another one when this
    /// machine has no encoder of `codec`
    /// ([`ProbedEncoder::codec`]). `None` when no encoder can be made at
    /// all.
    #[must_use]
    pub fn preferring(&self, codec: Codec) -> Option<&ProbedEncoder> {
        self.encoders
            .iter()
            .find(|encoder| encoder.preferred == codec)
    }

    /// Looks through `codecs`: makes an encoder for each codec a share
    /// can prefer, as a share of a screen would on `device`
    /// ([`VideoSources::encoder_device`]), and lets go of it at once
    /// ([`probe_encoder`]). It touches the GPU when `codecs` has hardware
    /// encoders, and may take a moment.
    #[must_use]
    pub fn probe(codecs: &Codecs, device: Option<&NativeHandle>) -> Self {
        let adapters = graphics_adapters();
        let encoders = Self::CODECS
            .into_iter()
            .filter_map(|codec| probe_encoder(codecs, codec, CodecSet::ALL, device, &adapters).ok())
            .collect();
        Self { encoders }
    }
}

/// Finds the encoders of this machine ([`EncoderSurvey`]). It runs on the
/// blocking pool of the engine's runtime, once per run.
pub type EncoderProbe = Arc<dyn Fn() -> EncoderSurvey + Send + Sync>;

/// The video an engine runs on: the sources, the codecs, what this client
/// can decode, and the capture of a share's sound. Cloning it is cheap:
/// the clones share all of it.
#[derive(Clone)]
pub struct VideoHost {
    pub(crate) codecs: Codecs,
    pub(crate) decode: CodecSet,
    pub(crate) offer: Arc<DecodeOffer>,
    pub(crate) sources: Arc<dyn VideoSources>,
    pub(crate) stream_audio: Option<Arc<dyn StreamAudioProvider>>,
    pub(crate) preview_interval: Duration,
    /// `None`: the encoders are looked for in `codecs`.
    pub(crate) encoder_probe: Option<EncoderProbe>,
    /// `None`: watched streams are shown from memory.
    pub(crate) drawing_card: Option<DrawingCardSource>,
}

impl core::fmt::Debug for VideoHost {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("VideoHost")
            .field("decode", &self.decode)
            .field("hardware_decode", &self.offer.hardware().governed())
            .field("stream_audio", &self.stream_audio.is_some())
            .finish_non_exhaustive()
    }
}

impl VideoHost {
    /// A host of `sources` and `codecs`. `decode` are the codecs this
    /// client tells a room it can decode: the publishers there pick a
    /// codec every member lists.
    #[must_use]
    pub fn new(codecs: Codecs, decode: CodecSet, sources: impl VideoSources) -> Self {
        Self {
            codecs,
            decode,
            offer: Arc::new(DecodeOffer::new(CodecSet::EMPTY, None)),
            sources: Arc::new(sources),
            stream_audio: None,
            preview_interval: TRACK_PREVIEW_INTERVAL,
            encoder_probe: None,
            drawing_card: None,
        }
    }

    /// The same host, whose encoders are found by `probe` instead of by
    /// making one of each codec ([`EncoderSurvey::probe`]): what a test
    /// runs without a GPU.
    #[must_use]
    pub fn with_encoder_probe(mut self, probe: EncoderProbe) -> Self {
        self.encoder_probe = Some(probe);
        self
    }

    /// Finds the encoders of this machine: with the probe the host was
    /// given, or in its codecs.
    pub(crate) fn survey_encoders(&self) -> EncoderSurvey {
        match &self.encoder_probe {
            Some(probe) => probe(),
            None => {
                let device = self.sources.encoder_device();
                EncoderSurvey::probe(&self.codecs, device.as_ref())
            }
        }
    }

    /// The device the encoder of a share of `source` works on: the one
    /// the source's pictures live on (`opened`,
    /// [`OpenedSource::device`]), and for a camera, whose pictures are in
    /// memory, one like a share of a screen has
    /// ([`VideoSources::encoder_device`]).
    ///
    /// The hardware encoders of Windows open their session on a device
    /// whatever they are fed, and take pictures from memory on it. A
    /// camera was shared without one, so every hardware encoder refused
    /// ("the configuration has no Direct3D 11 device") and 1920 x 1080
    /// was encoded by OpenH264 beside a share of a screen on NVENC, while
    /// the settings page, whose look at the encoders did have a device,
    /// named NVENC for it. A test pattern stays without one: it is what a
    /// client without devices and every test shares, and opens no GPU.
    pub(crate) fn share_device(
        &self,
        source: &ShareSource,
        opened: Option<NativeHandle>,
    ) -> Option<NativeHandle> {
        match (opened, source) {
            (Some(device), _) => Some(device),
            (None, ShareSource::Camera { .. }) => self.sources.encoder_device(),
            (None, _) => None,
        }
    }

    /// The same host, telling rooms it decodes each of `governed` only
    /// while a hardware decoder of it can be made: found by a probe of the
    /// primary registry
    /// ([`Registry::probe_hardware_decoder`](parties_encdec::Registry::probe_hardware_decoder)),
    /// and withdrawn when a watched stream of it cannot be decoded
    /// (`docs/architecture/08-client-design.md` section 5.3). Nothing is
    /// probed here: the first probe runs when a session is first in a
    /// voice room. A codec in both `decode` and `governed` is governed.
    #[must_use]
    pub fn with_hardware_decode(self, governed: CodecSet) -> Self {
        let codecs = self.codecs.clone();
        self.with_hardware_decode_probe(
            governed,
            Arc::new(move |codec| match codecs.primary().probe_hardware_decoder(codec) {
                Ok(found) => {
                    tracing::info!(%codec, backend = %found.backend, "a hardware video decoder can be made");
                    true
                }
                Err(error) => {
                    tracing::info!(%codec, %error, "no hardware video decoder can be made");
                    false
                }
            }),
        )
    }

    /// [`with_hardware_decode`](Self::with_hardware_decode) with the probe
    /// given: what a test runs without a GPU.
    #[must_use]
    pub fn with_hardware_decode_probe(
        mut self,
        governed: CodecSet,
        probe: HardwareDecodeProbe,
    ) -> Self {
        self.offer = Arc::new(DecodeOffer::new(governed, Some(probe)));
        self
    }

    /// The codecs this client tells a room it decodes now: those it was
    /// made with, and the governed ones while they are offered.
    #[must_use]
    pub fn decode_codecs(&self) -> CodecSet {
        self.offer.adjust(self.decode)
    }

    /// Test patterns and the software codecs: the video of a client
    /// without a shell, and what the engine falls back to when the
    /// platform names none. It encodes H.264 and decodes H.264 and AV1,
    /// all on the CPU.
    #[must_use]
    pub fn synthetic() -> Self {
        Self::new(
            Codecs::software(),
            Self::software_decode(),
            SyntheticSources,
        )
    }

    /// Test patterns on the codecs of the machine, hardware first: it
    /// captures nothing, and watches as the client of a user does. It tells
    /// a room that it decodes H.265 while a hardware decoder of it can be
    /// made ([`VideoHost::with_hardware_decode`]).
    #[must_use]
    pub fn patterns() -> Self {
        Self::new(Codecs::builtin(), Self::software_decode(), SyntheticSources)
            .with_hardware_decode(CodecSet::of(Codec::H265))
    }

    /// What the software decoders of `parties-encdec` take.
    const fn software_decode() -> CodecSet {
        CodecSet::of(Codec::Av1).with(Codec::H264)
    }

    /// The same host with a capture of the sound of what is shared
    /// (`parties_video::stream_audio`): it is started once a share that
    /// asks for sound is live, on the blocking pool, and stopped with the
    /// share or with the setting. What it captures is encoded and sent as
    /// the share's screen-audio track. A host without one shares without
    /// sound and says so
    /// ([`SoundProblem::NoCapture`](super::SoundProblem::NoCapture)).
    #[must_use]
    pub fn with_stream_audio(mut self, provider: Arc<dyn StreamAudioProvider>) -> Self {
        self.stream_audio = Some(provider);
        self
    }

    /// The same host, whose hardware decoders leave the pictures of the
    /// watched streams on the graphics card `card` names, which draws
    /// them. It is asked when a decoder is made, on the decoder's thread:
    /// a window knows its card only once it has drawn.
    #[must_use]
    pub fn with_drawing_card(
        mut self,
        card: impl Fn() -> Option<DrawingCard> + Send + Sync + 'static,
    ) -> Self {
        self.drawing_card = Some(DrawingCardSource::new(card));
        self
    }

    /// The same host, whose shares send a preview picture of themselves
    /// every `interval` instead of every
    /// [`TRACK_PREVIEW_INTERVAL`](parties_proto::limits::TRACK_PREVIEW_INTERVAL)
    /// (a minute). For tests, which do not wait a minute: a server takes
    /// no picture of a track sooner after the last than its own minimum,
    /// whatever a client is set to.
    #[must_use]
    pub const fn with_preview_interval(mut self, interval: Duration) -> Self {
        self.preview_interval = interval;
        self
    }
}

#[cfg(windows)]
mod system {
    //! The video of a Windows shell. It shared a real monitor once; no
    //! test runs it: everything here opens the screen, a camera or the GPU.

    use parties_video::source::windows::camera::CameraSource;
    use parties_video::source::windows::capture_device_handle;
    use parties_video::source::windows::enumerate;
    use parties_video::source::windows::screen::{CaptureTarget, ScreenSource};
    use parties_video::source::windows::thumbnail as gdi;

    use super::{
        Camera, Codec, CodecSet, Codecs, NativeHandle, OpenedSource, ShareSource, ShareTargets,
        SourceError, SyntheticSources, Thumbnail, ThumbnailError, VideoHost, VideoSources,
    };

    /// The screens, windows and cameras of Windows: Windows Graphics
    /// Capture and Media Foundation, as `parties-video` wraps them. Test
    /// patterns open too, and are not listed.
    #[derive(Clone, Copy, Debug, Default)]
    pub struct SystemSources;

    impl SystemSources {
        fn capture(target: CaptureTarget) -> Result<OpenedSource, SourceError> {
            // The source makes a Direct3D 11 device of its own; the
            // scaler and the encoder are given the same one.
            let source = ScreenSource::new(target, None)?;
            let device = source.device_handle();
            let scaler = source.scaler_factory();
            let preview = source.preview_reader_factory();
            Ok(OpenedSource {
                source: Box::new(source),
                device: Some(device),
                scaler: Some(scaler),
                preview: Some(preview),
            })
        }
    }

    impl VideoSources for SystemSources {
        fn targets(&self) -> ShareTargets {
            ShareTargets {
                screens: enumerate::screens(),
                windows: enumerate::windows(),
                // A machine whose cameras cannot be listed has none to
                // offer.
                cameras: enumerate::cameras().unwrap_or_default(),
                ..ShareTargets::default()
            }
        }

        fn active_window(&self) -> Result<Option<ShareSource>, SourceError> {
            Ok(enumerate::active_window().map(ShareSource::from))
        }

        /// The cameras of Media Foundation with the modes each reports.
        /// Reading the modes makes the device source of each camera and
        /// shuts it down again; no stream is started and no picture is
        /// read. **Never run**: it needs a camera.
        fn cameras(&self) -> Vec<Camera> {
            let devices = match enumerate::camera_devices() {
                Ok(devices) => devices,
                Err(error) => {
                    // A machine whose cameras cannot be listed has none
                    // to offer.
                    tracing::warn!(%error, "the cameras could not be listed");
                    Vec::new()
                }
            };
            devices
                .into_iter()
                .map(|device| {
                    tracing::info!(
                        camera = %device.name,
                        modes = device.modes.len(),
                        "a camera was listed"
                    );
                    Camera {
                        name: device.name,
                        source: ShareSource::Camera { id: device.id },
                        modes: device.modes,
                    }
                })
                .collect()
        }

        fn encoder_device(&self) -> Option<NativeHandle> {
            match capture_device_handle() {
                Ok(device) => Some(device),
                Err(error) => {
                    // Without a device a share of a screen does not open
                    // either; the look says what is left.
                    tracing::warn!(%error, "no Direct3D 11 device for the look at the encoders");
                    None
                }
            }
        }

        fn open(&self, source: &ShareSource) -> Result<OpenedSource, SourceError> {
            match source {
                ShareSource::Screen { id } => Self::capture(CaptureTarget::Monitor(*id)),
                ShareSource::Window { id, .. } => Self::capture(CaptureTarget::Window(*id)),
                ShareSource::Camera { id } => Ok(OpenedSource {
                    source: Box::new(CameraSource::new(id.clone())),
                    device: None,
                    scaler: None,
                    preview: None,
                }),
                ShareSource::Synthetic(_) => SyntheticSources::open_pattern(source),
            }
        }

        fn thumbnail(&self, source: &ShareSource) -> Result<Thumbnail, ThumbnailError> {
            match source {
                ShareSource::Screen { id } => gdi::of_screen(*id),
                ShareSource::Window { id, .. } => gdi::of_window(*id),
                // A camera is not opened for a picture: its light would
                // come on for a list.
                ShareSource::Camera { .. } => Err(ThumbnailError::Unavailable(
                    "a camera is not opened for a small picture",
                )),
                ShareSource::Synthetic(_) => SyntheticSources.thumbnail(source),
            }
        }

        fn icon(&self, source: &ShareSource) -> Option<Thumbnail> {
            match source {
                ShareSource::Window { id, .. } => gdi::icon_of_window(*id),
                _ => None,
            }
        }

        fn thumbnail_backend(&self) -> &'static str {
            gdi::BACKEND
        }
    }

    impl VideoHost {
        /// The video of a Windows shell: screens and windows through
        /// Windows Graphics Capture, cameras through Media Foundation,
        /// and the built-in codecs, hardware first.
        ///
        /// It tells a room that it decodes H.264 and AV1, which the
        /// software decoders guarantee on every machine, and H.265 while a
        /// hardware decoder of it can be made
        /// ([`VideoHost::with_hardware_decode`]): probed when a session is
        /// first in a voice room, withdrawn when a stream of it cannot be
        /// decoded.
        ///
        /// **Never run** as a whole: a share through it captures the
        /// screen or a camera and opens the GPU's encoder. Its probe ran
        /// in `parties-encdec`'s hardware tests.
        #[must_use]
        pub fn system() -> Self {
            Self::new(Codecs::builtin(), Self::software_decode(), SystemSources)
                .with_hardware_decode(CodecSet::of(Codec::H265))
        }
    }
}

#[cfg(target_os = "macos")]
mod system {
    //! The video of a Mac. No test runs it: everything here looks at the
    //! screen or opens a camera, and only where its user allowed that.

    use parties_video::source::macos::camera::{self, CameraSource};
    use parties_video::source::macos::screen::ScreenSource;
    use parties_video::source::macos::{CaptureTarget, enumerate, thumbnail as pictures};

    use parties_video::source::targets::{CameraDevice, CameraTarget};
    use parties_video::source::{SourceKind, VideoSource};

    use super::{
        Camera, Codec, CodecSet, Codecs, OpenedSource, ShareSource, ShareTargets, SourceError,
        SyntheticSources, Thumbnail, ThumbnailError, VideoHost, VideoSources,
    };

    /// The screens and windows of macOS through ScreenCaptureKit, and its
    /// cameras through AVFoundation. Test patterns open too, and are not
    /// listed.
    #[derive(Clone, Copy, Debug, Default)]
    pub struct SystemSources;

    impl SystemSources {
        /// `source`, whose pictures are in CoreVideo buffers, as those of
        /// every source of a Mac are.
        fn opened(source: impl VideoSource + 'static) -> OpenedSource {
            OpenedSource {
                source: Box::new(source),
                // The encoder needs no device to read the pictures.
                device: None,
                scaler: Some(ScreenSource::scaler_factory()),
                preview: Some(ScreenSource::preview_reader_factory()),
            }
        }

        /// The cameras with their modes. None is opened, and the user is
        /// not asked.
        fn devices() -> Vec<CameraDevice> {
            camera::cameras().unwrap_or_else(|error| {
                // A machine whose cameras cannot be listed has none to
                // offer.
                tracing::warn!(%error, "the cameras could not be listed");
                Vec::new()
            })
        }
    }

    impl VideoSources for SystemSources {
        fn targets(&self) -> ShareTargets {
            let cameras = Self::devices()
                .into_iter()
                .map(|device| CameraTarget {
                    id: device.id,
                    name: device.name,
                })
                .collect();
            let targets = ShareTargets {
                cameras,
                ..ShareTargets::default()
            };
            match enumerate::targets() {
                Ok((screens, windows)) => ShareTargets {
                    screens,
                    windows,
                    ..targets
                },
                // The picker says so for as long as it is open, and asks
                // again and again.
                Err(SourceError::NotAllowed(SourceKind::Screen)) => ShareTargets {
                    withheld: true,
                    ..targets
                },
                Err(error) => {
                    tracing::warn!(%error, "the screens and windows could not be listed");
                    targets
                }
            }
        }

        fn active_window(&self) -> Result<Option<ShareSource>, SourceError> {
            Ok(enumerate::active_window()?.map(ShareSource::from))
        }

        fn cameras(&self) -> Vec<Camera> {
            Self::devices()
                .into_iter()
                .map(|device| Camera {
                    name: device.name,
                    source: ShareSource::Camera { id: device.id },
                    modes: device.modes,
                })
                .collect()
        }

        fn open(&self, source: &ShareSource) -> Result<OpenedSource, SourceError> {
            match source {
                ShareSource::Screen { id } => {
                    Ok(Self::opened(ScreenSource::new(CaptureTarget::Display(*id))))
                }
                ShareSource::Window { id, .. } => {
                    Ok(Self::opened(ScreenSource::new(CaptureTarget::Window(*id))))
                }
                ShareSource::Camera { id } => Ok(Self::opened(CameraSource::new(id.clone()))),
                ShareSource::Synthetic(_) => SyntheticSources::open_pattern(source),
            }
        }

        fn thumbnail(&self, source: &ShareSource) -> Result<Thumbnail, ThumbnailError> {
            match source {
                ShareSource::Screen { id } => pictures::of_screen(*id),
                ShareSource::Window { id, .. } => pictures::of_window(*id),
                ShareSource::Camera { .. } => Err(ThumbnailError::Unavailable(
                    "a camera is not opened for a small picture",
                )),
                ShareSource::Synthetic(_) => SyntheticSources.thumbnail(source),
            }
        }

        fn icon(&self, source: &ShareSource) -> Option<Thumbnail> {
            match source {
                ShareSource::Window { process_id, .. } => pictures::icon_of_process(*process_id),
                _ => None,
            }
        }

        fn thumbnail_backend(&self) -> &'static str {
            pictures::BACKEND
        }
    }

    impl VideoHost {
        /// The video of a Mac: screens and windows through
        /// ScreenCaptureKit, cameras through AVFoundation, and the
        /// built-in codecs, hardware first. It
        /// tells a room what it decodes as [`VideoHost::patterns`] does.
        #[must_use]
        pub fn system() -> Self {
            Self::new(Codecs::builtin(), Self::software_decode(), SystemSources)
                .with_hardware_decode(CodecSet::of(Codec::H265))
        }
    }
}

#[cfg(any(windows, target_os = "macos"))]
pub use self::system::SystemSources;

#[cfg(test)]
mod tests {
    use core::time::Duration;

    use parties_video::SourceRequest;

    use super::*;

    /// A backend that, like the hardware encoders of Windows, makes
    /// nothing without the device of the share.
    struct NeedsDevice;

    struct Idle(parties_encdec::EncoderInfo);

    impl parties_encdec::VideoEncoder for Idle {
        fn encode(
            &mut self,
            _frame: &parties_encdec::GpuFrame,
            _force_keyframe: bool,
        ) -> Result<Option<parties_encdec::EncodedFrame>, parties_encdec::EncodeError> {
            Ok(None)
        }

        fn set_bitrate(&mut self, _bits_per_second: u32) {}

        fn info(&self) -> parties_encdec::EncoderInfo {
            self.0
        }
    }

    impl parties_encdec::EncoderFactory for NeedsDevice {
        fn backend(&self) -> parties_encdec::Backend {
            parties_encdec::Backend::Nvenc
        }

        fn codecs(&self) -> Option<CodecSet> {
            Some(CodecSet::ALL)
        }

        fn create(
            &self,
            config: &parties_encdec::EncoderConfig,
            codec: Codec,
        ) -> Result<Box<dyn parties_encdec::VideoEncoder>, parties_encdec::CreateError> {
            if config.device.is_none() {
                return Err(parties_encdec::CreateError::Unavailable {
                    backend: self.backend(),
                    reason: "the configuration has no device",
                });
            }
            Ok(Box::new(Idle(parties_encdec::EncoderInfo {
                backend: self.backend(),
                codec,
                width: config.width,
                height: config.height,
            })))
        }
    }

    /// Sources whose shares hand their encoder a device, or none.
    struct Desk {
        device: bool,
    }

    impl VideoSources for Desk {
        fn targets(&self) -> ShareTargets {
            ShareTargets::default()
        }

        fn encoder_device(&self) -> Option<NativeHandle> {
            // Any payload stands for the device: the backend only looks
            // whether there is one.
            self.device.then(|| NativeHandle::new(7_u8))
        }

        fn open(&self, _source: &ShareSource) -> Result<OpenedSource, SourceError> {
            Err(SourceError::Unavailable("nothing opens here"))
        }
    }

    #[test]
    fn the_look_at_the_encoders_runs_on_the_device_of_a_share() {
        let codecs = || {
            let mut hardware = parties_encdec::Registry::new(parties_encdec::Platform::Windows);
            hardware
                .register_encoder(Box::new(NeedsDevice))
                .expect("a backend of the Windows chain, once");
            let software = parties_encdec::Registry::new(parties_encdec::Platform::Windows);
            Codecs::new(Arc::new(hardware), Arc::new(software))
        };
        // With the device of a share the hardware encoder answers, for
        // every codec a user can prefer.
        let host = VideoHost::new(codecs(), CodecSet::EMPTY, Desk { device: true });
        let survey = host.survey_encoders();
        assert_eq!(survey.encoders.len(), EncoderSurvey::CODECS.len());
        for codec in EncoderSurvey::CODECS {
            let found = survey.preferring(codec).expect("an encoder of the codec");
            assert_eq!(
                (found.codec, found.backend),
                (codec, parties_encdec::Backend::Nvenc)
            );
            assert!(found.hardware());
        }
        // Without one it refuses, as it refuses a share without one: the
        // look does not name an encoder no share would get.
        let host = VideoHost::new(codecs(), CodecSet::EMPTY, Desk { device: false });
        assert!(host.survey_encoders().encoders.is_empty());
        // A probe of the caller's takes the place of all of it.
        let host = host.with_encoder_probe(Arc::new(EncoderSurvey::default));
        assert_eq!(host.survey_encoders(), EncoderSurvey::default());
    }

    #[test]
    fn a_camera_is_encoded_on_a_device_like_a_screen() {
        let codecs = || {
            let registry = Arc::new(parties_encdec::Registry::new(
                parties_encdec::Platform::Windows,
            ));
            Codecs::new(Arc::clone(&registry), registry)
        };
        let camera = ShareSource::Camera { id: "cam".into() };
        let screen = ShareSource::Screen { id: 1 };
        let pattern = ShareSource::Synthetic(SyntheticPattern {
            kind: ShareKind::Camera,
            width: 1280,
            height: 720,
            fps: 30,
            detail: 0,
        });
        let host = VideoHost::new(codecs(), CodecSet::EMPTY, Desk { device: true });
        // A camera's pictures are in memory and its source has no device:
        // the share gets the one the look at the encoders has.
        assert!(host.share_device(&camera, None).is_some());
        // A source with a device of its own keeps it.
        let own = NativeHandle::new(9_u16);
        let kept = host
            .share_device(&screen, Some(own.clone()))
            .expect("the device of the source");
        assert!(kept.downcast_ref::<u16>().is_some());
        let kept = host
            .share_device(&camera, Some(own))
            .expect("the device of the source");
        assert!(kept.downcast_ref::<u16>().is_some());
        // Nothing else is given one: a capture that came without a device
        // has no pictures an encoder could take on one, and a pattern
        // opens no GPU.
        assert!(host.share_device(&screen, None).is_none());
        assert!(host.share_device(&pattern, None).is_none());
        // A host without one has none to give.
        let host = VideoHost::new(codecs(), CodecSet::EMPTY, Desk { device: false });
        assert!(host.share_device(&camera, None).is_none());
    }

    #[test]
    fn the_default_host_offers_patterns_and_refuses_devices() {
        let host = VideoHost::synthetic();
        let targets = host.sources.targets();
        assert!(targets.screens.is_empty() && targets.windows.is_empty());
        assert!(targets.cameras.is_empty());
        let kinds: Vec<ShareKind> = targets
            .synthetic
            .iter()
            .map(|target| target.pattern.kind)
            .collect();
        assert_eq!(kinds, [ShareKind::Screen, ShareKind::Camera]);
        assert!(host.decode.contains(Codec::H264) && host.decode.contains(Codec::Av1));
        assert!(!host.decode.contains(Codec::H265));

        for device in [
            ShareSource::Screen { id: 1 },
            ShareSource::Window {
                id: 1,
                process_id: 1,
            },
            ShareSource::Camera { id: "cam".into() },
        ] {
            assert!(matches!(
                host.sources.open(&device),
                Err(SourceError::Unavailable(_))
            ));
        }
    }

    #[test]
    fn a_pattern_opens_and_yields_pictures() {
        let host = VideoHost::synthetic();
        let pattern = host.sources.targets().synthetic[1].pattern;
        let mut opened = host
            .sources
            .open(&ShareSource::Synthetic(pattern))
            .expect("a pattern opens");
        assert!(opened.device.is_none());
        // Pictures in memory: the pipeline scales them itself.
        assert!(opened.scaler.is_none() && opened.preview.is_none());
        opened
            .source
            .start(&SourceRequest {
                fps: 30,
                max_size: None,
            })
            .expect("it starts");
        let frame = opened
            .source
            .next_frame(Duration::from_secs(1))
            .expect("the source runs")
            .expect("a picture in time");
        assert_eq!((frame.frame.width, frame.frame.height), (640, 360));

        // A rate of zero is brought to one a pipeline takes.
        let still = SyntheticPattern { fps: 0, ..pattern };
        let mut opened = host
            .sources
            .open(&ShareSource::Synthetic(still))
            .expect("the pattern opens");
        opened
            .source
            .start(&SourceRequest {
                fps: 30,
                max_size: None,
            })
            .expect("it starts");

        // A size no encoder takes is refused before anything is drawn.
        for (width, height) in [(0, 360), (640, 0), (63, 360), (u32::MAX, u32::MAX)] {
            let odd = SyntheticPattern {
                width,
                height,
                ..pattern
            };
            assert!(matches!(
                host.sources.open(&ShareSource::Synthetic(odd)),
                Err(SourceError::Unavailable(_))
            ));
        }
    }
}
