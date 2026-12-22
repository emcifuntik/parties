//! Scaling frames that live on the GPU before the encoder: the seam the
//! send pipeline calls ([`GpuScaler`]), how it gets one
//! ([`ScalerFactory`]), and the platform-free parts of a scaler (the pool
//! of its targets, [`TargetPool`], and where the picture goes in a target,
//! [`placement`]).
//!
//! A frame in system memory is scaled by the pipeline itself
//! ([`crate::sizing::scale_i420`]). A frame on the GPU is scaled by the
//! scaler of its device, on that device, into a texture of the encode size;
//! nothing is copied to system memory. The size is the same arithmetic for
//! both ([`crate::sizing::encode_size`]). A frame already of the encode
//! size goes to the encoder as it is.
//!
//! | Scaler | Module | Platform | State |
//! |---|---|---|---|
//! | Direct3D 11 pixel shader, box filter | `source::windows::scaler` | Windows | Its test passes on WARP and on a GPU (an RTX 5090); it scaled a real share to 1080 and to 720 lines |
//! | `VTPixelTransferSession`, averaging | `source::macos::transfer` | macOS | Tested in the usual tests |
//!
//! # The pool and the encoders
//!
//! A scaler writes into a small ring of targets of the encode size
//! ([`SCALE_POOL_TARGETS`]), made once per size and used in turn. The ring
//! is the bound the encoders' input registration has
//! (`parties_encdec::backends::vendor::MAX_REGISTERED_INPUTS`, four): NVENC
//! and AMF register the textures they see and recognise them again, so
//! every target stays registered and read in place, and nothing is made per
//! frame. A target is written again only after the other three were: the
//! encoder takes a frame by reference and has let go of its texture when
//! `encode` returns, or holds it (AMF's pipeline) for fewer frames than the
//! ring has. A new encode size empties the ring; the new encoder starts
//! with an empty registration table as well.
//!
//! # Failures
//!
//! The pipeline's answer to a scaler that fails (see [`crate::send`]):
//!
//! - **A lost device** ([`ScaleError::DeviceLost`]) is answered as the
//!   encoder's: the frame is dropped, the next encoder comes from the
//!   software codecs, and the scaler is made anew for the next frame.
//! - **A scaler that cannot be made**, or fails on
//!   [`MAX_CONSECUTIVE_SCALE_FAILURES`] frames in a row, is given up for
//!   the rest of the share. Frames on the GPU then go at their captured
//!   size, as on a host that gives no scaler: the scale setting does not
//!   apply to them, and a picture higher than the member's roles allow is
//!   refused by the server, which ends the share
//!   (`ShareEnd::Limit(MaxVideoHeight)` in `parties-core`). Ending the
//!   share is better than sending nothing: the user hears why.

use std::sync::Arc;

use parties_encdec::{GpuFrame, Surface, SurfaceKind, SurfaceLayout};
use thiserror::Error;

/// Targets a scaler keeps per encode size: four, the number of input
/// textures NVENC and AMF register
/// (`parties_encdec::backends::vendor::MAX_REGISTERED_INPUTS`). Beyond it
/// the oldest target is written again.
pub const SCALE_POOL_TARGETS: usize = 4;

/// Scale failures in a row (other than a lost device) after which the
/// scaler is given up for the share.
pub const MAX_CONSECUTIVE_SCALE_FAILURES: u32 = 10;

/// Why a frame could not be scaled.
#[derive(Clone, Debug, PartialEq, Eq, Error)]
#[non_exhaustive]
pub enum ScaleError {
    /// The device is lost (a driver reset).
    #[error("the scaler's device is lost")]
    DeviceLost,
    /// The scaler does not take this kind of surface, or not this one (a
    /// texture of another device, another pixel format).
    #[error("the scaler cannot take this {0}")]
    UnsupportedSurface(SurfaceKind),
    /// The device has no scaler the crate can use.
    #[error("scaling is not available on this device: {0}")]
    Unavailable(&'static str),
    /// A call into the platform failed.
    #[error("{operation} failed with code {code:#x}")]
    Platform {
        /// The call, by its name in the platform's documentation.
        operation: &'static str,
        /// The status it returned (an `HRESULT` on Windows).
        code: i64,
    },
}

/// Scales frames of one device on that device. See the
/// [module documentation](self).
///
/// One thread owns a scaler at a time: the send pipeline's encode thread.
pub trait GpuScaler: Send {
    /// `frame` scaled to `width` x `height` (both even), on the same
    /// device, with its timestamp. The visible part of the frame (its
    /// crop) fills the target, or is placed as [`placement`] says. The
    /// result is a target of the scaler's pool: valid until the scaler has
    /// written [`SCALE_POOL_TARGETS`] more frames.
    ///
    /// # Errors
    ///
    /// [`ScaleError`]: what the pipeline does about each is in the module
    /// documentation.
    fn scale(&mut self, frame: &GpuFrame, width: u32, height: u32) -> Result<GpuFrame, ScaleError>;

    /// The bytes of GPU memory the scaler's targets hold now.
    fn memory_bytes(&self) -> u64;
}

/// The function a [`ScalerFactory`] calls.
type MakeScaler = dyn Fn() -> Result<Box<dyn GpuScaler>, ScaleError> + Send + Sync;

/// Makes the scaler of a source's device. A source that hands out frames on
/// the GPU gives one with its device; the send pipeline calls it on its
/// encode thread, the first time a frame needs scaling, and again after a
/// lost device. Cheap to clone.
#[derive(Clone)]
pub struct ScalerFactory(Arc<MakeScaler>);

impl ScalerFactory {
    /// A factory that calls `make`.
    pub fn new(
        make: impl Fn() -> Result<Box<dyn GpuScaler>, ScaleError> + Send + Sync + 'static,
    ) -> Self {
        Self(Arc::new(make))
    }

    /// Makes a scaler.
    ///
    /// # Errors
    ///
    /// Why none can be made on the device.
    pub fn create(&self) -> Result<Box<dyn GpuScaler>, ScaleError> {
        (self.0)()
    }
}

impl core::fmt::Debug for ScalerFactory {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str("ScalerFactory(..)")
    }
}

/// The layout of a frame on the GPU, `None` for one in system memory.
#[must_use]
pub const fn layout_of(frame: &GpuFrame) -> Option<SurfaceLayout> {
    match &frame.surface {
        Surface::D3d11(texture) => Some(texture.layout),
        Surface::PixelBuffer(buffer) => Some(buffer.layout),
        _ => None,
    }
}

/// Whether a frame on the GPU can go to an encoder of `width` x `height`
/// as it is: its surface is exactly that size, with nothing cropped. Such a
/// frame is never scaled.
#[must_use]
pub fn fits(frame: &GpuFrame, width: u32, height: u32) -> bool {
    layout_of(frame).is_some_and(|layout| {
        layout.surface_width == width
            && layout.surface_height == height
            && layout.crop_x == 0
            && layout.crop_y == 0
            && frame.width == width
            && frame.height == height
    })
}

/// The size the visible `source` picture takes in a `target` of the encode
/// size, placed at its top left corner. A side that is the target's, or one
/// pixel short of it (an odd capture whose encode size was rounded up to
/// even), is kept at 1:1 and the rest of the target is black: a stretch by
/// one pixel would resample, and blur, the whole picture. Any other side is
/// stretched to the target's.
#[must_use]
pub const fn placement(source: (u32, u32), target: (u32, u32)) -> (u32, u32) {
    const fn side(source: u32, target: u32) -> u32 {
        if source <= target && target - source <= 1 {
            source
        } else {
            target
        }
    }
    (side(source.0, target.0), side(source.1, target.1))
}

/// The most bilinear taps a scaler takes per axis for one output pixel.
pub const MAX_FILTER_TAPS: u32 = 8;

/// Bilinear taps per axis that make a box filter from `source` pixels down
/// to `target`: one tap averages two neighbours, so a reduction of `r`:1
/// needs `ceil(r / 2)` taps, evenly spread, to average all the pixels an
/// output pixel covers. One tap at 2:1 and below (and when enlarging); two
/// at 4:1, an exact 4x4 box with the other axis; at most
/// [`MAX_FILTER_TAPS`] (16:1, far below anything a limit asks for).
#[must_use]
pub const fn box_taps(source: u32, target: u32) -> u32 {
    if target == 0 || source <= target.saturating_mul(2) {
        return 1;
    }
    let taps = source.div_ceil(target.saturating_mul(2));
    if taps > MAX_FILTER_TAPS {
        MAX_FILTER_TAPS
    } else {
        taps
    }
}

/// A ring of at most [`SCALE_POOL_TARGETS`] scale targets of one size. See
/// the [module documentation](self). `T` is the platform's target (a
/// texture and its views); the pool only orders them.
#[derive(Debug)]
pub struct TargetPool<T> {
    size: (u32, u32),
    targets: Vec<T>,
    next: usize,
    made: u64,
}

impl<T> Default for TargetPool<T> {
    fn default() -> Self {
        Self::new()
    }
}

impl<T> TargetPool<T> {
    /// An empty pool.
    #[must_use]
    pub fn new() -> Self {
        Self {
            size: (0, 0),
            targets: Vec::with_capacity(SCALE_POOL_TARGETS),
            next: 0,
            made: 0,
        }
    }

    /// The next target of `size`: a new one, made by `make`, while the
    /// pool holds fewer than [`SCALE_POOL_TARGETS`], then the one written
    /// longest ago. A size other than the pool's empties it first.
    ///
    /// # Errors
    ///
    /// What `make` returned; the pool is unchanged but for the emptying.
    pub fn next<E>(
        &mut self,
        size: (u32, u32),
        make: impl FnOnce() -> Result<T, E>,
    ) -> Result<&T, E> {
        if self.size != size {
            self.clear();
            self.size = size;
        }
        let index = if self.targets.len() < SCALE_POOL_TARGETS {
            self.targets.push(make()?);
            self.made = self.made.saturating_add(1);
            self.targets.len() - 1
        } else {
            self.next % self.targets.len()
        };
        self.next = (index + 1) % SCALE_POOL_TARGETS;
        Ok(&self.targets[index])
    }

    /// Releases every target.
    pub fn clear(&mut self) {
        self.targets.clear();
        self.next = 0;
        self.size = (0, 0);
    }

    /// How many targets the pool holds.
    #[must_use]
    pub fn len(&self) -> usize {
        self.targets.len()
    }

    /// Whether it holds none.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.targets.is_empty()
    }

    /// The size of its targets, 0 by 0 when empty.
    #[must_use]
    pub const fn size(&self) -> (u32, u32) {
        self.size
    }

    /// Targets made since the pool was, across sizes.
    #[must_use]
    pub const fn made(&self) -> u64 {
        self.made
    }

    /// The bytes its targets hold at `bytes_per_pixel`.
    #[must_use]
    pub fn memory_bytes(&self, bytes_per_pixel: u64) -> u64 {
        let (width, height) = self.size;
        (self.targets.len() as u64)
            .saturating_mul(u64::from(width))
            .saturating_mul(u64::from(height))
            .saturating_mul(bytes_per_pixel)
    }
}

#[cfg(test)]
mod tests {
    use parties_encdec::{D3d11Texture, NativeHandle, PixelFormat};

    use super::*;

    #[test]
    fn box_taps_cover_the_pixels_an_output_pixel_takes() {
        assert_eq!(box_taps(1920, 1920), 1);
        assert_eq!(box_taps(1280, 1920), 1);
        assert_eq!(box_taps(2560, 1920), 1);
        assert_eq!(box_taps(3840, 1920), 1);
        assert_eq!(box_taps(3840, 1280), 2);
        assert_eq!(box_taps(3840, 960), 2);
        assert_eq!(box_taps(3840, 640), 3);
        assert_eq!(box_taps(3840, 1), MAX_FILTER_TAPS);
        assert_eq!(box_taps(3840, 0), 1);
    }

    fn texture(width: u32, height: u32, layout: SurfaceLayout) -> GpuFrame {
        GpuFrame {
            timestamp: 0,
            width,
            height,
            surface: Surface::D3d11(D3d11Texture {
                texture: NativeHandle::new(()),
                layout,
            }),
        }
    }

    #[test]
    fn a_frame_of_the_encode_size_fits() {
        let exact = texture(
            1920,
            1080,
            SurfaceLayout::uncropped(1920, 1080, PixelFormat::Bgra8),
        );
        assert!(fits(&exact, 1920, 1080));
        assert!(!fits(&exact, 1280, 720));
        // A decoder's padded surface is cropped: not as it is.
        let padded = texture(
            1920,
            1080,
            SurfaceLayout {
                surface_height: 1088,
                ..SurfaceLayout::uncropped(1920, 1080, PixelFormat::Bgra8)
            },
        );
        assert!(!fits(&padded, 1920, 1080));
        let offset = texture(
            1920,
            1080,
            SurfaceLayout {
                crop_x: 2,
                ..SurfaceLayout::uncropped(1920, 1080, PixelFormat::Bgra8)
            },
        );
        assert!(!fits(&offset, 1920, 1080));
        // A frame in memory is never "as it is" for the GPU path.
        let memory = GpuFrame::from_i420(
            crate::source::synthetic::render(0, 64, 64).expect("a pattern"),
            0,
        );
        assert!(layout_of(&memory).is_none());
        assert!(!fits(&memory, 64, 64));
    }

    #[test]
    fn an_odd_side_is_padded_and_others_are_stretched() {
        assert_eq!(placement((1365, 767), (1366, 768)), (1365, 767));
        assert_eq!(placement((1366, 768), (1366, 768)), (1366, 768));
        assert_eq!(placement((3840, 2160), (1920, 1080)), (1920, 1080));
        assert_eq!(placement((1365, 2160), (1366, 1080)), (1365, 1080));
        // Upwards (the minimum encode size) is stretched too.
        assert_eq!(placement((40, 40), (64, 64)), (64, 64));
    }

    #[test]
    fn the_pool_is_a_ring_of_four_per_size() {
        let mut pool = TargetPool::new();
        let mut counter = 0_u32;
        let mut make = || -> Result<u32, ()> {
            counter += 1;
            Ok(counter)
        };
        let order: Vec<u32> = (0..10)
            .map(|_| *pool.next((1920, 1080), &mut make).expect("made"))
            .collect();
        assert_eq!(order, [1, 2, 3, 4, 1, 2, 3, 4, 1, 2]);
        assert_eq!(pool.len(), SCALE_POOL_TARGETS);
        assert_eq!(pool.made(), 4);
        assert_eq!(pool.memory_bytes(4), 4 * 1920 * 1080 * 4);

        // A new size: the old targets go, four new ones at most.
        let order: Vec<u32> = (0..6)
            .map(|_| *pool.next((1280, 720), &mut make).expect("made"))
            .collect();
        assert_eq!(order, [5, 6, 7, 8, 5, 6]);
        assert_eq!(pool.size(), (1280, 720));
        assert_eq!(pool.made(), 8);

        // A target that cannot be made leaves the pool as it was.
        pool.clear();
        assert!(pool.is_empty());
        assert_eq!(
            pool.next((640, 360), || Err::<u32, _>("no memory")),
            Err("no memory")
        );
        assert!(pool.is_empty());
        assert_eq!(pool.memory_bytes(4), 0);
    }
}
