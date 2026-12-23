//! The cameras outside a room: what there is to choose from, and the
//! preview of a settings page
//! (`docs/architecture/08-client-design.md` section 5.8).
//!
//! A camera in a room is a share ([`VideoControl::share`](super::VideoControl::share)).
//! Before that a user chooses a camera, and its size and frame rate, and
//! looks at its picture; neither needs a session.
//!
//! - **The list** is [`Camera`]: a name, what to open, and the modes the
//!   camera offers, so that a page lists the sizes and frame rates it
//!   reaches ([`Camera::offers`]). It comes from the host
//!   ([`VideoSources::cameras`](super::VideoSources::cameras)) and lists
//!   no screen and no window.
//! - **The preview** opens one camera through the host, as a share would
//!   ([`VideoSources::open`](super::VideoSources::open)), on a thread of
//!   its own, and puts what it captures where a renderer reads it
//!   ([`VideoFrames`]). No encoder runs and nothing is sent. It ends when
//!   it is stopped, when another is started, when the camera fails, and
//!   when a camera is shared into a room: the room gets the camera. The
//!   thread stops the source and lets go of it before
//!   [`CameraPreviewState::Off`] is said, so "off" means that the camera
//!   is released.
//!
//! What is opened and released is in the log at INFO.

use core::time::Duration;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};
use std::thread::JoinHandle;

use tokio::sync::watch;

use parties_video::limits::{MAX_FPS, MIN_FPS};
use parties_video::source::camera_format::{CameraMode, CameraPixelFormat, camera_reaches};
use parties_video::source::targets::MAX_SHARE_TARGETS;
use parties_video::{SourceError, SourceRequest, VideoSource};

use super::preview::PreviewTee;
use super::preview_slot::PreviewSlot;
use super::share::MAX_ANNOUNCED_SIDE;
use super::{ShareKind, ShareSource, ShareTargets, VideoFrames, VideoHost};

/// How long the preview's thread waits for a picture before it looks
/// whether it was told to stop: a preview ends within this of being
/// stopped, and a camera that delivers nothing does not hold it.
pub const CAMERA_PREVIEW_POLL: Duration = Duration::from_millis(100);

/// A camera as a settings page lists it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Camera {
    /// What the system calls the device: shown, never interpreted.
    pub name: String,
    /// What the engine is asked to open, for a preview or a share: a
    /// camera of the machine, or the test pattern a client without
    /// capture devices has in its place.
    pub source: ShareSource,
    /// The modes the camera offers: at most
    /// [`MAX_CAMERA_MODES`](parties_video::limits::MAX_CAMERA_MODES).
    /// Empty when they could not be read.
    pub modes: Vec<CameraMode>,
}

impl Camera {
    /// Whether the camera delivers pictures at least `height` pixels high
    /// at `fps` frames a second
    /// ([`camera_reaches`](parties_video::source::camera_format::camera_reaches)).
    /// A camera whose modes are not known is taken to: nothing says that
    /// it does not, and the camera then runs at the closest it has.
    #[must_use]
    pub fn offers(&self, height: u32, fps: u32) -> bool {
        self.modes.is_empty() || camera_reaches(&self.modes, height, fps)
    }
}

/// The cameras among what can be shared: the cameras of the machine,
/// without modes, and the test patterns that stand for a camera, each
/// with the one mode it has. What a host lists that says nothing more
/// ([`VideoSources::cameras`](super::VideoSources::cameras)).
#[must_use]
pub fn cameras_of(targets: &ShareTargets) -> Vec<Camera> {
    let devices = targets.cameras.iter().map(|camera| Camera {
        name: camera.name.clone(),
        source: ShareSource::Camera {
            id: camera.id.clone(),
        },
        modes: Vec::new(),
    });
    let patterns = targets
        .synthetic
        .iter()
        .filter(|target| target.pattern.kind == ShareKind::Camera)
        .map(|target| Camera {
            name: target.name.clone(),
            source: ShareSource::Synthetic(target.pattern),
            modes: vec![CameraMode {
                width: target.pattern.width,
                height: target.pattern.height,
                rate_num: target.pattern.fps,
                rate_den: 1,
                format: CameraPixelFormat::Nv12,
            }],
        });
    devices.chain(patterns).take(MAX_SHARE_TARGETS).collect()
}

/// The size and rate a camera is asked for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CameraFormat {
    /// The highest picture, in pixels: the camera runs in the mode that
    /// covers it best. `None` for the camera's own choice.
    pub max_height: Option<u32>,
    /// Frames a second, 1 to 120.
    pub fps: u32,
}

impl CameraFormat {
    /// What a source is asked for: the box of a share of that height
    /// (`share::encode_box`), so that a preview runs in the mode a share
    /// with the same settings runs in.
    fn request(self) -> SourceRequest {
        SourceRequest {
            fps: self.fps.clamp(MIN_FPS, MAX_FPS),
            max_size: self.max_height.map(|height| (MAX_ANNOUNCED_SIDE, height)),
        }
    }
}

/// Where the camera preview stands.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum CameraPreviewState {
    /// No preview: no camera is open for one.
    #[default]
    Off,
    /// A preview was asked for and its camera is being opened.
    Starting,
    /// The camera runs and its pictures are in
    /// [`VideoControl::camera_preview_frames`](super::VideoControl::camera_preview_frames).
    Running,
    /// The camera did not open, or broke while it ran. No camera is open.
    Failed(SourceError),
}

impl CameraPreviewState {
    /// Whether a camera is open for the preview, or about to be.
    #[must_use]
    pub const fn active(&self) -> bool {
        matches!(self, Self::Starting | Self::Running)
    }
}

/// The preview that runs, as its owner holds it.
struct Current {
    stop: Arc<AtomicBool>,
    thread: JoinHandle<()>,
    slot: Arc<PreviewSlot>,
}

#[derive(Default)]
struct Inner {
    /// How many previews were started. A thread of an earlier one says
    /// nothing any more.
    generation: u64,
    current: Option<Current>,
}

/// The camera preview of an engine: one at a time.
pub(crate) struct CameraPreviews {
    state: watch::Sender<CameraPreviewState>,
    inner: Mutex<Inner>,
}

impl CameraPreviews {
    pub(crate) fn new() -> Arc<Self> {
        Arc::new(Self {
            state: watch::Sender::new(CameraPreviewState::Off),
            inner: Mutex::new(Inner::default()),
        })
    }

    fn lock(&self) -> MutexGuard<'_, Inner> {
        // The lock guards plain data: a panic while it was held left it
        // whole.
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(crate) fn subscribe(&self) -> watch::Receiver<CameraPreviewState> {
        self.state.subscribe()
    }

    /// Where the pictures of the preview are read, while there is one.
    pub(crate) fn frames(&self) -> Option<VideoFrames> {
        self.lock()
            .current
            .as_ref()
            .map(|current| VideoFrames::preview_of(Arc::clone(&current.slot)))
    }

    /// Starts the preview of `camera`, in place of the one that runs.
    pub(crate) fn start(
        self: &Arc<Self>,
        host: Arc<VideoHost>,
        camera: &Camera,
        format: CameraFormat,
    ) -> Result<(), SourceError> {
        if camera.source.kind() != ShareKind::Camera {
            return Err(SourceError::Unavailable("only a camera is previewed"));
        }
        let mut inner = self.lock();
        inner.generation = inner.generation.wrapping_add(1);
        // The preview before lets go of its camera first: the new one may
        // be of the same camera.
        let before = inner.current.take().map(|current| {
            current.stop.store(true, Ordering::Release);
            current.thread
        });
        let stop = Arc::new(AtomicBool::new(false));
        let slot = Arc::new(PreviewSlot::default());
        let job = Job {
            previews: Arc::downgrade(self),
            host,
            name: camera.name.clone(),
            source: camera.source.clone(),
            format,
            slot: Arc::clone(&slot),
            stop: Arc::clone(&stop),
            generation: inner.generation,
            before,
        };
        let spawned = std::thread::Builder::new()
            .name("parties-camera-preview".to_owned())
            .spawn(move || job.run());
        match spawned {
            Ok(thread) => {
                inner.current = Some(Current { stop, thread, slot });
                self.state.send_replace(CameraPreviewState::Starting);
                Ok(())
            }
            Err(error) => {
                tracing::error!(%error, "no thread for the camera preview");
                let error = SourceError::Unavailable("no thread for the camera preview");
                self.state
                    .send_replace(CameraPreviewState::Failed(error.clone()));
                Err(error)
            }
        }
    }

    /// Tells the preview to end. Its thread says
    /// [`CameraPreviewState::Off`] once the camera is released; a preview
    /// that failed is put away at once.
    pub(crate) fn stop(&self) {
        let inner = self.lock();
        match &inner.current {
            Some(current) => current.stop.store(true, Ordering::Release),
            None => {
                self.state.send_if_modified(|state| {
                    let failed = matches!(state, CameraPreviewState::Failed(_));
                    if failed {
                        *state = CameraPreviewState::Off;
                    }
                    failed
                });
            }
        }
    }

    /// Ends the preview and waits until its camera is released.
    pub(crate) async fn release(&self) {
        self.stop();
        let mut state = self.state.subscribe();
        // The sender is `self`: it outlives the wait.
        let _ = state.wait_for(|state| !state.active()).await;
    }

    /// The thread of the preview `generation` has ended, with its camera
    /// released.
    fn ended(&self, generation: u64, state: CameraPreviewState) {
        let mut inner = self.lock();
        if inner.generation == generation {
            // The handle of a thread that is about to return.
            inner.current = None;
            self.state.send_replace(state);
        }
    }

    /// The thread of the preview `generation` says where it stands.
    fn say(&self, generation: u64, state: CameraPreviewState) {
        let inner = self.lock();
        if inner.generation == generation {
            self.state.send_replace(state);
        }
    }
}

/// What the thread of a preview works from.
struct Job {
    /// Weak: an engine that is dropped ends its preview.
    previews: Weak<CameraPreviews>,
    host: Arc<VideoHost>,
    name: String,
    source: ShareSource,
    format: CameraFormat,
    slot: Arc<PreviewSlot>,
    stop: Arc<AtomicBool>,
    generation: u64,
    /// The thread of the preview this one replaces.
    before: Option<JoinHandle<()>>,
}

impl Job {
    fn stopped(&self) -> bool {
        self.stop.load(Ordering::Acquire) || self.previews.strong_count() == 0
    }

    fn run(mut self) {
        if let Some(before) = self.before.take() {
            // A panic there released its camera as well.
            let _ = before.join();
        }
        let state = match self.capture() {
            Ok(()) => CameraPreviewState::Off,
            Err(error) => {
                tracing::warn!(camera = %self.name, %error, "the camera preview failed");
                CameraPreviewState::Failed(error)
            }
        };
        if let Some(previews) = self.previews.upgrade() {
            previews.ended(self.generation, state);
        }
    }

    /// Opens the camera and hands its pictures to the slot until told to
    /// stop. The camera is released when this returns.
    fn capture(&self) -> Result<(), SourceError> {
        if self.stopped() {
            return Ok(());
        }
        let opened = self.host.sources.open(&self.source)?;
        let mut tee = PreviewTee::with_slot(opened.source, opened.preview, Arc::clone(&self.slot));
        let request = self.format.request();
        if let Err(error) = tee.start(&request) {
            tee.stop();
            return Err(error);
        }
        tracing::info!(
            camera = %self.name,
            fps = request.fps,
            max_height = ?self.format.max_height,
            "the camera preview runs"
        );
        if let Some(previews) = self.previews.upgrade() {
            previews.say(self.generation, CameraPreviewState::Running);
        }
        let mut size = None;
        let result = loop {
            if self.stopped() {
                break Ok(());
            }
            if let Err(error) = tee.next_frame(CAMERA_PREVIEW_POLL) {
                break Err(error);
            }
            // The mode the camera runs in, once, for the log.
            if size.is_none()
                && let Some((width, height)) = self.slot.captured_size()
            {
                size = Some((width, height));
                tracing::info!(camera = %self.name, width, height, "the camera delivers pictures");
            }
        };
        tee.stop();
        drop(tee);
        tracing::info!(camera = %self.name, "the camera preview ended: the camera is released");
        result
    }
}

#[cfg(test)]
mod tests {
    use parties_video::source::targets::CameraTarget;

    use super::super::{SyntheticPattern, SyntheticSources, SyntheticTarget, VideoSources};
    use super::*;

    #[test]
    fn the_cameras_are_the_devices_and_the_patterns_that_stand_for_one() {
        let targets = ShareTargets {
            cameras: vec![CameraTarget {
                id: "usb#1".to_owned(),
                name: "Integrated camera".to_owned(),
            }],
            synthetic: SyntheticSources::patterns(),
            ..ShareTargets::default()
        };
        let cameras = cameras_of(&targets);
        assert_eq!(cameras.len(), 2, "{cameras:?}");
        assert_eq!(cameras[0].name, "Integrated camera");
        assert_eq!(
            cameras[0].source,
            ShareSource::Camera {
                id: "usb#1".to_owned()
            }
        );
        // Nothing is known of the device: nothing is ruled out.
        assert!(cameras[0].modes.is_empty());
        assert!(cameras[0].offers(1080, 60));
        // The pattern that stands for a screen is no camera; the one for
        // a camera has the one mode it draws.
        assert_eq!(cameras[1].name, "Test pattern (camera)");
        assert!(cameras[1].offers(360, 30));
        assert!(!cameras[1].offers(720, 30));
        assert!(!cameras[1].offers(360, 60));

        // The host without devices lists that pattern, and no more than a
        // picker holds.
        let listed = SyntheticSources.cameras();
        assert_eq!(listed, cameras[1..]);
        let many = ShareTargets {
            synthetic: vec![
                SyntheticTarget {
                    name: "Pattern".to_owned(),
                    pattern: SyntheticPattern {
                        kind: ShareKind::Camera,
                        width: 640,
                        height: 360,
                        fps: 30,
                        detail: 0,
                    },
                };
                MAX_SHARE_TARGETS + 5
            ],
            ..ShareTargets::default()
        };
        assert_eq!(cameras_of(&many).len(), MAX_SHARE_TARGETS);
    }

    #[test]
    fn a_format_asks_for_the_box_of_a_share() {
        let request = CameraFormat {
            max_height: Some(720),
            fps: 500,
        }
        .request();
        assert_eq!(request.fps, MAX_FPS);
        assert_eq!(request.max_size, Some((MAX_ANNOUNCED_SIDE, 720)));
        let request = CameraFormat {
            max_height: None,
            fps: 0,
        }
        .request();
        assert_eq!((request.fps, request.max_size), (MIN_FPS, None));
    }
}
