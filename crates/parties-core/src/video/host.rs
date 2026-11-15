//! Where sources and codecs come from: the seam to the platform
//! (`docs/rust-rewrite/08-client-design.md` sections 2 and 5).
//!
//! The engine captures through [`VideoSource`], the trait of
//! `parties-video`, and encodes and decodes through its [`Codecs`]. The
//! shell supplies both as a [`VideoHost`]
//! ([`PlatformServices::video_host`](crate::PlatformServices::video_host)).
//!
//! | Host | Sources | Codecs | State |
//! |---|---|---|---|
//! | [`VideoHost::synthetic`] | Test patterns | Software | The default: what a headless client and every test run on. It opens no device and no GPU |
//! | [`VideoHost::system`] (Windows) | Windows Graphics Capture, Media Foundation cameras, test patterns | Hardware first | Shared a real monitor and decoded it with NVDEC (2026-11-15); windows and cameras have not run. Its tests need the screen, a camera and the GPU |
//!
//! Making a host touches nothing: no device is listed, opened or asked for
//! before a caller lists the targets or starts a share.

use std::sync::Arc;

use parties_encdec::limits::MAX_FRAME_DIMENSION;
use parties_encdec::{Codec, CodecSet, NativeHandle};
use parties_video::limits::{MAX_FPS, MIN_ENCODE_DIMENSION, MIN_FPS};
use parties_video::source::synthetic::SyntheticSource;
use parties_video::stream_audio::StreamAudioProvider;
use parties_video::{Codecs, PreviewReaderFactory, ScalerFactory, SourceError, VideoSource};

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
/// Both calls run on the blocking pool of the engine's runtime, never on
/// a session's task: listing windows and opening a capture may take their
/// time.
pub trait VideoSources: Send + Sync + 'static {
    /// What can be shared right now.
    fn targets(&self) -> ShareTargets;

    /// Opens a source for a share. It is not started: the send pipeline
    /// does that.
    ///
    /// # Errors
    ///
    /// Why the source cannot be captured here.
    fn open(&self, source: &ShareSource) -> Result<OpenedSource, SourceError>;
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
}

impl VideoSources for SyntheticSources {
    fn targets(&self) -> ShareTargets {
        ShareTargets {
            synthetic: Self::patterns(),
            ..ShareTargets::default()
        }
    }

    fn open(&self, source: &ShareSource) -> Result<OpenedSource, SourceError> {
        Self::open_pattern(source)
    }
}

/// The video an engine runs on: the sources, the codecs, what this client
/// can decode, and the capture of a share's sound. Cloning it is cheap:
/// the clones share all of it.
#[derive(Clone)]
pub struct VideoHost {
    pub(crate) codecs: Codecs,
    pub(crate) decode: CodecSet,
    pub(crate) sources: Arc<dyn VideoSources>,
    pub(crate) stream_audio: Option<Arc<dyn StreamAudioProvider>>,
}

impl core::fmt::Debug for VideoHost {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("VideoHost")
            .field("decode", &self.decode)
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
            sources: Arc::new(sources),
            stream_audio: None,
        }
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

    /// What the software decoders of `parties-encdec` take.
    const fn software_decode() -> CodecSet {
        CodecSet::of(Codec::Av1).with(Codec::H264)
    }

    /// The same host with a capture of the sound of what is shared: it is
    /// started with a share that asks for sound and stopped with it
    /// (`parties_video::stream_audio`). Nothing sends what it captures
    /// yet.
    #[must_use]
    pub fn with_stream_audio(mut self, provider: Arc<dyn StreamAudioProvider>) -> Self {
        self.stream_audio = Some(provider);
        self
    }
}

#[cfg(windows)]
mod system {
    //! The video of a Windows shell. It shared a real monitor once; no
    //! test runs it: everything here opens the screen, a camera or the GPU.

    use parties_video::source::windows::camera::CameraSource;
    use parties_video::source::windows::enumerate;
    use parties_video::source::windows::screen::{CaptureTarget, ScreenSource};

    use super::{
        Codecs, OpenedSource, ShareSource, ShareTargets, SourceError, SyntheticSources, VideoHost,
        VideoSources,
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
                synthetic: Vec::new(),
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
    }

    impl VideoHost {
        /// The video of a Windows shell: screens and windows through
        /// Windows Graphics Capture, cameras through Media Foundation,
        /// and the built-in codecs, hardware first.
        ///
        /// It tells a room that it decodes H.264 and AV1, which the
        /// software decoders guarantee on every machine; a shell that
        /// knows its GPU decodes H.265 says so with [`VideoHost::new`].
        ///
        /// **Never run**: a share through it captures the screen or a
        /// camera and opens the GPU's encoder.
        #[must_use]
        pub fn system() -> Self {
            Self::new(Codecs::builtin(), Self::software_decode(), SystemSources)
        }
    }
}

#[cfg(windows)]
pub use self::system::SystemSources;

#[cfg(test)]
mod tests {
    use core::time::Duration;

    use parties_video::SourceRequest;

    use super::*;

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
