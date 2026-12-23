//! The user's own picture of a capture that lives on the GPU: a small
//! copy read back to system memory for the preview tile, at the frame
//! rate of the share
//! (`docs/architecture/02-target-architecture.md` section 10, the third
//! exception under "Copies").
//!
//! A share is previewed from its source, before the encoder. A picture in
//! memory (a camera, a test pattern) goes to the preview as it is. A
//! screen or a window is captured into a texture of the capture's own
//! Direct3D 11 device, which the window cannot draw: it is shared with no
//! other device (`08-client-design.md` section 6.4). For those the source
//! gives a [`PreviewReaderFactory`] with its device, and [`GpuPreview`]
//! asks the reader for a picture in memory:
//!
//! ```text
//! capture thread: frame on the GPU ─► GpuPreview::offer
//!                                       │ collect: the picture submitted before, if the GPU is done (never waits)
//!                                       │ pacer: the frame rate of the share
//!                                       ▼ submit: on the capture's device, scale into a box of
//!                                         PREVIEW_MAX_WIDTH x PREVIEW_MAX_HEIGHT, convert to NV12,
//!                                         copy into a staging pair of the reader's ring
//! ```
//!
//! # Why it never holds the capture up
//!
//! The work runs on the capture thread, inside the source's tee, but never
//! waits for the GPU: a reader keeps a ring of
//! [`PREVIEW_READBACK_SLOTS`] staging buffers and maps the oldest one only
//! when the GPU is done with it (`D3D11_MAP_FLAG_DO_NOT_WAIT` on
//! Direct3D 11); a picture that is not ready is collected at the next turn
//! (the next captured frame, or the next time the capture thread asks its
//! source for one). A preview is therefore one captured frame late,
//! sometimes two. The ring is long enough for a GPU that is three frames
//! behind (a game that takes all of it): only when every slot of the ring
//! still waits for the GPU is the frame not submitted, and that is counted
//! ([`PreviewStats::not_ready`]).
//!
//! The scale and the colour conversion run on the GPU (a pixel shader with
//! the box filter of the send scaler, writing BT.709 limited-range NV12 as
//! a luma and a chroma plane); what the CPU does is one plain copy of the
//! mapped rows into a buffer of a bounded [`Nv12Pool`] of
//! [`PREVIEW_POOL_BUFFERS`]. That is the format the window takes with the
//! fewest copies, and 1.4 MB per picture instead of the 3.7 MB of BGRA
//! that a conversion on the CPU would read back. When every buffer of the
//! pool is out, the picture is dropped and counted
//! ([`PreviewStats::pool_exhausted`]).
//!
//! # The bounds
//!
//! - **The size** ([`preview_size`]): the picture fits a box of
//!   [`PREVIEW_MAX_WIDTH`] x [`PREVIEW_MAX_HEIGHT`] with its aspect kept,
//!   both sides even; a smaller capture is not enlarged. The box is about
//!   the largest tile the room shows the user's own stream in: on a
//!   monitor of 3840 pixels at 150 % a tile is about 1250 physical pixels
//!   wide, so 1280 columns are drawn at about 1:1, and anything larger
//!   would be read back to be thrown away by the window.
//! - **The rate**: the frame rate of the share ([`GpuPreview::set_fps`]),
//!   by the pacer of the send pipeline ([`FramePacer`]), whatever the
//!   capture's rate, and never more than [`PREVIEW_MAX_FPS`]: the user
//!   sees their share as smoothly as it is sent. (Until 2026-12 the
//!   preview was held to 15 pictures a second whatever the share's rate,
//!   which showed a share of 60 as a quarter of its frames.) A picture of
//!   1280 x 720 is 1.4 MB in NV12: 83 MB a second copied at 60 frames a
//!   second, on the capture thread, next to the hundreds of MB a second
//!   the capture of a 4K monitor copies on the GPU; a copy takes a
//!   fraction of a millisecond of the 16.7 ms the thread has for a frame.
//! - **Nothing when nobody looks**: the tee offers frames only while the
//!   preview slot is wanted; until then no reader is made and nothing is
//!   scaled, copied or read back.
//!
//! # Failures
//!
//! A reader that cannot be made, or fails in any way (a lost device
//! included), gives the preview up for the share
//! ([`PreviewStats::given_up`], counted in [`PreviewStats::failures`]);
//! the share itself is not affected. The tee then hands the slot the
//! texture as before, and the window shows its tile without a picture and
//! says why.
//!
//! | Reader | Module | Platform | State |
//! |---|---|---|---|
//! | Direct3D 11 pixel shader into R8 and R8G8 targets, two staging pairs | `source::windows::preview` | Windows | Its test passes on WARP and on a GPU (see the module) |
//! | `VTPixelTransferSession`, then a copy of its rows | `source::macos::transfer` | macOS | Tested in the usual tests |

use std::sync::Arc;

use parties_encdec::{FrameError, GpuFrame, Nv12Pool, SurfaceKind};
use thiserror::Error;

use crate::limits::MAX_FPS;
use crate::pacing::FramePacer;
use crate::source::CapturedFrame;

/// The widest preview picture, in pixels. See the
/// [module documentation](self).
pub const PREVIEW_MAX_WIDTH: u32 = 1280;

/// The highest preview picture, in pixels.
pub const PREVIEW_MAX_HEIGHT: u32 = 720;

/// The most preview pictures read back a second: what a share sends at
/// most. The preview follows the frame rate of its share
/// ([`GpuPreview::set_fps`]) below it.
pub const PREVIEW_MAX_FPS: u32 = MAX_FPS;

/// Buffers of the preview's picture pool: one in the preview slot, one a
/// renderer may still be copying from, one being written. A picture that
/// would need a fourth is dropped and counted.
pub const PREVIEW_POOL_BUFFERS: usize = 3;

/// Staging buffers a reader keeps: one being written by the GPU while the
/// one of the turn before is read, and two more for a GPU that is busy
/// with something else (a game) and takes up to three frames of the share
/// to finish a copy. A ring of two dropped every other frame of the
/// preview on such a GPU once the preview ran at the rate of the share.
pub const PREVIEW_READBACK_SLOTS: usize = 4;

/// The size of the preview of a picture of `width` x `height`: inside
/// [`PREVIEW_MAX_WIDTH`] x [`PREVIEW_MAX_HEIGHT`], the aspect kept (to the
/// nearest even pixel), both sides even, never larger than the picture.
/// `None` for a picture with a side below two pixels.
#[must_use]
pub fn preview_size(width: u32, height: u32) -> Option<(u32, u32)> {
    if width < 2 || height < 2 {
        return None;
    }
    let even = |side: u64| -> u32 { u32::try_from((side & !1).max(2)).unwrap_or(u32::MAX - 1) };
    let (w, h) = (u64::from(width), u64::from(height));
    let (box_w, box_h) = (u64::from(PREVIEW_MAX_WIDTH), u64::from(PREVIEW_MAX_HEIGHT));
    if w <= box_w && h <= box_h {
        return Some((even(w), even(h)));
    }
    // The other side, rounded to the nearest even number: twice the
    // rounded half.
    let scaled = |side: u64, num: u64, den: u64| ((side * num + den) / (2 * den)) * 2;
    Some(if w * box_h >= h * box_w {
        // Wider than the box: the width fills it.
        (even(box_w), even(scaled(h, box_w, w)))
    } else {
        (even(scaled(w, box_h, h)), even(box_h))
    })
}

/// The BT.709 limited-range colour of an sRGB pixel, as the reader's
/// shader computes it and the window's shader expects it: `(Y, U, V)` with
/// Y in 16..=235 and U, V in 16..=240. The reference the tests hold the
/// reader to.
#[must_use]
pub fn bt709_limited(red: u8, green: u8, blue: u8) -> (u8, u8, u8) {
    let (r, g, b) = (
        f32::from(red) / 255.0,
        f32::from(green) / 255.0,
        f32::from(blue) / 255.0,
    );
    let luma = 0.2126 * r + 0.7152 * g + 0.0722 * b;
    let u = (b - luma) / 1.8556;
    let v = (r - luma) / 1.5748;
    let byte = |value: f32| value.round().clamp(0.0, 255.0) as u8;
    (
        byte(16.0 + 219.0 * luma),
        byte(128.0 + 224.0 * u),
        byte(128.0 + 224.0 * v),
    )
}

/// Why a preview picture could not be made.
#[derive(Clone, Debug, PartialEq, Eq, Error)]
#[non_exhaustive]
pub enum PreviewError {
    /// The device is lost (a driver reset).
    #[error("the preview reader's device is lost")]
    DeviceLost,
    /// The reader does not take this kind of surface, or not this one (a
    /// texture of another device, another pixel format).
    #[error("the preview reader cannot take this {0}")]
    UnsupportedSurface(SurfaceKind),
    /// The device has no reader the crate can use.
    #[error("no preview can be read back on this device: {0}")]
    Unavailable(&'static str),
    /// A call into the platform failed.
    #[error("{operation} failed with code {code:#x}")]
    Platform {
        /// The call, by its name in the platform's documentation.
        operation: &'static str,
        /// The status it returned (an `HRESULT` on Windows).
        code: i64,
    },
    /// The mapped rows did not make a picture.
    #[error("the read-back picture: {0}")]
    Frame(FrameError),
}

/// What [`PreviewReader::collect`] found.
#[derive(Debug)]
#[non_exhaustive]
pub enum Collected {
    /// Nothing was submitted that is not collected yet.
    Idle,
    /// The GPU has not finished the oldest submission; it stays.
    NotReady,
    /// The oldest submission was ready, but every buffer of the pool was
    /// out: it is dropped.
    Exhausted,
    /// The oldest submission, as NV12 in a buffer of the pool, with the
    /// timestamp of its frame, and the tag it was submitted with.
    Picture {
        /// The picture, in memory.
        frame: GpuFrame,
        /// What [`PreviewReader::submit`] was given.
        tag: i64,
    },
}

/// Reads frames of one device back to memory, small. See the
/// [module documentation](self).
///
/// One thread owns a reader at a time: the capture thread.
pub trait PreviewReader: Send {
    /// Starts to read `frame` back at `size` (both sides even): it is
    /// scaled and converted on its device and copied into a free staging
    /// buffer, without waiting for the GPU. `tag` comes back with the
    /// picture. `Ok(false)`: every staging buffer still waits to be
    /// collected, and nothing was done.
    ///
    /// # Errors
    ///
    /// [`PreviewError`]; the preview is given up after any.
    fn submit(
        &mut self,
        frame: &GpuFrame,
        size: (u32, u32),
        tag: i64,
    ) -> Result<bool, PreviewError>;

    /// The oldest submission, if the GPU is done with it, copied into a
    /// buffer of `pool`. Never waits for the GPU. Submissions are
    /// collected in the order they were made.
    ///
    /// # Errors
    ///
    /// [`PreviewError`]; the preview is given up after any.
    fn collect(&mut self, pool: &Nv12Pool) -> Result<Collected, PreviewError>;

    /// The bytes of GPU memory the reader's textures hold now.
    fn memory_bytes(&self) -> u64;
}

/// The function a [`PreviewReaderFactory`] calls.
type MakeReader = dyn Fn() -> Result<Box<dyn PreviewReader>, PreviewError> + Send + Sync;

/// Makes the preview reader of a source's device. A source that hands out
/// frames on the GPU gives one with its device; the preview calls it on
/// the capture thread, the first time a frame is to be previewed. Cheap
/// to clone.
#[derive(Clone)]
pub struct PreviewReaderFactory(Arc<MakeReader>);

impl PreviewReaderFactory {
    /// A factory that calls `make`.
    pub fn new(
        make: impl Fn() -> Result<Box<dyn PreviewReader>, PreviewError> + Send + Sync + 'static,
    ) -> Self {
        Self(Arc::new(make))
    }

    /// Makes a reader.
    ///
    /// # Errors
    ///
    /// Why none can be made on the device.
    pub fn create(&self) -> Result<Box<dyn PreviewReader>, PreviewError> {
        (self.0)()
    }
}

impl core::fmt::Debug for PreviewReaderFactory {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str("PreviewReaderFactory(..)")
    }
}

/// What became of the preview of a capture on the GPU, since the share
/// started.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PreviewStats {
    /// Frames scaled, converted and copied into a staging buffer.
    pub submitted: u64,
    /// Pictures read back and handed to the preview.
    pub read_back: u64,
    /// Frames the pacer let through that were not submitted because every
    /// staging buffer still waited for the GPU.
    pub not_ready: u64,
    /// Pictures read back that were dropped because every buffer of the
    /// pool was out.
    pub pool_exhausted: u64,
    /// Failures: a reader that could not be made, or failed. The first
    /// one gives the preview up.
    pub failures: u64,
    /// Whether the preview of frames on the GPU was given up for the
    /// share: its reader failed, or the source gave none.
    pub given_up: bool,
    /// The bytes of GPU memory the reader holds now.
    pub memory_bytes: u64,
}

/// The reader, as far as the preview got with it.
enum ReaderState {
    /// Not made yet: nothing was previewed.
    Idle,
    /// Made.
    Ready(Box<dyn PreviewReader>),
    /// Given up for the share.
    GivenUp,
}

/// The preview of the frames of a source on the GPU. Pure but for the
/// reader it calls: time is an argument. See the
/// [module documentation](self).
pub struct GpuPreview {
    factory: Option<PreviewReaderFactory>,
    reader: ReaderState,
    pacer: FramePacer,
    pool: Nv12Pool,
    stats: PreviewStats,
}

impl core::fmt::Debug for GpuPreview {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("GpuPreview")
            .field("factory", &self.factory.is_some())
            .field("stats", &self.stats)
            .finish_non_exhaustive()
    }
}

impl GpuPreview {
    /// The preview of a source whose frames on the GPU `factory` reads
    /// back; without one they cannot be previewed. Nothing is made until
    /// the first frame is offered. Until it is told the rate of its share
    /// ([`Self::set_fps`]) it lets through every frame up to
    /// [`PREVIEW_MAX_FPS`] a second.
    #[must_use]
    pub fn new(factory: Option<PreviewReaderFactory>) -> Self {
        Self {
            factory,
            reader: ReaderState::Idle,
            pacer: FramePacer::new(PREVIEW_MAX_FPS),
            pool: Nv12Pool::new(PREVIEW_POOL_BUFFERS),
            stats: PreviewStats::default(),
        }
    }

    /// The frame rate of the share: the preview shows as many pictures a
    /// second, and never more than [`PREVIEW_MAX_FPS`]. A share that is
    /// brought down (a limit of the member's roles, a refusal of the
    /// server) brings its preview down with it.
    pub const fn set_fps(&mut self, fps: u32) {
        self.pacer.set_fps(if fps > PREVIEW_MAX_FPS {
            PREVIEW_MAX_FPS
        } else {
            fps
        });
    }

    /// A frame captured at `now_us` while somebody looks at the preview.
    /// Returns a picture in memory when one is ready: of an earlier frame,
    /// since the GPU is never waited for. A frame in memory is none of
    /// this preview's business: `None`, and nothing is done.
    pub fn offer(&mut self, frame: &GpuFrame, now_us: i64) -> Option<CapturedFrame> {
        if frame.surface.kind().in_memory() {
            return None;
        }
        self.ensure_reader();
        let ready = self.collect();
        if self.pacer.admit(now_us) {
            self.submit(frame, now_us);
        }
        self.refresh_memory();
        ready
    }

    /// No frame this turn: collects a picture submitted before, if the GPU
    /// is done with it.
    pub fn poll(&mut self) -> Option<CapturedFrame> {
        let ready = self.collect();
        self.refresh_memory();
        ready
    }

    /// Whether frames on the GPU can no longer be previewed in this share.
    #[must_use]
    pub const fn given_up(&self) -> bool {
        matches!(self.reader, ReaderState::GivenUp)
    }

    /// The counters.
    #[must_use]
    pub const fn stats(&self) -> PreviewStats {
        self.stats
    }

    /// The share stopped: the reader and what it holds go. A later frame
    /// makes a new one, unless the preview was given up.
    pub fn stop(&mut self) {
        if matches!(self.reader, ReaderState::Ready(_)) {
            self.reader = ReaderState::Idle;
        }
        self.pacer.reset();
        self.refresh_memory();
    }

    fn ensure_reader(&mut self) {
        if !matches!(self.reader, ReaderState::Idle) {
            return;
        }
        match self.factory.as_ref().map(PreviewReaderFactory::create) {
            Some(Ok(reader)) => self.reader = ReaderState::Ready(reader),
            Some(Err(error)) => self.give_up(&error),
            None => {
                self.reader = ReaderState::GivenUp;
                self.stats.given_up = true;
            }
        }
    }

    fn give_up(&mut self, error: &PreviewError) {
        tracing::warn!(%error, "the preview of the share is given up");
        self.reader = ReaderState::GivenUp;
        self.stats.failures = self.stats.failures.saturating_add(1);
        self.stats.given_up = true;
    }

    fn collect(&mut self) -> Option<CapturedFrame> {
        let ReaderState::Ready(reader) = &mut self.reader else {
            return None;
        };
        match reader.collect(&self.pool) {
            Ok(Collected::Picture { frame, tag }) => {
                self.stats.read_back = self.stats.read_back.saturating_add(1);
                Some(CapturedFrame {
                    frame,
                    capture_us: tag,
                })
            }
            Ok(Collected::Exhausted) => {
                self.stats.pool_exhausted = self.stats.pool_exhausted.saturating_add(1);
                None
            }
            Ok(Collected::Idle | Collected::NotReady) => None,
            Err(error) => {
                self.give_up(&error);
                None
            }
        }
    }

    fn submit(&mut self, frame: &GpuFrame, now_us: i64) {
        let ReaderState::Ready(reader) = &mut self.reader else {
            return;
        };
        let Some(size) = preview_size(frame.width, frame.height) else {
            return;
        };
        match reader.submit(frame, size, now_us) {
            Ok(true) => self.stats.submitted = self.stats.submitted.saturating_add(1),
            Ok(false) => self.stats.not_ready = self.stats.not_ready.saturating_add(1),
            Err(error) => self.give_up(&error),
        }
    }

    fn refresh_memory(&mut self) {
        self.stats.memory_bytes = match &self.reader {
            ReaderState::Ready(reader) => reader.memory_bytes(),
            ReaderState::Idle | ReaderState::GivenUp => 0,
        };
    }
}

#[cfg(test)]
mod tests {
    use std::collections::VecDeque;
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicU64, Ordering};

    use parties_encdec::{
        D3d11Texture, NativeHandle, Nv12Frame, PixelFormat, Surface, SurfaceLayout,
    };

    use super::*;

    #[test]
    fn the_preview_fits_the_box_with_its_aspect() {
        // 4K and 1440p: 16:9 fills the box.
        assert_eq!(preview_size(3840, 2160), Some((1280, 720)));
        assert_eq!(preview_size(2560, 1440), Some((1280, 720)));
        // Ultrawide: the width fills it.
        assert_eq!(preview_size(3440, 1440), Some((1280, 536)));
        assert_eq!(preview_size(5120, 1440), Some((1280, 360)));
        // Portrait: the height fills it.
        assert_eq!(preview_size(1080, 1920), Some((406, 720)));
        assert_eq!(preview_size(2160, 3840), Some((406, 720)));
        // 16:10 and 4:3: the height.
        assert_eq!(preview_size(2560, 1600), Some((1152, 720)));
        assert_eq!(preview_size(1600, 1200), Some((960, 720)));
        // Odd sides are made even.
        assert_eq!(preview_size(3839, 2159), Some((1280, 720)));
        assert_eq!(preview_size(1366, 768), Some((1280, 720)));
        // A picture inside the box is not enlarged.
        assert_eq!(preview_size(1280, 720), Some((1280, 720)));
        assert_eq!(preview_size(640, 360), Some((640, 360)));
        assert_eq!(preview_size(1023, 575), Some((1022, 574)));
        assert_eq!(preview_size(3, 3), Some((2, 2)));
        // Nothing of a line.
        assert_eq!(preview_size(1, 720), None);
        assert_eq!(preview_size(1280, 0), None);
        // A side far outside any capture still fits.
        assert_eq!(preview_size(u32::MAX, 2), Some((1280, 2)));
        assert_eq!(preview_size(2, u32::MAX), Some((2, 720)));
    }

    #[test]
    fn every_preview_size_is_inside_the_box_and_keeps_the_aspect() {
        for (width, height) in [
            (3840, 2160),
            (3440, 1440),
            (1080, 1920),
            (1365, 767),
            (7680, 4320),
            (2048, 1080),
            (1281, 721),
        ] {
            let (w, h) = preview_size(width, height).expect("a size");
            assert!(w <= PREVIEW_MAX_WIDTH && h <= PREVIEW_MAX_HEIGHT);
            assert!(w <= width && h <= height, "never enlarged");
            assert!(w.is_multiple_of(2) && h.is_multiple_of(2), "even");
            let aspect = f64::from(width) / f64::from(height);
            let kept = f64::from(w) / f64::from(h);
            // Within the two pixels rounding to even may cost.
            assert!(
                (kept - aspect).abs() <= aspect * 2.0 / f64::from(w.min(h)),
                "{width}x{height} -> {w}x{h}"
            );
        }
    }

    #[test]
    fn known_colours_convert_to_bt709_limited_range() {
        assert_eq!(bt709_limited(255, 255, 255), (235, 128, 128));
        assert_eq!(bt709_limited(0, 0, 0), (16, 128, 128));
        assert_eq!(bt709_limited(255, 0, 0), (63, 102, 240));
        assert_eq!(bt709_limited(0, 255, 0), (173, 42, 26));
        assert_eq!(bt709_limited(0, 0, 255), (32, 240, 118));
        assert_eq!(bt709_limited(128, 128, 128), (126, 128, 128));
    }

    fn texture(width: u32, height: u32) -> GpuFrame {
        GpuFrame {
            timestamp: 7,
            width,
            height,
            surface: Surface::D3d11(D3d11Texture {
                texture: NativeHandle::new(()),
                layout: SurfaceLayout::uncropped(width, height, PixelFormat::Bgra8),
            }),
        }
    }

    /// What the fake reader saw and how it behaves.
    #[derive(Default)]
    struct Script {
        made: AtomicU64,
        submitted: Mutex<Vec<(u32, u32, i64)>>,
        /// Collects that answer "not ready" before each picture.
        late: u32,
        /// Fail on the submit of this number (1-based), if any.
        fail_at: Option<u64>,
    }

    struct FakeReader {
        script: Arc<Script>,
        pending: VecDeque<((u32, u32), i64, u32)>,
        submits: u64,
    }

    impl PreviewReader for FakeReader {
        fn submit(
            &mut self,
            _frame: &GpuFrame,
            size: (u32, u32),
            tag: i64,
        ) -> Result<bool, PreviewError> {
            self.submits += 1;
            if self.script.fail_at == Some(self.submits) {
                return Err(PreviewError::DeviceLost);
            }
            if self.pending.len() >= PREVIEW_READBACK_SLOTS {
                return Ok(false);
            }
            self.script
                .submitted
                .lock()
                .expect("not poisoned")
                .push((size.0, size.1, tag));
            self.pending.push_back((size, tag, self.script.late));
            Ok(true)
        }

        fn collect(&mut self, pool: &Nv12Pool) -> Result<Collected, PreviewError> {
            let Some((size, tag, late)) = self.pending.front_mut() else {
                return Ok(Collected::Idle);
            };
            if *late > 0 {
                *late -= 1;
                return Ok(Collected::NotReady);
            }
            let (size, tag) = (*size, *tag);
            self.pending.pop_front();
            let row = vec![16_u8; size.0 as usize];
            let rows = |_| Some(row.as_slice());
            match Nv12Frame::copy_rows(pool, size.0, size.1, rows, rows) {
                Ok(frame) => Ok(Collected::Picture {
                    frame: GpuFrame::from_nv12(frame, 7),
                    tag,
                }),
                Err(FrameError::PoolExhausted) => Ok(Collected::Exhausted),
                Err(error) => Err(PreviewError::Frame(error)),
            }
        }

        fn memory_bytes(&self) -> u64 {
            100
        }
    }

    fn factory(script: &Arc<Script>) -> PreviewReaderFactory {
        let script = Arc::clone(script);
        PreviewReaderFactory::new(move || {
            script.made.fetch_add(1, Ordering::AcqRel);
            Ok(Box::new(FakeReader {
                script: Arc::clone(&script),
                pending: VecDeque::new(),
                submits: 0,
            }) as Box<dyn PreviewReader>)
        })
    }

    /// What a renderer saw of a picture: its capture time and size. The
    /// picture itself is let go at once, as the slot's next one replaces it.
    type Seen = (i64, u32, u32);

    /// Offers 60 frames a second of `width` x `height` for `seconds`;
    /// returns what came out.
    fn run_sized(
        preview: &mut GpuPreview,
        (width, height): (u32, u32),
        seconds: i64,
        start_us: i64,
    ) -> Vec<Seen> {
        let frame = texture(width, height);
        (0..seconds * 60)
            .filter_map(|n| preview.offer(&frame, start_us + n * 16_667))
            .map(|picture| {
                let nv12 = picture.frame.as_nv12().expect("in memory");
                (picture.capture_us, nv12.width(), nv12.height())
            })
            .collect()
    }

    /// The same for a 4K capture.
    fn run(preview: &mut GpuPreview, seconds: i64, start_us: i64) -> Vec<Seen> {
        run_sized(preview, (3840, 2160), seconds, start_us)
    }

    #[test]
    fn pictures_come_back_at_the_rate_of_the_share_and_the_preview_size() {
        let script = Arc::new(Script::default());
        let mut preview = GpuPreview::new(Some(factory(&script)));
        preview.set_fps(60);
        let pictures = run(&mut preview, 4, 0);
        // Every frame of a share of 60 from a capture of 60; one late.
        assert_eq!(pictures.len(), 4 * 60 - 1);
        let stats = preview.stats();
        assert_eq!(stats.submitted, 4 * 60);
        assert_eq!(stats.not_ready, 0);
        assert!(pictures.iter().all(|&(_, w, h)| (w, h) == (1280, 720)));

        // Told nothing, the preview takes what the capture delivers, up
        // to the most a share sends.
        let script = Arc::new(Script::default());
        let mut preview = GpuPreview::new(Some(factory(&script)));
        assert_eq!(run(&mut preview, 1, 0).len(), 59);
        // A rate above that is brought to it.
        preview.set_fps(u32::MAX);
        assert_eq!(run(&mut preview, 1, 2_000_000).len(), 60);
    }

    #[test]
    fn a_share_slower_than_its_capture_is_previewed_at_its_own_rate() {
        let script = Arc::new(Script::default());
        let mut preview = GpuPreview::new(Some(factory(&script)));
        preview.set_fps(15);
        let pictures = run(&mut preview, 4, 0);
        // 15 a second from a capture of 60; one late.
        assert!(
            (55..=60).contains(&pictures.len()),
            "{} pictures",
            pictures.len()
        );
        assert_eq!(script.made.load(Ordering::Acquire), 1);
        assert!(pictures.iter().all(|&(_, w, h)| (w, h) == (1280, 720)));
        // Each picture carries the capture time of the frame it was
        // submitted for, in order.
        let submitted = script.submitted.lock().expect("not poisoned").clone();
        let tags: Vec<i64> = pictures.iter().map(|&(tag, _, _)| tag).collect();
        let sent: Vec<i64> = submitted.iter().map(|&(_, _, tag)| tag).collect();
        assert_eq!(tags, sent[..tags.len()]);
        assert!(sent.windows(2).all(|pair| pair[1] - pair[0] >= 50_000));
        let stats = preview.stats();
        assert_eq!(stats.read_back, pictures.len() as u64);
        assert_eq!(stats.not_ready, 0);
        assert_eq!(stats.memory_bytes, 100);
        assert!(!stats.given_up && stats.failures == 0);
    }

    #[test]
    fn the_reader_is_asked_for_the_bounded_size() {
        for (source, expected) in [
            ((3440, 1440), (1280, 536)),
            ((1080, 1920), (406, 720)),
            ((1365, 767), (1280, 720)),
            // Smaller than the box: as it is, made even.
            ((800, 600), (800, 600)),
            ((641, 359), (640, 358)),
        ] {
            let script = Arc::new(Script::default());
            let mut preview = GpuPreview::new(Some(factory(&script)));
            let pictures = run_sized(&mut preview, source, 1, 0);
            assert!(!pictures.is_empty());
            assert!(
                pictures.iter().all(|&(_, w, h)| (w, h) == expected),
                "{source:?}: {pictures:?}"
            );
            let submitted = script.submitted.lock().expect("not poisoned").clone();
            assert!(submitted.iter().all(|&(w, h, _)| (w, h) == expected));
        }
    }

    #[test]
    fn a_reader_that_is_slow_is_skipped_not_waited_for() {
        let script = Arc::new(Script {
            late: 9,
            ..Script::default()
        });
        let mut preview = GpuPreview::new(Some(factory(&script)));
        let pictures = run(&mut preview, 4, 0);
        let stats = preview.stats();
        assert!(stats.not_ready > 0, "{stats:?}");
        assert_eq!(stats.read_back, pictures.len() as u64);
        assert!(!pictures.is_empty());
        // A poll without a frame collects what is left.
        let mut more = 0;
        for _ in 0..40 {
            more += usize::from(preview.poll().is_some());
        }
        assert!(more >= 1);
    }

    #[test]
    fn a_used_up_pool_drops_the_picture_and_counts_it() {
        let script = Arc::new(Script::default());
        let mut preview = GpuPreview::new(Some(factory(&script)));
        // The renderer keeps every picture: the pool runs dry.
        let frame = texture(3840, 2160);
        let kept: Vec<CapturedFrame> = (0..120)
            .filter_map(|n| preview.offer(&frame, n * 16_667))
            .collect();
        assert_eq!(kept.len(), PREVIEW_POOL_BUFFERS);
        let stats = preview.stats();
        assert!(stats.pool_exhausted > 0, "{stats:?}");
        assert!(!stats.given_up);
        // Once they are let go, pictures come again.
        drop(kept);
        assert!(!run(&mut preview, 1, 10_000_000).is_empty());
    }

    #[test]
    fn a_failing_reader_is_given_up_once() {
        let script = Arc::new(Script {
            fail_at: Some(3),
            ..Script::default()
        });
        let mut preview = GpuPreview::new(Some(factory(&script)));
        let pictures = run(&mut preview, 3, 0);
        assert!(pictures.len() <= 2);
        let stats = preview.stats();
        assert!(stats.given_up && preview.given_up());
        assert_eq!(stats.failures, 1);
        assert_eq!(stats.memory_bytes, 0, "the reader is gone");
        assert_eq!(script.made.load(Ordering::Acquire), 1, "never made again");

        // A reader that cannot be made at all.
        let mut preview = GpuPreview::new(Some(PreviewReaderFactory::new(|| {
            Err(PreviewError::Unavailable("no shader compiler"))
        })));
        assert!(run(&mut preview, 1, 0).is_empty());
        assert_eq!(preview.stats().failures, 1);
        assert!(preview.given_up());

        // A source without a reader.
        let mut preview = GpuPreview::new(None);
        assert!(run(&mut preview, 1, 0).is_empty());
        let stats = preview.stats();
        assert!(stats.given_up && stats.failures == 0 && stats.submitted == 0);
    }

    #[test]
    fn a_picture_in_memory_is_left_alone() {
        let script = Arc::new(Script::default());
        let mut preview = GpuPreview::new(Some(factory(&script)));
        let memory = GpuFrame::from_i420(
            crate::source::synthetic::render(0, 64, 64).expect("a pattern"),
            0,
        );
        for n in 0..30 {
            assert!(preview.offer(&memory, n * 100_000).is_none());
        }
        assert_eq!(script.made.load(Ordering::Acquire), 0);
        assert_eq!(preview.stats(), PreviewStats::default());
    }

    #[test]
    fn stopping_lets_the_reader_go() {
        let script = Arc::new(Script::default());
        let mut preview = GpuPreview::new(Some(factory(&script)));
        assert!(!run(&mut preview, 1, 0).is_empty());
        preview.stop();
        assert_eq!(preview.stats().memory_bytes, 0);
        assert!(!run(&mut preview, 1, 5_000_000).is_empty());
        assert_eq!(script.made.load(Ordering::Acquire), 2);
    }
}
