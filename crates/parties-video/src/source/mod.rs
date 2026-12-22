//! Video sources: what a send pipeline captures from.
//!
//! A [`VideoSource`] yields [`CapturedFrame`]s, each with its capture time
//! on the pipelines' clock ([`crate::clock`]). It captures at its own rate
//! (a display's refresh rate, a camera format's frame rate); the pipeline
//! owns the pacing and thins that down to the share's frame rate
//! ([`crate::pacing`]). A source may use the rate it is told as a hint to
//! capture less ([`VideoSource::set_rate`]).
//!
//! | Source | Module | Platform | State |
//! |---|---|---|---|
//! | Moving test pattern | [`synthetic`] | All | Complete, tested; for tests and a headless client |
//! | Screen or window | `windows::screen` | Windows | Windows Graphics Capture; ran once on a real machine (a monitor, 2026-11-15), its tests are ignored (they need the screen) |
//! | Screen or window | `macos::screen` | macOS | ScreenCaptureKit; its tests are ignored (they need the screen and its user's permission) and passed on a real Mac (2026-12-22) |
//! | Camera | `windows::camera` | Windows | Media Foundation; written and compiled, never run (it needs a camera) |
//! | What can be shared | [`targets`], `windows::enumerate` | Windows | The picker's lists; the filters are pure and tested on scripted lists, the enumeration itself ran once on a real machine and has no test that runs |
//! | Small pictures of what can be shared | [`thumbnail`], `windows::thumbnail` | Windows | GDI: the desktop's picture for a display, `PrintWindow` for a window, the window's icon. The sizes and the pixel arithmetic are pure and tested; the GDI path is tested on a bitmap in memory; taking a picture of the real screen or of a real window is `#[ignore]`d and was not run |
//! | Camera | `macos::camera` | macOS | AVFoundation; the choices are tested, no camera was opened yet |
//! | The lists, pictures and icons of the picker | `macos::enumerate`, `macos::thumbnail` | macOS | ScreenCaptureKit; tried with the capture |
//!
//! The sound of a shared screen or window is not captured here: see
//! [`crate::stream_audio`].

pub mod camera_format;
#[cfg(target_os = "macos")]
pub mod macos;
pub mod synthetic;
pub mod targets;
pub mod thumbnail;
#[cfg(windows)]
pub mod windows;

use core::time::Duration;

use parties_encdec::GpuFrame;
use thiserror::Error;

/// What kind of thing a source captures.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SourceKind {
    /// A whole display.
    Screen,
    /// One window.
    Window,
    /// A camera.
    Camera,
    /// A generated pattern.
    Synthetic,
}

/// What a pipeline asks of its source when it starts it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct SourceRequest {
    /// The frame rate of the share. A source may capture faster; the
    /// pipeline drops the excess.
    pub fps: u32,
    /// The largest size the share will be encoded at, when the source can
    /// choose (a camera's format). Larger frames are scaled down by the
    /// pipeline.
    pub max_size: Option<(u32, u32)>,
}

/// One captured picture.
#[derive(Clone, Debug)]
pub struct CapturedFrame {
    /// The picture: a Direct3D 11 texture from Windows capture, a CoreVideo
    /// buffer from that of macOS, planes in memory from the synthetic
    /// source.
    pub frame: GpuFrame,
    /// When it was captured, on [`crate::clock::now_us`].
    pub capture_us: i64,
}

/// What a source knows of the frame it gave last, beyond the picture
/// ([`VideoSource::last_frame_detail`]): what the rhythm of a share is
/// measured with ([`crate::delivery`]). All of it is optional; a source
/// that knows nothing says so with the default.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct FrameDetail {
    /// When the system composed the picture, on [`crate::clock::now_us`]:
    /// earlier than [`CapturedFrame::capture_us`] by as long as the frame
    /// waited for the capture thread.
    pub composed_us: Option<i64>,
    /// The share of the picture's area that changed since the delivery
    /// before, from 0 to 1.
    pub changed: Option<f32>,
    /// How many deliveries of the system this one replaced before the
    /// source was asked for a frame: the capture thread came late for
    /// them, and only the newest is handed out.
    pub merged: u32,
}

/// Why a source cannot go on.
#[derive(Clone, Debug, PartialEq, Eq, Error)]
#[non_exhaustive]
pub enum SourceError {
    /// What was captured is gone: the window was closed, the display
    /// unplugged, the camera removed. The share ends.
    #[error("the captured {0:?} is gone")]
    Closed(SourceKind),
    /// The capture device is lost (a driver reset). The share may be
    /// restarted with a new source.
    #[error("the capture device is lost")]
    DeviceLost,
    /// The source cannot be used on this machine or now.
    #[error("the source is not available: {0}")]
    Unavailable(&'static str),
    /// The user does not let the program record the screen, or use a
    /// camera.
    #[error("the user does not let the program capture a {0:?}")]
    NotAllowed(SourceKind),
    /// The user ended the capture with a control of the system.
    #[error("the user ended the capture in the system")]
    Stopped,
    /// A call into the operating system failed.
    #[error("{operation} failed with code {code:#x}")]
    Platform {
        /// The call, by its name in the platform's documentation.
        operation: &'static str,
        /// The status it returned (an `HRESULT` on Windows).
        code: i64,
    },
}

/// A source of video. See the [module documentation](self).
///
/// One thread owns a source at a time: the pipeline's capture thread.
pub trait VideoSource: Send {
    /// What it captures.
    fn kind(&self) -> SourceKind;

    /// Starts capturing.
    ///
    /// # Errors
    ///
    /// Why the source cannot capture.
    fn start(&mut self, request: &SourceRequest) -> Result<(), SourceError>;

    /// The next captured frame, waiting up to `timeout` for one.
    /// `Ok(None)`: nothing was captured within it (a static screen gives
    /// nothing new).
    ///
    /// # Errors
    ///
    /// Why the source cannot go on; the pipeline stops capturing.
    fn next_frame(&mut self, timeout: Duration) -> Result<Option<CapturedFrame>, SourceError>;

    /// The share's frame rate changed. A hint; the pipeline paces anyway.
    fn set_rate(&mut self, _fps: u32) {}

    /// Whether the frame [`next_frame`](Self::next_frame) returned last
    /// went on toward the encoder. `false`: the pacer holds it for its
    /// deadline, and until this is called again with `true` (the deadline
    /// came and nothing newer did, so the frame is sent after all) the
    /// source may write its next frame over it.
    ///
    /// A source that delivers faster than the share's rate, as a screen
    /// does, would otherwise use up the storage it lends out for frames
    /// nobody encodes. A source that wraps another passes this on.
    fn last_frame_used(&mut self, _used: bool) {}

    /// What the source knows of the frame [`next_frame`](Self::next_frame)
    /// returned last. A source that wraps another passes this on.
    fn last_frame_detail(&self) -> FrameDetail {
        FrameDetail::default()
    }

    /// Stops capturing and releases what the source holds. Called once by
    /// the pipeline; dropping the source must do the same.
    fn stop(&mut self) {}
}
