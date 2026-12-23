//! Pictures in CoreVideo buffers, scaled by the system: the scaler of what
//! is sent ([`crate::scale`]) and the reader of the user's own preview
//! ([`crate::preview`]).
//!
//! `VTPixelTransferSession` does both, on whatever part of the machine it
//! finds best, and has written the picture when it returns. It averages the
//! pixels a smaller one covers: without being told to it leaves out rows,
//! and small text with them. What it writes is of BT.709, whatever the
//! picture came in.

use core::ptr::{self, NonNull};
use std::collections::VecDeque;

use objc2_core_foundation::{CFBoolean, CFDictionary, CFRetained, CFString, CFType};
use objc2_core_video::{
    CVPixelBuffer, CVPixelBufferCreate, kCVImageBufferYCbCrMatrix_ITU_R_709_2,
    kCVPixelBufferIOSurfacePropertiesKey, kCVPixelBufferMetalCompatibilityKey,
    kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange,
};
use objc2_video_toolbox::{
    VTPixelTransferSession, VTSessionSetProperty, kVTDownsamplingMode_Average,
    kVTPixelTransferPropertyKey_DestinationYCbCrMatrix,
    kVTPixelTransferPropertyKey_DownsamplingMode,
};
use parties_encdec::backends::video_toolbox::CoreVideoBuffer;
use parties_encdec::{
    GpuFrame, NativeHandle, Nv12Pool, PixelBuffer, PixelFormat, Surface, SurfaceLayout,
};

use crate::preview::{
    Collected, PREVIEW_READBACK_SLOTS, PreviewError, PreviewReader, PreviewReaderFactory,
};
use crate::scale::{GpuScaler, ScaleError, ScalerFactory, TargetPool};
use crate::source::SourceError;

/// The picture is not in a buffer that can be read here.
struct NotOurs;

/// Why a picture was not written.
enum Failed {
    /// Its buffer is of a kind that is not known here, or shows more than
    /// the picture.
    NotOurs,
    /// A call that failed, and its status.
    Call(&'static str, i32),
}

impl From<NotOurs> for Failed {
    fn from(_: NotOurs) -> Self {
        Self::NotOurs
    }
}

/// The session of the system, and the buffers it writes into.
struct Transfer {
    session: CFRetained<VTPixelTransferSession>,
    targets: TargetPool<CFRetained<CVPixelBuffer>>,
}

// SAFETY: CoreFoundation objects are counted atomically; the session and
// the buffers it writes are used by the thread that owns this value.
#[allow(unsafe_code)]
unsafe impl Send for Transfer {}

impl Drop for Transfer {
    fn drop(&mut self) {
        // SAFETY: nothing uses the session after this.
        #[allow(unsafe_code)]
        unsafe {
            self.session.invalidate();
        }
    }
}

impl Transfer {
    fn new() -> Result<Self, (&'static str, i32)> {
        let mut session: *mut VTPixelTransferSession = ptr::null_mut();
        // SAFETY: the place for the session is valid, and the session the
        // call leaves there is ours to release.
        #[allow(unsafe_code)]
        let (status, session) = unsafe {
            let status = VTPixelTransferSession::create(None, NonNull::from(&mut session));
            (
                status,
                NonNull::new(session).map(|made| CFRetained::from_raw(made)),
            )
        };
        let session = session.ok_or(("VTPixelTransferSessionCreate", status))?;
        // SAFETY: a live session, and constants of its framework that
        // belong together.
        #[allow(unsafe_code)]
        let status = unsafe {
            VTSessionSetProperty(
                &session,
                kVTPixelTransferPropertyKey_DownsamplingMode,
                Some(kVTDownsamplingMode_Average),
            )
        };
        if status != 0 {
            tracing::warn!(status, "pictures are made smaller without averaging");
        }
        // SAFETY: as above.
        #[allow(unsafe_code)]
        let status = unsafe {
            VTSessionSetProperty(
                &session,
                kVTPixelTransferPropertyKey_DestinationYCbCrMatrix,
                Some(kCVImageBufferYCbCrMatrix_ITU_R_709_2),
            )
        };
        if status != 0 {
            tracing::warn!(status, "pictures keep the colours they come with");
        }
        Ok(Self {
            session,
            targets: TargetPool::new(),
        })
    }

    /// The picture of `frame`, written into a buffer of `size` that stays
    /// as it is until the pool comes round to it again.
    fn write(&mut self, frame: &GpuFrame, size: (u32, u32)) -> Result<CoreVideoBuffer, Failed> {
        self.copy(held(frame)?, size)
    }

    fn copy(
        &mut self,
        source: &CoreVideoBuffer,
        size: (u32, u32),
    ) -> Result<CoreVideoBuffer, Failed> {
        let target = self
            .targets
            .next(size, || buffer(size))
            .map_err(|status| Failed::Call("CVPixelBufferCreate", status))?
            .clone();
        // SAFETY: two live buffers; nobody else writes the second.
        #[allow(unsafe_code)]
        let status = unsafe { self.session.transfer_image(&source.retained(), &target) };
        if status == 0 {
            Ok(CoreVideoBuffer::new(target))
        } else {
            Err(Failed::Call("VTPixelTransferSessionTransferImage", status))
        }
    }

    /// NV12 is a byte of brightness a pixel and half a byte of colour.
    fn memory_bytes(&self) -> u64 {
        self.targets.memory_bytes(3) / 2
    }
}

/// The buffer `frame` fills.
fn held(frame: &GpuFrame) -> Result<&CoreVideoBuffer, NotOurs> {
    let Surface::PixelBuffer(picture) = &frame.surface else {
        return Err(NotOurs);
    };
    picture
        .buffer
        .downcast_ref::<CoreVideoBuffer>()
        .filter(|buffer| buffer.size() == (frame.width, frame.height))
        .ok_or(NotOurs)
}

/// A new NV12 buffer of `size` that Metal and the encoder can read.
fn buffer(size: (u32, u32)) -> Result<CFRetained<CVPixelBuffer>, i32> {
    let surface = CFDictionary::<CFString, CFType>::from_slices(&[], &[]);
    // SAFETY: constants of CoreVideo.
    #[allow(unsafe_code)]
    let keys: [&CFString; 2] = unsafe {
        [
            kCVPixelBufferMetalCompatibilityKey,
            kCVPixelBufferIOSurfacePropertiesKey,
        ]
    };
    let values: [&CFType; 2] = [CFBoolean::new(true), surface.as_opaque()];
    let attributes = CFDictionary::<CFString, CFType>::from_slices(&keys, &values);
    let mut made: *mut CVPixelBuffer = ptr::null_mut();
    // SAFETY: the attributes hold what their keys ask for, the place for
    // the buffer is valid, and the buffer the call leaves there is ours.
    #[allow(unsafe_code)]
    unsafe {
        let status = CVPixelBufferCreate(
            None,
            size.0 as usize,
            size.1 as usize,
            kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange,
            Some(attributes.as_opaque()),
            NonNull::from(&mut made),
        );
        NonNull::new(made)
            .map(|made| CFRetained::from_raw(made))
            .ok_or(status)
    }
}

/// Writes pictures of other colours anew in BT.709.
pub(super) struct Converter(Transfer);

impl Converter {
    pub(super) fn new() -> Result<Self, SourceError> {
        Transfer::new()
            .map(Self)
            .map_err(|(operation, status)| SourceError::Platform {
                operation,
                code: status.into(),
            })
    }

    pub(super) fn convert(
        &mut self,
        picture: &CoreVideoBuffer,
        size: (u32, u32),
    ) -> Result<CoreVideoBuffer, SourceError> {
        self.0.copy(picture, size).map_err(|failed| match failed {
            Failed::NotOurs => SourceError::Unavailable("a picture of another kind"),
            Failed::Call(operation, status) => SourceError::Platform {
                operation,
                code: status.into(),
            },
        })
    }
}

/// Scales pictures in CoreVideo buffers. See the
/// [module documentation](self).
pub struct VideoToolboxScaler(Transfer);

impl VideoToolboxScaler {
    /// Makes one.
    ///
    /// # Errors
    ///
    /// Why the system gave no session.
    pub fn new() -> Result<Self, ScaleError> {
        Transfer::new()
            .map(Self)
            .map_err(|(operation, status)| ScaleError::Platform {
                operation,
                code: status.into(),
            })
    }

    /// Makes them for the send pipeline.
    #[must_use]
    pub fn factory() -> ScalerFactory {
        ScalerFactory::new(|| Ok(Box::new(Self::new()?)))
    }
}

impl core::fmt::Debug for VideoToolboxScaler {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("VideoToolboxScaler")
            .field("size", &self.0.targets.size())
            .finish_non_exhaustive()
    }
}

impl GpuScaler for VideoToolboxScaler {
    fn scale(&mut self, frame: &GpuFrame, width: u32, height: u32) -> Result<GpuFrame, ScaleError> {
        let buffer = self
            .0
            .write(frame, (width, height))
            .map_err(|failed| match failed {
                Failed::NotOurs => ScaleError::UnsupportedSurface(frame.surface.kind()),
                Failed::Call(operation, status) => ScaleError::Platform {
                    operation,
                    code: status.into(),
                },
            })?;
        Ok(GpuFrame {
            timestamp: frame.timestamp,
            width,
            height,
            surface: Surface::PixelBuffer(PixelBuffer {
                buffer: NativeHandle::new(buffer),
                layout: SurfaceLayout::uncropped(width, height, PixelFormat::Nv12),
            }),
        })
    }

    fn memory_bytes(&self) -> u64 {
        self.0.memory_bytes()
    }
}

/// A small picture that is to be copied into memory.
struct Small {
    buffer: CoreVideoBuffer,
    size: (u32, u32),
    timestamp: i64,
    tag: i64,
}

/// Reads pictures in CoreVideo buffers back into memory, small. See the
/// [module documentation](self).
pub struct VideoToolboxPreview {
    transfer: Transfer,
    waiting: VecDeque<Small>,
}

impl VideoToolboxPreview {
    /// Makes one.
    ///
    /// # Errors
    ///
    /// Why the system gave no session.
    pub fn new() -> Result<Self, PreviewError> {
        let transfer = Transfer::new().map_err(|(operation, status)| PreviewError::Platform {
            operation,
            code: status.into(),
        })?;
        Ok(Self {
            transfer,
            waiting: VecDeque::with_capacity(PREVIEW_READBACK_SLOTS),
        })
    }

    /// Makes them for the preview of a share.
    #[must_use]
    pub fn factory() -> PreviewReaderFactory {
        PreviewReaderFactory::new(|| Ok(Box::new(Self::new()?)))
    }
}

impl core::fmt::Debug for VideoToolboxPreview {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("VideoToolboxPreview")
            .field("waiting", &self.waiting.len())
            .finish_non_exhaustive()
    }
}

impl PreviewReader for VideoToolboxPreview {
    fn submit(
        &mut self,
        frame: &GpuFrame,
        size: (u32, u32),
        tag: i64,
    ) -> Result<bool, PreviewError> {
        if self.waiting.len() >= PREVIEW_READBACK_SLOTS {
            return Ok(false);
        }
        let buffer = self
            .transfer
            .write(frame, size)
            .map_err(|failed| match failed {
                Failed::NotOurs => PreviewError::UnsupportedSurface(frame.surface.kind()),
                Failed::Call(operation, status) => PreviewError::Platform {
                    operation,
                    code: status.into(),
                },
            })?;
        self.waiting.push_back(Small {
            buffer,
            size,
            timestamp: frame.timestamp,
            tag,
        });
        Ok(true)
    }

    fn collect(&mut self, pool: &Nv12Pool) -> Result<Collected, PreviewError> {
        let Some(small) = self.waiting.pop_front() else {
            return Ok(Collected::Idle);
        };
        let (width, height) = small.size;
        match small.buffer.to_nv12(pool, width, height) {
            Ok(planes) => Ok(Collected::Picture {
                frame: GpuFrame {
                    timestamp: small.timestamp,
                    width,
                    height,
                    surface: Surface::Nv12(planes),
                },
                tag: small.tag,
            }),
            Err(parties_encdec::FrameError::PoolExhausted) => Ok(Collected::Exhausted),
            Err(error) => Err(PreviewError::Frame(error)),
        }
    }

    fn memory_bytes(&self) -> u64 {
        self.transfer.memory_bytes()
    }
}

#[cfg(test)]
mod tests {
    use objc2_core_video::{
        CVPixelBufferGetBaseAddressOfPlane, CVPixelBufferGetBytesPerRowOfPlane,
        CVPixelBufferLockBaseAddress, CVPixelBufferLockFlags, CVPixelBufferUnlockBaseAddress,
    };

    use super::*;

    const WIDTH: usize = 1920;
    const HEIGHT: usize = 1080;

    /// Columns that are dark and bright by turns in the left half, grey in
    /// the right one, with one colour above and another below.
    fn pattern() -> GpuFrame {
        let buffer = buffer((WIDTH as u32, HEIGHT as u32)).expect("a buffer");
        // SAFETY: the buffer is new and held by nobody else; while it is
        // locked each plane holds rows of its stride, `HEIGHT` of them and
        // half as many, and at least `WIDTH` bytes of each are its own.
        #[allow(unsafe_code)]
        unsafe {
            let flags = CVPixelBufferLockFlags(0);
            assert_eq!(CVPixelBufferLockBaseAddress(&buffer, flags), 0);
            for (plane, rows) in [(0, HEIGHT), (1, HEIGHT / 2)] {
                let start = CVPixelBufferGetBaseAddressOfPlane(&buffer, plane).cast::<u8>();
                let stride = CVPixelBufferGetBytesPerRowOfPlane(&buffer, plane);
                for row in 0..rows {
                    let line = core::slice::from_raw_parts_mut(start.add(row * stride), WIDTH);
                    for (column, sample) in line.iter_mut().enumerate() {
                        *sample = match (plane, column < WIDTH / 2, row < rows / 2) {
                            (0, true, _) if column % 2 == 0 => 40,
                            (0, true, _) => 200,
                            (0, false, _) => 180,
                            (_, _, true) => 90,
                            _ => 160,
                        };
                    }
                }
            }
            CVPixelBufferUnlockBaseAddress(&buffer, flags);
        }
        picture(buffer, (WIDTH as u32, HEIGHT as u32))
    }

    fn picture(buffer: CFRetained<CVPixelBuffer>, visible: (u32, u32)) -> GpuFrame {
        GpuFrame {
            timestamp: 77,
            width: visible.0,
            height: visible.1,
            surface: Surface::PixelBuffer(PixelBuffer {
                buffer: NativeHandle::new(CoreVideoBuffer::new(buffer)),
                layout: SurfaceLayout::uncropped(visible.0, visible.1, PixelFormat::Nv12),
            }),
        }
    }

    /// Whether `planes` are the pattern at `size`, its columns averaged.
    fn is_the_pattern(planes: &parties_encdec::Nv12Frame, size: (u32, u32)) {
        assert_eq!((planes.width(), planes.height()), size);
        let (width, height) = (size.0 as usize, size.1 as usize);
        let stride = planes.stride();
        let near = |sample: u8, wanted: u8, what: &str| {
            assert!(
                sample.abs_diff(wanted) <= 6,
                "{what}: {sample}, not {wanted}"
            );
        };
        for column in (8..width / 2 - 8).step_by(7) {
            near(planes.y()[height / 3 * stride + column], 120, "the columns");
        }
        near(
            planes.y()[height / 3 * stride + width * 3 / 4],
            180,
            "the grey",
        );
        near(planes.uv()[height / 8 * stride + width / 2], 90, "above");
        near(
            planes.uv()[height * 3 / 8 * stride + width / 2],
            160,
            "below",
        );
    }

    #[test]
    fn a_smaller_picture_averages_what_it_covers() {
        let frame = pattern();
        let mut scaler = VideoToolboxScaler::new().expect("a scaler");
        assert_eq!(scaler.memory_bytes(), 0);
        for size in [(960, 540), (640, 360)] {
            let small = scaler.scale(&frame, size.0, size.1).expect("a picture");
            assert_eq!(
                (small.width, small.height, small.timestamp),
                (size.0, size.1, 77)
            );
            assert!(crate::scale::fits(&small, size.0, size.1));
            let held = held(&small).unwrap_or_else(|_| panic!("a buffer of ours"));
            let planes = held
                .to_nv12(&Nv12Pool::new(1), size.0, size.1)
                .expect("its planes");
            is_the_pattern(&planes, size);
        }
        // One buffer so far, of the last size.
        assert_eq!(scaler.memory_bytes(), 640 * 360 * 3 / 2);
    }

    #[test]
    fn other_colours_are_written_anew_in_bt709() {
        use objc2_core_video::{
            CVAttachmentMode, kCVImageBufferYCbCrMatrix_ITU_R_601_4, kCVImageBufferYCbCrMatrixKey,
        };

        let frame = pattern();
        let source = held(&frame).unwrap_or_else(|_| panic!("a buffer of ours"));
        // SAFETY: a live buffer, and constants that belong together.
        #[allow(unsafe_code)]
        unsafe {
            source.retained().set_attachment(
                kCVImageBufferYCbCrMatrixKey,
                kCVImageBufferYCbCrMatrix_ITU_R_601_4,
                CVAttachmentMode::ShouldPropagate,
            );
        }
        assert!(!source.is_bt709());
        let size = (WIDTH as u32, HEIGHT as u32);
        let converted = Converter::new()
            .and_then(|mut converter| converter.convert(source, size))
            .expect("a picture");
        assert!(converted.is_bt709());
        let read = |buffer: &CoreVideoBuffer| {
            let planes = buffer
                .to_nv12(&Nv12Pool::new(1), size.0, size.1)
                .expect("its planes");
            let row = HEIGHT / 4;
            let luma = planes.y()[row * planes.stride() + WIDTH * 3 / 4];
            let chroma = &planes.uv()[row / 2 * planes.stride() + WIDTH * 3 / 4..][..2];
            [luma, chroma[0], chroma[1]].map(f64::from)
        };
        // The same red, green and blue, whichever way they are written.
        let rgb = |[y, u, v]: [f64; 3], (kr, kb): (f64, f64)| {
            let (y, u, v) = ((y - 16.0) / 219.0, (u - 128.0) / 224.0, (v - 128.0) / 224.0);
            let (r, b) = (y + 2.0 * (1.0 - kr) * v, y + 2.0 * (1.0 - kb) * u);
            [r, (y - kr * r - kb * b) / (1.0 - kr - kb), b]
        };
        let (before, after) = (read(source), read(&converted));
        assert_ne!(before, after);
        for (one, other) in rgb(before, (0.299, 0.114))
            .into_iter()
            .zip(rgb(after, (0.2126, 0.0722)))
        {
            assert!((one - other).abs() < 0.02, "{before:?} {after:?}");
        }
    }

    #[test]
    fn a_picture_that_is_held_is_not_written_again_at_once() {
        let frame = pattern();
        let mut scaler = VideoToolboxScaler::new().expect("a scaler");
        let mut seen: Vec<*mut core::ffi::c_void> = Vec::new();
        for _ in 0..crate::scale::SCALE_POOL_TARGETS {
            let small = scaler.scale(&frame, 640, 360).expect("a picture");
            let at = held(&small).unwrap_or_else(|_| panic!("a buffer")).as_ptr();
            assert!(!seen.contains(&at));
            seen.push(at);
        }
    }

    #[test]
    fn what_is_not_the_whole_of_a_buffer_is_refused() {
        let mut scaler = VideoToolboxScaler::new().expect("a scaler");
        let buffer = buffer((640, 368)).expect("a buffer");
        let cropped = picture(buffer, (640, 360));
        assert!(matches!(
            scaler.scale(&cropped, 320, 180),
            Err(ScaleError::UnsupportedSurface(_))
        ));
        let mut foreign = pattern();
        if let Surface::PixelBuffer(picture) = &mut foreign.surface {
            picture.buffer = NativeHandle::new(7_u8);
        }
        assert!(matches!(
            scaler.scale(&foreign, 320, 180),
            Err(ScaleError::UnsupportedSurface(_))
        ));
    }

    #[test]
    fn the_preview_comes_back_in_the_order_it_was_asked_for() {
        let frame = pattern();
        let mut reader = VideoToolboxPreview::new().expect("a reader");
        let pool = Nv12Pool::new(1);
        assert!(matches!(reader.collect(&pool), Ok(Collected::Idle)));
        for tag in 0..PREVIEW_READBACK_SLOTS as i64 {
            assert_eq!(reader.submit(&frame, (1280, 720), tag), Ok(true));
        }
        assert_eq!(reader.submit(&frame, (1280, 720), 9), Ok(false));
        for tag in 0..2 {
            let Ok(Collected::Picture { frame, tag: given }) = reader.collect(&pool) else {
                panic!("a picture is ready");
            };
            assert_eq!((given, frame.timestamp), (tag, 77));
            let Surface::Nv12(planes) = &frame.surface else {
                panic!("in memory");
            };
            is_the_pattern(planes, (1280, 720));
            // The only buffer is out.
            if tag == 1 {
                assert!(matches!(reader.collect(&pool), Ok(Collected::Exhausted)));
            }
        }
    }
}
