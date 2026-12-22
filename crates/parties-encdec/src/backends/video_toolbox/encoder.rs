//! The hardware encoder of a Mac or an iPhone: H.264 and H.265. Port of
//! `encdec/src/apple/video_encoder_macos.mm`.
//!
//! | `VideoEncoderMac` | Here |
//! |---|---|
//! | A picture in, a callback out | [`encode`](VideoEncoder::encode) waits for the callback and returns what it was given: the session holds nothing back (no reordering, no frame delay) |
//! | Tries AV1, then H.265 | One codec an encoder; the selection tries the next. No Mac encodes AV1 |
//! | Hardware when there is some | Hardware only: the system's software encoder is not taken, OpenH264 is the one of this crate |
//! | 32-bit BGRA from the capture | The capture gives NV12, which needs no conversion; pictures in memory are copied into buffers of the session |
//! | Presentation times of the host clock | Times of this process's monotonic clock, for the same reason: the rate control counts real seconds |
//! | The average rate and two hard limits (`DataRateLimits`) | The average rate alone, keyframes at a quarter of it, and a [`RateGuard`] |
//!
//! # The bitrate
//!
//! Measured on an Apple M5 with macOS 26 (2026-12-22), four seconds of
//! 1080 lines at 60 frames and 12 Mbit/s, a moving game-like picture and a
//! page of text that scrolls:
//!
//! | | H.264 game | H.265 game | H.264 page | H.265 page |
//! |---|---|---|---|---|
//! | With the two limits of 1.x | 0.66 of the rate, 36.3 dB | 0.47, 37.5 dB | 0.45, 37.5 dB | 0.30, 37.8 dB |
//! | The average rate alone | 0.97, 39.4 dB | 1.07, 40.7 dB | 0.45, 46.4 dB | 0.41, 45.6 dB |
//!
//! The limits did not bound a frame either: the largest took 15 frame
//! intervals of the rate and the first of the page 20. So they are gone.
//! What makes a keyframe smaller is a lower average while it is encoded: a
//! quarter of the rate takes a quarter to a half off most of them, and the
//! frames after it make up for the loss.
//!
//! # The time
//!
//! A frame takes longer when the session is said to be real-time: the system
//! then saves power and is done just in time, with the same pictures. On the
//! same machine, a frame of 1440 lines at 60 frames a second:
//!
//! | | H.264 | H.265 |
//! |---|---|---|
//! | Real-time, as in 1.x | 11.0 ms | 11.7 ms |
//! | Not | 7.5 ms | 7.6 ms |
//!
//! Every core busy changed nothing in that. 2160 lines at 60 frames take
//! 15 ms, which is all there is, so above 1440 lines speed goes before
//! quality: 9 ms with H.265. H.264 stays at 15 ms.
//!
//! # Frames that are left out
//!
//! A frame may be left out, by the system when it does not keep up and by
//! the guard. That is no error: there is no access unit, and a keyframe that
//! was asked for with it stays owed.

use core::ffi::c_void;
use core::ptr::{self, NonNull};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Instant;

use objc2_core_foundation::{CFBoolean, CFDictionary, CFNumber, CFRetained, CFString, CFType};
use objc2_core_media::{
    CMFormatDescription, CMSampleBuffer, CMTime, CMVideoCodecType,
    CMVideoFormatDescriptionGetH264ParameterSetAtIndex,
    CMVideoFormatDescriptionGetHEVCParameterSetAtIndex, kCMSampleAttachmentKey_NotSync,
    kCMTimeInvalid, kCMVideoCodecType_H264, kCMVideoCodecType_HEVC,
};
use objc2_core_video::{
    CVPixelBuffer, CVPixelBufferGetBaseAddressOfPlane, CVPixelBufferGetBytesPerRowOfPlane,
    CVPixelBufferGetHeightOfPlane, CVPixelBufferGetPlaneCount, CVPixelBufferLockBaseAddress,
    CVPixelBufferLockFlags, CVPixelBufferPool, CVPixelBufferUnlockBaseAddress,
    kCVImageBufferColorPrimaries_ITU_R_709_2, kCVImageBufferTransferFunction_ITU_R_709_2,
    kCVImageBufferYCbCrMatrix_ITU_R_709_2, kCVPixelBufferIOSurfacePropertiesKey,
    kCVPixelBufferPixelFormatTypeKey, kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange,
};
use objc2_video_toolbox::{
    VTCompressionSession, VTEncodeInfoFlags, VTSession, VTSessionSetProperty,
    kVTCompressionPropertyKey_AllowFrameReordering, kVTCompressionPropertyKey_AverageBitRate,
    kVTCompressionPropertyKey_ColorPrimaries, kVTCompressionPropertyKey_ExpectedFrameRate,
    kVTCompressionPropertyKey_H264EntropyMode, kVTCompressionPropertyKey_MaxFrameDelayCount,
    kVTCompressionPropertyKey_MaxKeyFrameInterval,
    kVTCompressionPropertyKey_PrioritizeEncodingSpeedOverQuality,
    kVTCompressionPropertyKey_ProfileLevel, kVTCompressionPropertyKey_RealTime,
    kVTCompressionPropertyKey_TransferFunction, kVTCompressionPropertyKey_YCbCrMatrix,
    kVTEncodeFrameOptionKey_ForceKeyFrame, kVTH264EntropyMode_CABAC, kVTInvalidSessionErr,
    kVTProfileLevel_H264_High_AutoLevel, kVTProfileLevel_HEVC_Main_AutoLevel,
    kVTVideoEncoderMalfunctionErr,
    kVTVideoEncoderSpecification_RequireHardwareAcceleratedVideoEncoder,
};

use super::RateGuard;
use super::decoder::CoreVideoBuffer;
use crate::bitstream::annexb::{append_annexb_nal, length_prefixed_to_annexb};
use crate::codec::{Backend, Codec, CodecSet};
use crate::config::{EncoderConfig, keyframe_interval_frames};
use crate::encoder::{EncoderInfo, VideoEncoder};
use crate::error::{BackendFailure, CreateError, EncodeError};
use crate::frame::{EncodedFrame, GpuFrame, Surface};
use crate::registry::EncoderFactory;

const BACKEND: Backend = Backend::VideoToolbox;

/// The units of a second in the presentation times.
const TIMESCALE: i32 = 1_000_000;

/// The most pixels a second that are encoded with quality before speed:
/// 1440 lines at 60 frames.
const MOST_PIXELS_AT_LEISURE: u64 = 2560 * 1440 * 60;

/// A keyframe is encoded at the bitrate divided by this.
const KEYFRAME_RATE_DIVISOR: u32 = 4;

/// The most parameter sets that are read from a description: an H.265
/// stream has three.
const MAX_PARAMETER_SETS: usize = 16;

/// A call that failed, with the `OSStatus` it returned.
const fn failure(operation: &'static str, status: i32) -> BackendFailure {
    BackendFailure {
        backend: BACKEND,
        operation,
        code: status as i64,
    }
}

/// The same as an error of [`VideoEncoder::encode`]: a session the system
/// took away (the machine slept, the encoder crashed) is a lost device.
const fn lost_or(operation: &'static str, status: i32) -> EncodeError {
    if status == kVTInvalidSessionErr || status == kVTVideoEncoderMalfunctionErr {
        EncodeError::DeviceLost { backend: BACKEND }
    } else {
        EncodeError::Backend(failure(operation, status))
    }
}

/// What the callback was given for the frame that is being encoded: the
/// access unit, or none for a frame the system dropped, or a status.
type Answer = Mutex<Option<Result<Option<CFRetained<CMSampleBuffer>>, i32>>>;

/// The callback of the sessions: `context` is the [`Answer`] of the
/// session, which [`Session`] keeps alive for longer than the session.
#[allow(unsafe_code)]
unsafe extern "C-unwind" fn encoded(
    context: *mut c_void,
    _frame: *mut c_void,
    status: i32,
    _info: VTEncodeInfoFlags,
    sample: *mut CMSampleBuffer,
) {
    let unit = NonNull::new(sample).map(|sample| {
        // SAFETY: the system hands a live sample to the callback, which must
        // retain what it keeps.
        unsafe { CFRetained::retain(sample) }
    });
    // SAFETY: the pointer `Session::new` gave, to a value that lives until
    // the session is invalidated.
    let answer = unsafe { &*context.cast::<Answer>() };
    *answer.lock().unwrap_or_else(PoisonError::into_inner) =
        Some(if status == 0 { Ok(unit) } else { Err(status) });
}

/// A property of a session and what it is set to.
type Property<'a> = (&'a CFString, &'a CFType);

/// A compression session.
struct Session {
    session: CFRetained<VTCompressionSession>,
    /// Where the callback leaves what it was given.
    answer: Arc<Answer>,
}

impl Drop for Session {
    fn drop(&mut self) {
        // SAFETY: a live session, not used after this. Every frame was
        // waited for, so the callback does not run again and `answer` may
        // go.
        #[allow(unsafe_code)]
        unsafe {
            self.session.invalidate();
        }
    }
}

impl Session {
    fn new(width: i32, height: i32, codec: Codec) -> Result<Self, CreateError> {
        let codec_type: CMVideoCodecType = match codec {
            Codec::H264 => kCMVideoCodecType_H264,
            Codec::H265 => kCMVideoCodecType_HEVC,
            Codec::Av1 => {
                return Err(CreateError::UnsupportedCodec {
                    backend: BACKEND,
                    codec,
                });
            }
        };
        let answer: Arc<Answer> = Arc::default();
        // SAFETY: a constant of VideoToolbox.
        #[allow(unsafe_code)]
        let hardware: &CFString =
            unsafe { kVTVideoEncoderSpecification_RequireHardwareAcceleratedVideoEncoder };
        let yes: &CFType = CFBoolean::new(true);
        let specification = CFDictionary::<CFString, CFType>::from_slices(&[hardware], &[yes]);
        let nv12 = CFNumber::new_i32(kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange.cast_signed());
        let surface = CFDictionary::<CFString, CFType>::from_slices(&[], &[]);
        // SAFETY: constants of CoreVideo.
        #[allow(unsafe_code)]
        let keys: [&CFString; 2] = unsafe {
            [
                kCVPixelBufferPixelFormatTypeKey,
                kCVPixelBufferIOSurfacePropertiesKey,
            ]
        };
        let values: [&CFType; 2] = [&nv12, surface.as_opaque()];
        let pictures = CFDictionary::<CFString, CFType>::from_slices(&keys, &values);
        let mut session: *mut VTCompressionSession = ptr::null_mut();
        // SAFETY: the dictionaries are live and hold what their keys ask
        // for, the callback has the type that is asked for, and its context
        // outlives the session (`Drop`).
        #[allow(unsafe_code)]
        let status = unsafe {
            VTCompressionSession::create(
                None,
                width,
                height,
                codec_type,
                Some(specification.as_opaque()),
                Some(pictures.as_opaque()),
                None,
                Some(encoded),
                Arc::as_ptr(&answer).cast_mut().cast(),
                NonNull::from(&mut session),
            )
        };
        let session = NonNull::new(session)
            .filter(|_| status == 0)
            .ok_or_else(|| failure("VTCompressionSessionCreate", status))?;
        Ok(Self {
            // SAFETY: the call succeeded and gave a reference of the
            // caller's.
            #[allow(unsafe_code)]
            session: unsafe { CFRetained::from_raw(session) },
            answer,
        })
    }

    /// Sets a property. `value` is of the kind that `key` takes.
    fn set(&self, key: &CFString, value: &CFType) -> Result<(), i32> {
        let session: &VTSession = &self.session;
        // SAFETY: a compression session is a `VTSession`; every caller below
        // gives the value the documentation of its key asks for.
        #[allow(unsafe_code)]
        match unsafe { VTSessionSetProperty(session, key, Some(value)) } {
            0 => Ok(()),
            status => Err(status),
        }
    }

    /// What does not change while a stream runs.
    fn set_up(&self, codec: Codec, fps: u32, fast: bool) -> Result<(), CreateError> {
        let number = |value: u32| CFNumber::new_i32(i32::try_from(value).unwrap_or(i32::MAX));
        let (rate, interval, delay) = (
            number(fps),
            number(keyframe_interval_frames(fps)),
            number(0),
        );
        let (yes, no): (&CFType, &CFType) = (CFBoolean::new(true), CFBoolean::new(false));
        // SAFETY: constants of VideoToolbox and CoreVideo.
        #[allow(unsafe_code)]
        let (needed, wanted): ([Property<'_>; 3], [Property<'_>; 6]) = unsafe {
            (
                [
                    // Pictures leave in the order they came: a viewer never
                    // waits for a later one.
                    (kVTCompressionPropertyKey_AllowFrameReordering, no),
                    (
                        kVTCompressionPropertyKey_ProfileLevel,
                        match codec {
                            Codec::H265 => kVTProfileLevel_HEVC_Main_AutoLevel,
                            _ => kVTProfileLevel_H264_High_AutoLevel,
                        },
                    ),
                    (kVTCompressionPropertyKey_RealTime, no),
                ],
                [
                    (kVTCompressionPropertyKey_ExpectedFrameRate, &*rate),
                    // The safety interval. Who joins or lost a frame asks
                    // for a keyframe.
                    (kVTCompressionPropertyKey_MaxKeyFrameInterval, &*interval),
                    // One in, one out.
                    (kVTCompressionPropertyKey_MaxFrameDelayCount, &*delay),
                    // Said in the stream, for a viewer that reads it.
                    (
                        kVTCompressionPropertyKey_ColorPrimaries,
                        kCVImageBufferColorPrimaries_ITU_R_709_2,
                    ),
                    (
                        kVTCompressionPropertyKey_TransferFunction,
                        kCVImageBufferTransferFunction_ITU_R_709_2,
                    ),
                    (
                        kVTCompressionPropertyKey_YCbCrMatrix,
                        kCVImageBufferYCbCrMatrix_ITU_R_709_2,
                    ),
                ],
            )
        };
        for (key, value) in needed {
            self.set(key, value)
                .map_err(|status| failure("VTSessionSetProperty", status))?;
        }
        for (key, value) in wanted {
            // An encoder without one of them still makes the same stream,
            // or nearly: the C++ asked for nothing back either.
            let _ = self.set(key, value);
        }
        if fast {
            // SAFETY: a constant of VideoToolbox.
            #[allow(unsafe_code)]
            let key = unsafe { kVTCompressionPropertyKey_PrioritizeEncodingSpeedOverQuality };
            let _ = self.set(key, yes);
        }
        if codec == Codec::H264 {
            // About a tenth better than CAVLC at the same rate.
            // SAFETY: constants of VideoToolbox.
            #[allow(unsafe_code)]
            let (key, value) = unsafe {
                (
                    kVTCompressionPropertyKey_H264EntropyMode,
                    kVTH264EntropyMode_CABAC,
                )
            };
            let _ = self.set(key, value);
        }
        Ok(())
    }

    /// Sets the average rate.
    fn set_rate(&self, bitrate: u32) -> Result<(), i32> {
        // SAFETY: a constant of VideoToolbox.
        #[allow(unsafe_code)]
        let key: &CFString = unsafe { kVTCompressionPropertyKey_AverageBitRate };
        self.set(
            key,
            &CFNumber::new_i32(i32::try_from(bitrate).unwrap_or(i32::MAX)),
        )
    }

    /// Encodes `picture` and waits for its access unit.
    fn encode(
        &self,
        picture: &CVPixelBuffer,
        at: CMTime,
        length: CMTime,
        keyframe: bool,
    ) -> Result<Option<CFRetained<CMSampleBuffer>>, EncodeError> {
        self.answer().take();
        let options = keyframe.then(|| {
            // SAFETY: a constant of VideoToolbox.
            #[allow(unsafe_code)]
            let key: &CFString = unsafe { kVTEncodeFrameOptionKey_ForceKeyFrame };
            let yes: &CFType = CFBoolean::new(true);
            CFDictionary::<CFString, CFType>::from_slices(&[key], &[yes])
        });
        // SAFETY: a live session and picture, options of the kind the key
        // takes, and nothing returned through pointers.
        #[allow(unsafe_code)]
        let status = unsafe {
            self.session.encode_frame(
                picture,
                at,
                length,
                options.as_ref().map(|options| options.as_opaque()),
                ptr::null_mut(),
                ptr::null_mut(),
            )
        };
        if status != 0 {
            return Err(lost_or("VTCompressionSessionEncodeFrame", status));
        }
        // SAFETY: a live session; a time that is none means every frame.
        #[allow(unsafe_code)]
        let status = unsafe { self.session.complete_frames(kCMTimeInvalid) };
        if status != 0 {
            return Err(lost_or("VTCompressionSessionCompleteFrames", status));
        }
        match self.answer().take() {
            Some(Ok(unit)) => Ok(unit),
            Some(Err(status)) => Err(lost_or("an encoded frame", status)),
            None => Ok(None),
        }
    }

    fn answer(
        &self,
    ) -> std::sync::MutexGuard<'_, Option<Result<Option<CFRetained<CMSampleBuffer>>, i32>>> {
        self.answer.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// A buffer of the session's own, for a picture that is in memory.
    fn buffer(&self) -> Result<CFRetained<CVPixelBuffer>, BackendFailure> {
        // SAFETY: a live session.
        #[allow(unsafe_code)]
        let pool = unsafe { self.session.pixel_buffer_pool() }
            .ok_or_else(|| failure("VTCompressionSessionGetPixelBufferPool", -1))?;
        let mut buffer: *mut CVPixelBuffer = ptr::null_mut();
        // SAFETY: a live pool and a valid place for the buffer.
        #[allow(unsafe_code)]
        let status = unsafe {
            CVPixelBufferPool::create_pixel_buffer(None, &pool, NonNull::from(&mut buffer))
        };
        let buffer = NonNull::new(buffer)
            .filter(|_| status == 0)
            .ok_or_else(|| failure("CVPixelBufferPoolCreatePixelBuffer", status))?;
        // SAFETY: the call succeeded and gave a reference of the caller's.
        #[allow(unsafe_code)]
        Ok(unsafe { CFRetained::from_raw(buffer) })
    }
}

/// Writes the rows of an NV12 `buffer`: `luma` and `chroma` are given the
/// number of a row and the row. A buffer that is none stays as it is.
fn write_rows(
    buffer: &CVPixelBuffer,
    mut luma: impl FnMut(usize, &mut [u8]),
    mut chroma: impl FnMut(usize, &mut [u8]),
) -> Result<(), BackendFailure> {
    /// Holds the pixels in memory while they are written.
    struct Held<'a>(&'a CVPixelBuffer);
    impl Drop for Held<'_> {
        fn drop(&mut self) {
            // SAFETY: paired with the lock below, with the same flags.
            #[allow(unsafe_code)]
            unsafe {
                CVPixelBufferUnlockBaseAddress(self.0, CVPixelBufferLockFlags::empty());
            }
        }
    }

    // SAFETY: a live buffer; `Held` unlocks it.
    #[allow(unsafe_code)]
    let status = unsafe { CVPixelBufferLockBaseAddress(buffer, CVPixelBufferLockFlags::empty()) };
    if status != 0 {
        return Err(failure("CVPixelBufferLockBaseAddress", status));
    }
    let _held = Held(buffer);
    if CVPixelBufferGetPlaneCount(buffer) != 2 {
        return Err(failure("a buffer of two planes", -1));
    }
    for index in 0..2 {
        let stride = CVPixelBufferGetBytesPerRowOfPlane(buffer, index);
        let rows = CVPixelBufferGetHeightOfPlane(buffer, index);
        let start = CVPixelBufferGetBaseAddressOfPlane(buffer, index).cast::<u8>();
        if start.is_null() || stride == 0 {
            return Err(failure("CVPixelBufferGetBaseAddressOfPlane", -1));
        }
        // SAFETY: while the buffer is locked a plane holds its rows of
        // `stride` writable bytes at its base address. The buffer came from
        // the pool a moment ago and nobody else has it; the slices of the
        // two planes do not live at the same time.
        #[allow(unsafe_code)]
        let bytes = unsafe { core::slice::from_raw_parts_mut(start, stride * rows) };
        for (number, row) in bytes.chunks_exact_mut(stride).enumerate() {
            if index == 0 {
                luma(number, row);
            } else {
                chroma(number, row);
            }
        }
    }
    Ok(())
}

/// Copies `from` into the start of `to` and goes on with its last `unit`
/// bytes up to `length`: the edge of a picture with an odd side.
fn copy_row(from: &[u8], to: &mut [u8], unit: usize, length: usize) {
    let length = length.min(to.len());
    let copied = from.len().min(length);
    to[..copied].copy_from_slice(&from[..copied]);
    for at in copied..length {
        to[at] = if at < unit { 0 } else { to[at - unit] };
    }
}

/// A VideoToolbox encoder of H.264 or H.265. See the
/// [module documentation](self).
pub struct VideoToolboxEncoder {
    session: Session,
    codec: Codec,
    width: u32,
    height: u32,
    fps: u32,
    /// The bitrate in bits per second.
    bitrate: u32,
    guard: RateGuard,
    /// The start of the presentation times.
    started: Instant,
    /// The last presentation time: the next one is later.
    last: i64,
    /// A keyframe was asked for and has not come out yet.
    keyframe_owed: bool,
    /// The access unit as the system lays it out, reused.
    sample: Vec<u8>,
}

// SAFETY: the session is a CoreFoundation object, which any thread may use
// and release; an encoder is used by one thread at a time (`&mut self`), and
// what the callback writes is behind a mutex.
#[allow(unsafe_code)]
unsafe impl Send for VideoToolboxEncoder {}

impl VideoToolboxEncoder {
    /// An encoder of `codec` for `config`, which is normalized
    /// ([`EncoderConfig::normalized`]).
    ///
    /// # Errors
    ///
    /// [`CreateError::UnsupportedCodec`] for AV1; [`CreateError::Backend`]
    /// when the machine has no hardware encoder for the codec and the size.
    pub fn new(config: &EncoderConfig, codec: Codec) -> Result<Self, CreateError> {
        let side = |length: u32| {
            i32::try_from(length).map_err(|_| CreateError::UnsupportedSize {
                backend: BACKEND,
                width: config.width,
                height: config.height,
            })
        };
        let session = Session::new(side(config.width)?, side(config.height)?, codec)?;
        let pixels = u64::from(config.width) * u64::from(config.height) * u64::from(config.fps);
        session.set_up(codec, config.fps, pixels > MOST_PIXELS_AT_LEISURE)?;
        session
            .set_rate(config.bitrate)
            .map_err(|status| failure("the bitrate of a session", status))?;
        // SAFETY: a live session.
        #[allow(unsafe_code)]
        let status = unsafe { session.session.prepare_to_encode_frames() };
        if status != 0 {
            return Err(failure("VTCompressionSessionPrepareToEncodeFrames", status).into());
        }
        Ok(Self {
            session,
            codec,
            width: config.width,
            height: config.height,
            fps: config.fps,
            bitrate: config.bitrate,
            guard: RateGuard::new(config.bitrate),
            started: Instant::now(),
            last: -1,
            keyframe_owed: true,
            sample: Vec::new(),
        })
    }

    /// `frame` in a buffer the system encodes.
    fn picture(&self, frame: &GpuFrame) -> Result<CFRetained<CVPixelBuffer>, EncodeError> {
        // An odd side was rounded up when the encoder was made.
        if (
            frame.width.next_multiple_of(2),
            frame.height.next_multiple_of(2),
        ) != (self.width, self.height)
        {
            return Err(EncodeError::FrameSize {
                backend: BACKEND,
                expected_width: self.width,
                expected_height: self.height,
                width: frame.width,
                height: frame.height,
            });
        }
        let unsupported = || EncodeError::UnsupportedSurface {
            backend: BACKEND,
            kind: frame.surface.kind(),
        };
        let length = self.width as usize;
        let (width, height) = (frame.width as usize, frame.height as usize);
        let (half_width, half_height) = (width.div_ceil(2), height.div_ceil(2));
        match &frame.surface {
            Surface::PixelBuffer(buffer) => {
                let held = buffer
                    .buffer
                    .downcast_ref::<CoreVideoBuffer>()
                    .ok_or_else(unsupported)?;
                // The system would stretch a buffer of another size, its
                // edge that nobody should see included.
                let (width, height) = held.size();
                if (width, height) != (self.width, self.height) {
                    return Err(EncodeError::FrameSize {
                        backend: BACKEND,
                        expected_width: self.width,
                        expected_height: self.height,
                        width,
                        height,
                    });
                }
                Ok(held.retained())
            }
            Surface::I420(planes) => {
                let buffer = self.session.buffer()?;
                write_rows(
                    &buffer,
                    |number, row| {
                        let at = number.min(height - 1) * width;
                        copy_row(&planes.y()[at..at + width], row, 1, length);
                    },
                    |number, row| {
                        let at = number.min(half_height - 1) * half_width;
                        let (u, v) = (&planes.u()[at..], &planes.v()[at..]);
                        for (pair, (u, v)) in row
                            .chunks_exact_mut(2)
                            .zip(u.iter().zip(v).take(half_width))
                        {
                            pair.copy_from_slice(&[*u, *v]);
                        }
                    },
                )?;
                Ok(buffer)
            }
            Surface::Nv12(planes) => {
                let buffer = self.session.buffer()?;
                let stride = planes.stride();
                write_rows(
                    &buffer,
                    |number, row| {
                        let at = number.min(height - 1) * stride;
                        copy_row(&planes.y()[at..at + width], row, 1, length);
                    },
                    |number, row| {
                        let at = number.min(half_height - 1) * stride;
                        copy_row(&planes.uv()[at..at + stride], row, 2, length);
                    },
                )?;
                Ok(buffer)
            }
            _ => Err(unsupported()),
        }
    }

    /// The access unit in `sample` in Annex B, with its parameter sets in
    /// front when it is a keyframe, and whether it is one.
    fn unit(&mut self, sample: &CMSampleBuffer) -> Result<(Vec<u8>, bool), EncodeError> {
        let keyframe = is_keyframe(sample);
        // SAFETY: a live sample.
        #[allow(unsafe_code)]
        let (block, format) = unsafe { (sample.data_buffer(), sample.format_description()) };
        let block = block.ok_or_else(|| failure("CMSampleBufferGetDataBuffer", -1))?;
        // SAFETY: a live block.
        #[allow(unsafe_code)]
        let length = unsafe { block.data_length() };
        self.sample.clear();
        self.sample.resize(length, 0);
        if let Some(start) = NonNull::new(self.sample.as_mut_ptr()).filter(|_| length > 0) {
            // SAFETY: `start` has room for the `length` bytes of the block.
            #[allow(unsafe_code)]
            let status = unsafe { block.copy_data_bytes(0, length, start.cast()) };
            if status != 0 {
                return Err(failure("CMBlockBufferCopyDataBytes", status).into());
            }
        }
        let mut unit = Vec::with_capacity(length + 256);
        if keyframe {
            let format = format.ok_or_else(|| failure("CMSampleBufferGetFormatDescription", -1))?;
            append_parameter_sets(self.codec, &format, &mut unit);
        }
        length_prefixed_to_annexb(&self.sample, &mut unit);
        Ok((unit, keyframe))
    }
}

/// Whether a sample can be decoded without the ones before it.
fn is_keyframe(sample: &CMSampleBuffer) -> bool {
    // SAFETY: a live sample, whose attachments are an array with one
    // dictionary for each access unit in it: it has one.
    #[allow(unsafe_code)]
    unsafe {
        let Some(attachments) = sample.sample_attachments_array(false) else {
            return true;
        };
        let attachments = attachments.cast_unchecked::<CFDictionary<CFString, CFType>>();
        attachments
            .get(0)
            .and_then(|unit| unit.get(kCMSampleAttachmentKey_NotSync))
            .and_then(|not_sync| not_sync.downcast::<CFBoolean>().ok())
            .is_none_or(|not_sync| !not_sync.as_bool())
    }
}

/// Appends the parameter sets of `format` to `out` in Annex B.
fn append_parameter_sets(codec: Codec, format: &CMFormatDescription, out: &mut Vec<u8>) {
    for index in 0..MAX_PARAMETER_SETS {
        let (mut start, mut length): (*const u8, usize) = (ptr::null(), 0);
        // SAFETY: a live description of the codec that is asked about, and
        // valid places for the pointer and the length.
        #[allow(unsafe_code)]
        let status = unsafe {
            if codec == Codec::H265 {
                CMVideoFormatDescriptionGetHEVCParameterSetAtIndex(
                    format,
                    index,
                    &raw mut start,
                    &raw mut length,
                    ptr::null_mut(),
                    ptr::null_mut(),
                )
            } else {
                CMVideoFormatDescriptionGetH264ParameterSetAtIndex(
                    format,
                    index,
                    &raw mut start,
                    &raw mut length,
                    ptr::null_mut(),
                    ptr::null_mut(),
                )
            }
        };
        if status != 0 || start.is_null() {
            return;
        }
        // SAFETY: the call succeeded: `length` bytes that live as long as
        // the description.
        #[allow(unsafe_code)]
        append_annexb_nal(out, unsafe { core::slice::from_raw_parts(start, length) });
    }
}

impl VideoEncoder for VideoToolboxEncoder {
    fn encode(
        &mut self,
        frame: &GpuFrame,
        force_keyframe: bool,
    ) -> Result<Option<EncodedFrame>, EncodeError> {
        self.keyframe_owed |= force_keyframe;
        // Of the clock, and never the same twice.
        let now = i64::try_from(self.started.elapsed().as_micros()).unwrap_or(i64::MAX - 1);
        self.last = now.max(self.last + 1);
        let admitted = self.guard.admits(self.last);
        let picture = self.picture(frame)?;
        if !admitted {
            return Ok(None);
        }
        // SAFETY: makes a value of two numbers.
        #[allow(unsafe_code)]
        let (at, length) = unsafe {
            (
                CMTime::new(self.last, TIMESCALE),
                CMTime::new(1, i32::try_from(self.fps).unwrap_or(i32::MAX)),
            )
        };
        let keyframe = self.keyframe_owed;
        if keyframe {
            // An encoder that refuses makes a larger one.
            let _ = self.session.set_rate(self.bitrate / KEYFRAME_RATE_DIVISOR);
        }
        let sample = self.session.encode(&picture, at, length, keyframe);
        if keyframe {
            let _ = self.session.set_rate(self.bitrate);
        }
        let Some(sample) = sample? else {
            return Ok(None);
        };
        let (data, keyframe) = self.unit(&sample)?;
        if data.is_empty() {
            return Ok(None);
        }
        self.guard.sent(data.len());
        if keyframe {
            self.keyframe_owed = false;
        }
        Ok(Some(EncodedFrame {
            codec: self.codec,
            keyframe,
            timestamp: frame.timestamp,
            data,
        }))
    }

    fn set_bitrate(&mut self, bits_per_second: u32) {
        // An encoder that refuses keeps its old rate; 0 is none.
        if bits_per_second > 0 && self.session.set_rate(bits_per_second).is_ok() {
            self.bitrate = bits_per_second;
            self.guard.set_bitrate(bits_per_second);
        }
    }

    fn info(&self) -> EncoderInfo {
        EncoderInfo {
            backend: BACKEND,
            codec: self.codec,
            width: self.width,
            height: self.height,
        }
    }
}

impl core::fmt::Debug for VideoToolboxEncoder {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("VideoToolboxEncoder")
            .field("codec", &self.codec)
            .field("width", &self.width)
            .field("height", &self.height)
            .finish_non_exhaustive()
    }
}

/// Makes [`VideoToolboxEncoder`]s.
#[derive(Clone, Copy, Debug, Default)]
pub struct VideoToolboxEncoderFactory;

impl EncoderFactory for VideoToolboxEncoderFactory {
    fn backend(&self) -> Backend {
        BACKEND
    }

    /// H.264 and H.265, which every Mac this client runs on encodes in
    /// hardware, save virtual ones: `create` finds that out.
    fn codecs(&self) -> Option<CodecSet> {
        Some(CodecSet::of(Codec::H264).with(Codec::H265))
    }

    fn create(
        &self,
        config: &EncoderConfig,
        codec: Codec,
    ) -> Result<Box<dyn VideoEncoder>, CreateError> {
        VideoToolboxEncoder::new(config, codec)
            .map(|encoder| Box::new(encoder) as Box<dyn VideoEncoder>)
    }
}
