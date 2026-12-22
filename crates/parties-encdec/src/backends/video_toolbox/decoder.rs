//! The VideoToolbox decoder. Port of `encdec/src/apple/VideoDecoderIOS.mm`.
//!
//! # What differs from the C++ class
//!
//! - **One access unit, one answer.** The C++ decodes asynchronously and
//!   hands pictures to a callback. Here the session is asked for a
//!   synchronous decode: its callback has run when the call returns, so
//!   the picture, or the reason there is none, is the result of
//!   [`decode`](VideoDecoder::decode).
//! - **A stream may change.** The C++ makes its session at the first
//!   keyframe and never again. Here each keyframe is looked at: with other
//!   parameter sets the session is told, or made anew when it cannot go on
//!   with them.
//! - **The size of an AV1 stream is its own.** The C++ describes the
//!   stream by the size the sender announced; here it is read from the
//!   sequence header.
//! - **No software inside.** A Mac without an AV1 decoder does not offer
//!   AV1 here, and the selection goes on to the software decoder.
//!
//! # Where the pictures go
//!
//! VideoToolbox decodes into CoreVideo buffers that Metal draws where they
//! are. With a [`DrawingCard`](crate::DrawingCard) in the configuration the
//! decoder hands out those ([`Surface::PixelBuffer`], a [`CoreVideoBuffer`]
//! inside); the system reuses a buffer once nobody holds it. Without one it
//! copies each into memory, as NV12.

use core::ffi::c_void;
use core::ptr::{self, NonNull};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

use objc2_core_foundation::{
    CFBoolean, CFData, CFDictionary, CFNumber, CFRetained, CFString, CFType,
};
use objc2_core_media::{
    CMBlockBuffer, CMFormatDescription, CMSampleBuffer, CMTime, CMVideoCodecType,
    CMVideoFormatDescriptionCreate, CMVideoFormatDescriptionCreateFromH264ParameterSets,
    CMVideoFormatDescriptionCreateFromHEVCParameterSets, CMVideoFormatDescriptionGetDimensions,
    kCMBlockBufferAssureMemoryNowFlag,
    kCMFormatDescriptionExtension_SampleDescriptionExtensionAtoms, kCMVideoCodecType_AV1,
    kCMVideoCodecType_H264, kCMVideoCodecType_HEVC,
};
use objc2_core_video::{
    CVAttachmentMode, CVImageBuffer, CVPixelBuffer, CVPixelBufferGetBaseAddressOfPlane,
    CVPixelBufferGetBytesPerRowOfPlane, CVPixelBufferGetHeight, CVPixelBufferGetHeightOfPlane,
    CVPixelBufferGetPlaneCount, CVPixelBufferGetWidth, CVPixelBufferLockBaseAddress,
    CVPixelBufferLockFlags, CVPixelBufferUnlockBaseAddress, kCVImageBufferYCbCrMatrix_ITU_R_709_2,
    kCVImageBufferYCbCrMatrixKey, kCVPixelBufferIOSurfacePropertiesKey,
    kCVPixelBufferMetalCompatibilityKey, kCVPixelBufferPixelFormatTypeKey,
    kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange,
};
use objc2_video_toolbox::{
    VTDecodeFrameFlags, VTDecodeInfoFlags, VTDecompressionOutputCallbackRecord,
    VTDecompressionSession, VTIsHardwareDecodeSupported,
};

use crate::bitstream::annexb::{
    NAL_LENGTH_FIELD_BYTES, annexb_to_length_prefixed, append_annexb_nal, parameter_sets,
};
use crate::bitstream::obu::{av1_configuration_record, find_obu, obu_type, sequence_size};
use crate::codec::{Backend, Codec, CodecSet};
use crate::config::DecoderConfig;
use crate::decoder::{DecoderInfo, VideoDecoder};
use crate::error::{BackendFailure, CreateError, DecodeError};
use crate::frame::{
    EncodedFrame, FrameError, GpuFrame, NativeHandle, Nv12Frame, Nv12Pool, PixelBuffer,
    PixelFormat, Surface, SurfaceLayout,
};
use crate::limits::{MAX_ENCODED_FRAME_BYTES, NV12_POOL_BUFFERS};
use crate::registry::DecoderFactory;

const BACKEND: Backend = Backend::VideoToolbox;

/// A call that failed, with the `OSStatus` it returned.
const fn failure(operation: &'static str, status: i32) -> BackendFailure {
    BackendFailure {
        backend: BACKEND,
        operation,
        code: status as i64,
    }
}

/// The access unit cannot be decoded, for a reason that has no status.
const fn refused(reason: &'static str) -> DecodeError {
    DecodeError::Corrupt(failure(reason, -1))
}

/// A picture in a CoreVideo pixel buffer: what a [`PixelBuffer`] of an Apple
/// system holds in its handle, whether the decoder made it or a capture. It
/// keeps the buffer from being written again for as long as it lives.
pub struct CoreVideoBuffer(CFRetained<CVPixelBuffer>);

// SAFETY: CoreVideo objects are counted atomically and may be used from any
// thread. Nothing writes the pixels of a picture while somebody holds it
// (`CoreVideoBuffer::new`), and nothing here writes them at all.
#[allow(unsafe_code)]
unsafe impl Send for CoreVideoBuffer {}
// SAFETY: as above.
#[allow(unsafe_code)]
unsafe impl Sync for CoreVideoBuffer {}

impl CoreVideoBuffer {
    /// The picture in `buffer`, which nobody writes while this value lives.
    #[must_use]
    pub const fn new(buffer: CFRetained<CVPixelBuffer>) -> Self {
        Self(buffer)
    }

    /// The `CVPixelBufferRef`, for a renderer that retains it. Valid for as
    /// long as this value lives.
    #[must_use]
    pub fn as_ptr(&self) -> *mut c_void {
        CFRetained::as_ptr(&self.0).as_ptr().cast()
    }

    /// The buffer, for whoever holds it while they read it.
    #[must_use]
    pub fn retained(&self) -> CFRetained<CVPixelBuffer> {
        self.0.clone()
    }

    /// The width and the height of the buffer, which is at least as large
    /// as the picture in it.
    #[must_use]
    pub fn size(&self) -> (u32, u32) {
        let side = |length: usize| u32::try_from(length).unwrap_or(u32::MAX);
        (
            side(CVPixelBufferGetWidth(&self.0)),
            side(CVPixelBufferGetHeight(&self.0)),
        )
    }

    /// Says in the buffer that its colours are BT.709, which is what every
    /// client encodes and every window draws. Whoever draws the buffer reads
    /// it there, and what the system writes into it by itself is a guess:
    /// BT.601 for a stream of less than HD that says nothing.
    #[allow(unsafe_code)]
    fn say_bt709(&self) {
        // SAFETY: the key and its value are constants of the system, and the
        // value is of the kind this key takes. The picture was handed to
        // nobody yet.
        unsafe {
            self.0.set_attachment(
                kCVImageBufferYCbCrMatrixKey,
                kCVImageBufferYCbCrMatrix_ITU_R_709_2,
                CVAttachmentMode::ShouldPropagate,
            );
        }
    }

    /// Whether the buffer says that its colours are BT.709.
    #[must_use]
    #[allow(unsafe_code)]
    pub fn is_bt709(&self) -> bool {
        // SAFETY: the key and the value are constants of the system, and
        // the mode of the attachment is not asked for.
        unsafe {
            self.0
                .attachment(kCVImageBufferYCbCrMatrixKey, ptr::null_mut())
                .is_some_and(|matrix| {
                    let bt709: &CFType = kCVImageBufferYCbCrMatrix_ITU_R_709_2;
                    *matrix == *bt709
                })
        }
    }

    /// Copies the `width` by `height` pixels from the top left into memory.
    ///
    /// # Errors
    ///
    /// [`FrameError::PlaneTooShort`] when the buffer is not NV12, is
    /// smaller than that or cannot be read; [`FrameError::PoolExhausted`]
    /// when every buffer of `pool` is out.
    pub fn to_nv12(
        &self,
        pool: &Nv12Pool,
        width: u32,
        height: u32,
    ) -> Result<Nv12Frame, FrameError> {
        /// Holds the pixels in memory while they are read.
        struct Held<'a>(&'a CVPixelBuffer);
        impl Drop for Held<'_> {
            fn drop(&mut self) {
                // SAFETY: paired with the lock that made this value.
                #[allow(unsafe_code)]
                unsafe {
                    CVPixelBufferUnlockBaseAddress(self.0, CVPixelBufferLockFlags::ReadOnly);
                }
            }
        }

        let buffer = &*self.0;
        // SAFETY: a live buffer; `Held` unlocks it with the same flags.
        #[allow(unsafe_code)]
        let locked =
            unsafe { CVPixelBufferLockBaseAddress(buffer, CVPixelBufferLockFlags::ReadOnly) };
        if locked != 0 || CVPixelBufferGetPlaneCount(buffer) != 2 {
            if locked == 0 {
                drop(Held(buffer));
            }
            return Err(FrameError::PlaneTooShort { plane: "Y" });
        }
        let _held = Held(buffer);
        let plane = |index: usize| -> (&[u8], usize) {
            let stride = CVPixelBufferGetBytesPerRowOfPlane(buffer, index);
            let len = stride * CVPixelBufferGetHeightOfPlane(buffer, index);
            let start = CVPixelBufferGetBaseAddressOfPlane(buffer, index);
            if start.is_null() {
                return (&[], stride);
            }
            // SAFETY: while the buffer is locked a plane holds its rows of
            // `stride` readable bytes at its base address, and `_held`
            // outlives every use of the slice below.
            #[allow(unsafe_code)]
            let bytes = unsafe { core::slice::from_raw_parts(start.cast::<u8>(), len) };
            (bytes, stride)
        };
        fn row((bytes, stride): (&[u8], usize), index: u32) -> Option<&[u8]> {
            bytes.get(stride.checked_mul(index as usize)?..)
        }
        let (luma, chroma) = (plane(0), plane(1));
        Nv12Frame::copy_rows(
            pool,
            width,
            height,
            |index| row(luma, index),
            |index| row(chroma, index),
        )
    }
}

impl core::fmt::Debug for CoreVideoBuffer {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        let (width, height) = self.size();
        write!(f, "CoreVideoBuffer({width}x{height})")
    }
}

/// What the callback of a session was given for the access unit that is
/// being decoded: the picture, or none, or a status.
type Answer = Mutex<Option<Result<Option<CFRetained<CVImageBuffer>>, i32>>>;

/// The callback of the sessions: `context` is the [`Answer`] of the
/// session, which [`Session`] keeps alive for longer than the session.
#[allow(unsafe_code)]
unsafe extern "C-unwind" fn decoded(
    context: *mut c_void,
    _unit: *mut c_void,
    status: i32,
    _info: VTDecodeInfoFlags,
    image: *mut CVImageBuffer,
    _shown_at: CMTime,
    _shown_for: CMTime,
) {
    let picture = NonNull::new(image).map(|image| {
        // SAFETY: the system hands a live buffer to the callback, which
        // must retain what it keeps.
        unsafe { CFRetained::retain(image) }
    });
    // SAFETY: the pointer `Session::new` gave, to a value that lives until
    // the session is invalidated.
    let answer = unsafe { &*context.cast::<Answer>() };
    *answer.lock().unwrap_or_else(PoisonError::into_inner) = Some(if status == 0 {
        Ok(picture)
    } else {
        Err(status)
    });
}

/// A decompression session and the stream it was made for.
struct Session {
    session: CFRetained<VTDecompressionSession>,
    format: CFRetained<CMFormatDescription>,
    /// What describes the stream: its parameter sets in Annex B, or its
    /// sequence header. A keyframe that carries the same needs nothing.
    header: Vec<u8>,
    /// The visible size of the pictures.
    size: (u32, u32),
    /// Where the callback leaves what it was given.
    answer: Arc<Answer>,
}

impl Drop for Session {
    fn drop(&mut self) {
        // SAFETY: a live session, not used after this. Nothing is being
        // decoded, for every decode was waited for, so the callback does
        // not run again and `answer` may go.
        #[allow(unsafe_code)]
        unsafe {
            self.session.invalidate();
        }
    }
}

impl Session {
    /// A session that decodes streams of `format` into NV12 buffers that
    /// Metal draws where they are.
    fn new(
        format: CFRetained<CMFormatDescription>,
        header: Vec<u8>,
        size: (u32, u32),
    ) -> Result<Self, BackendFailure> {
        let answer: Arc<Answer> = Arc::default();
        let callback = VTDecompressionOutputCallbackRecord {
            decompressionOutputCallback: Some(decoded),
            decompressionOutputRefCon: Arc::as_ptr(&answer).cast_mut().cast(),
        };
        let wanted = kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange.cast_signed();
        let wanted = CFNumber::new_i32(wanted);
        // Any surface of the system's: Metal makes textures of those only.
        let surface = CFDictionary::<CFString, CFType>::from_slices(&[], &[]);
        // SAFETY: constants of CoreVideo.
        #[allow(unsafe_code)]
        let keys: [&CFString; 3] = unsafe {
            [
                kCVPixelBufferPixelFormatTypeKey,
                kCVPixelBufferMetalCompatibilityKey,
                kCVPixelBufferIOSurfacePropertiesKey,
            ]
        };
        let values: [&CFType; 3] = [&wanted, CFBoolean::new(true), surface.as_opaque()];
        let pictures = CFDictionary::<CFString, CFType>::from_slices(&keys, &values);
        let mut session: *mut VTDecompressionSession = ptr::null_mut();
        // SAFETY: the description and the dictionary are live and hold what
        // their keys ask for, the callback has the type of the record, and
        // its context outlives the session (`Drop`).
        #[allow(unsafe_code)]
        let status = unsafe {
            VTDecompressionSession::create(
                None,
                &format,
                None,
                Some(pictures.as_opaque()),
                &raw const callback,
                NonNull::from(&mut session),
            )
        };
        let session = NonNull::new(session)
            .filter(|_| status == 0)
            .ok_or_else(|| failure("VTDecompressionSessionCreate", status))?;
        Ok(Self {
            // SAFETY: the call succeeded and gave a reference of the
            // caller's.
            #[allow(unsafe_code)]
            session: unsafe { CFRetained::from_raw(session) },
            format,
            header,
            size,
            answer,
        })
    }

    /// Whether the session goes on with a stream of `format`.
    fn takes(&self, format: &CMFormatDescription) -> bool {
        // SAFETY: a live session and description.
        #[allow(unsafe_code)]
        unsafe {
            self.session.can_accept_format_description(format)
        }
    }

    /// Decodes `sample`, one access unit in the layout of the description,
    /// and waits for its picture.
    fn decode(&self, sample: &[u8]) -> Result<Option<CFRetained<CVImageBuffer>>, BackendFailure> {
        let sample = self.sample(sample)?;
        self.answer().take();
        // SAFETY: a live session and sample; no flag asks for more than one
        // unit at a time, and nothing is returned through pointers.
        #[allow(unsafe_code)]
        let status = unsafe {
            self.session.decode_frame(
                &sample,
                VTDecodeFrameFlags::empty(),
                ptr::null_mut(),
                ptr::null_mut(),
            )
        };
        if status != 0 {
            return Err(failure("VTDecompressionSessionDecodeFrame", status));
        }
        let mut answer = self.answer().take();
        if answer.is_none() {
            // A synchronous decode has answered by now. A decoder that did
            // not is waited for.
            // SAFETY: a live session.
            #[allow(unsafe_code)]
            unsafe {
                self.session.wait_for_asynchronous_frames();
            }
            answer = self.answer().take();
        }
        match answer {
            Some(Ok(picture)) => Ok(picture),
            Some(Err(status)) => Err(failure("a decoded picture", status)),
            None => Ok(None),
        }
    }

    fn answer(
        &self,
    ) -> std::sync::MutexGuard<'_, Option<Result<Option<CFRetained<CVImageBuffer>>, i32>>> {
        self.answer.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// `bytes` as the system takes an access unit: copied into a buffer of
    /// its own, for a hardware decoder may read it for longer than the call.
    fn sample(&self, bytes: &[u8]) -> Result<CFRetained<CMSampleBuffer>, BackendFailure> {
        let mut block: *mut CMBlockBuffer = ptr::null_mut();
        // SAFETY: a buffer of `bytes.len()` bytes that the system allocates
        // now, and a valid place for it.
        #[allow(unsafe_code)]
        let status = unsafe {
            CMBlockBuffer::create_with_memory_block(
                None,
                ptr::null_mut(),
                bytes.len(),
                None,
                ptr::null(),
                0,
                bytes.len(),
                kCMBlockBufferAssureMemoryNowFlag,
                NonNull::from(&mut block),
            )
        };
        let block = NonNull::new(block)
            .filter(|_| status == 0)
            .ok_or_else(|| failure("CMBlockBufferCreateWithMemoryBlock", status))?;
        // SAFETY: the call succeeded and gave a reference of the caller's.
        #[allow(unsafe_code)]
        let block = unsafe { CFRetained::from_raw(block) };
        // SAFETY: `bytes` is as long as the block that was just made.
        #[allow(unsafe_code)]
        let status = unsafe {
            CMBlockBuffer::replace_data_bytes(NonNull::from(bytes).cast(), &block, 0, bytes.len())
        };
        if status != 0 {
            return Err(failure("CMBlockBufferReplaceDataBytes", status));
        }
        let length = bytes.len();
        let mut sample: *mut CMSampleBuffer = ptr::null_mut();
        // SAFETY: a block with one sample of `length` bytes, its
        // description, no times (the pictures are matched to their units by
        // the order of the calls), and a valid place for the result.
        #[allow(unsafe_code)]
        let status = unsafe {
            CMSampleBuffer::create_ready(
                None,
                Some(&block),
                Some(&self.format),
                1,
                0,
                ptr::null(),
                1,
                &raw const length,
                NonNull::from(&mut sample),
            )
        };
        let sample = NonNull::new(sample)
            .filter(|_| status == 0)
            .ok_or_else(|| failure("CMSampleBufferCreateReady", status))?;
        // SAFETY: the call succeeded and gave a reference of the caller's.
        #[allow(unsafe_code)]
        Ok(unsafe { CFRetained::from_raw(sample) })
    }
}

/// What the system says about a stream, and the visible size of it.
type Described = (CFRetained<CMFormatDescription>, (u32, u32));

/// Takes over a description a call made.
fn described(
    operation: &'static str,
    status: i32,
    format: *const CMFormatDescription,
) -> Result<CFRetained<CMFormatDescription>, BackendFailure> {
    let format = NonNull::new(format.cast_mut())
        .filter(|_| status == 0)
        .ok_or_else(|| failure(operation, status))?;
    // SAFETY: the call succeeded and gave a reference of the caller's.
    #[allow(unsafe_code)]
    Ok(unsafe { CFRetained::from_raw(format) })
}

/// The description of an H.264 or H.265 stream from its parameter sets, in
/// the order the system asks for: VPS (H.265), SPS, PPS.
fn describe_sets(codec: Codec, sets: &[&[u8]]) -> Result<Described, BackendFailure> {
    let pointers: Vec<NonNull<u8>> = sets.iter().map(|set| NonNull::from(*set).cast()).collect();
    let lengths: Vec<usize> = sets.iter().map(|set| set.len()).collect();
    let mut format: *const CMFormatDescription = ptr::null();
    let (pointers, lengths) = (
        NonNull::from(pointers.as_slice()).cast(),
        NonNull::from(lengths.as_slice()).cast(),
    );
    let (operation, status) = if codec == Codec::H264 {
        // SAFETY: `sets.len()` pointers with their lengths, live for the
        // call, and a valid place for the description.
        #[allow(unsafe_code)]
        let status = unsafe {
            CMVideoFormatDescriptionCreateFromH264ParameterSets(
                None,
                sets.len(),
                pointers,
                lengths,
                NAL_LENGTH_FIELD_BYTES as i32,
                NonNull::from(&mut format),
            )
        };
        (
            "CMVideoFormatDescriptionCreateFromH264ParameterSets",
            status,
        )
    } else {
        // SAFETY: as above; no extensions.
        #[allow(unsafe_code)]
        let status = unsafe {
            CMVideoFormatDescriptionCreateFromHEVCParameterSets(
                None,
                sets.len(),
                pointers,
                lengths,
                NAL_LENGTH_FIELD_BYTES as i32,
                None,
                NonNull::from(&mut format),
            )
        };
        (
            "CMVideoFormatDescriptionCreateFromHEVCParameterSets",
            status,
        )
    };
    let format = described(operation, status, format)?;
    // SAFETY: a live description of a video stream.
    #[allow(unsafe_code)]
    let size = unsafe { CMVideoFormatDescriptionGetDimensions(&format) };
    let side = |length: i32| u32::try_from(length).unwrap_or(0);
    Ok((format, (side(size.width), side(size.height))))
}

/// The description of an AV1 stream from its sequence header OBU.
fn describe_av1(header: &[u8]) -> Result<Described, BackendFailure> {
    let size = sequence_size(header).ok_or(failure("an AV1 sequence header", -1))?;
    let record = CFData::from_bytes(&av1_configuration_record(header));
    let record: &CFType = &record;
    let atoms = CFDictionary::<CFString, CFType>::from_slices(
        &[&*CFString::from_static_str("av1C")],
        &[record],
    );
    let atoms: &CFType = atoms.as_opaque();
    // SAFETY: a constant of CoreMedia.
    #[allow(unsafe_code)]
    let key = unsafe { kCMFormatDescriptionExtension_SampleDescriptionExtensionAtoms };
    let extensions = CFDictionary::<CFString, CFType>::from_slices(&[key], &[atoms]);
    let side = |length: u32| i32::try_from(length).unwrap_or(i32::MAX);
    let mut format: *const CMFormatDescription = ptr::null();
    // SAFETY: the extensions are of the types their keys ask for, and the
    // place for the description is valid.
    #[allow(unsafe_code)]
    let status = unsafe {
        CMVideoFormatDescriptionCreate(
            None,
            kCMVideoCodecType_AV1,
            side(size.0),
            side(size.1),
            Some(extensions.as_opaque()),
            NonNull::from(&mut format),
        )
    };
    Ok((
        described("CMVideoFormatDescriptionCreate", status, format)?,
        size,
    ))
}

const fn codec_type(codec: Codec) -> CMVideoCodecType {
    match codec {
        Codec::H264 => kCMVideoCodecType_H264,
        Codec::H265 => kCMVideoCodecType_HEVC,
        Codec::Av1 => kCMVideoCodecType_AV1,
    }
}

/// The sequence header OBU of an AV1 stream of 1920 x 1080 as the encoders
/// of Parties make them: main profile, 8 bits, 4:2:0.
const AV1_FULL_HD: [u8; 13] = [
    0x0a, 0x0b, 0x00, 0x00, 0x00, 0x42, 0xab, 0xbf, 0xc3, 0x70, 0x06, 0x80, 0x20,
];

/// Whether this machine decodes `codec` in hardware.
///
/// The system's word is not enough for AV1: on a virtual Mac it says yes,
/// and then has no decoder when a session is made. So one is made once, and
/// what came of it is remembered for as long as the program runs.
#[must_use]
pub fn hardware_decodes(codec: Codec) -> bool {
    static AV1: OnceLock<bool> = OnceLock::new();
    // SAFETY: a plain question about a codec.
    #[allow(unsafe_code)]
    let promised = unsafe { VTIsHardwareDecodeSupported(codec_type(codec)) };
    promised
        && (codec != Codec::Av1
            || *AV1.get_or_init(|| {
                describe_av1(&AV1_FULL_HD)
                    .and_then(|(format, size)| Session::new(format, AV1_FULL_HD.to_vec(), size))
                    .is_ok()
            }))
}

/// A VideoToolbox decoder of H.264, H.265 or AV1. See the
/// [module documentation](self).
pub struct VideoToolboxDecoder {
    codec: Codec,
    /// The pictures stay in the buffers they were decoded into.
    on_card: bool,
    session: Option<Session>,
    /// The access unit in the layout of the session, reused.
    sample: Vec<u8>,
    /// Memory for the pictures that do not stay.
    pool: Nv12Pool,
}

// SAFETY: the session and the description are CoreFoundation objects, which
// any thread may use and release; a decoder is used by one thread at a time
// (`&mut self`), and what the callback writes is behind a mutex.
#[allow(unsafe_code)]
unsafe impl Send for VideoToolboxDecoder {}

impl VideoToolboxDecoder {
    /// A decoder for `config`. The session is made with the first keyframe,
    /// which says what the stream is.
    ///
    /// # Errors
    ///
    /// [`CreateError::UnsupportedCodec`] when this machine does not decode
    /// the codec in hardware.
    pub fn new(config: &DecoderConfig) -> Result<Self, CreateError> {
        if !hardware_decodes(config.codec) {
            return Err(CreateError::UnsupportedCodec {
                backend: BACKEND,
                codec: config.codec,
            });
        }
        Ok(Self {
            codec: config.codec,
            on_card: config.card.is_some(),
            session: None,
            sample: Vec::new(),
            pool: Nv12Pool::new(NV12_POOL_BUFFERS),
        })
    }

    /// Makes the session fit the keyframe `data`: nothing when the stream
    /// goes on as it was.
    fn follow(&mut self, data: &[u8]) -> Result<(), DecodeError> {
        let found = if self.codec == Codec::Av1 {
            find_obu(data, obu_type::SEQUENCE_HEADER)
                .filter(|header| !header.is_empty())
                .map(|header| (header.to_vec(), vec![header]))
        } else {
            parameter_sets(self.codec, data).map(|sets| {
                let sets: Vec<&[u8]> = sets.vps.into_iter().chain([sets.sps, sets.pps]).collect();
                let mut header = Vec::with_capacity(sets.iter().map(|set| set.len() + 4).sum());
                for set in &sets {
                    append_annexb_nal(&mut header, set);
                }
                (header, sets)
            })
        };
        let Some((header, parts)) = found else {
            // A keyframe of a stream that is known may do without them.
            return if self.session.is_some() {
                Ok(())
            } else {
                Err(refused("a keyframe without the description of its stream"))
            };
        };
        if self
            .session
            .as_ref()
            .is_some_and(|session| session.header == header)
        {
            return Ok(());
        }
        let (format, size) = if self.codec == Codec::Av1 {
            describe_av1(parts[0])
        } else {
            describe_sets(self.codec, &parts)
        }
        .map_err(DecodeError::Corrupt)?;
        match &mut self.session {
            Some(session) if session.takes(&format) => {
                session.format = format;
                session.header = header;
                session.size = size;
            }
            _ => {
                // The old one first: a machine has so many decoders.
                self.session = None;
                self.session =
                    Some(Session::new(format, header, size).map_err(DecodeError::Corrupt)?);
            }
        }
        Ok(())
    }

    /// The picture in `buffer` as the configuration asks for it.
    fn picture(
        &self,
        buffer: CFRetained<CVImageBuffer>,
        size: (u32, u32),
        timestamp: i64,
    ) -> Result<GpuFrame, DecodeError> {
        let buffer = CoreVideoBuffer(buffer);
        let held = buffer.size();
        // Never more than the buffer has, whatever the stream said.
        let (width, height) = (size.0.min(held.0), size.1.min(held.1));
        if self.on_card {
            buffer.say_bt709();
        } else {
            return buffer
                .to_nv12(&self.pool, width, height)
                .map(|picture| GpuFrame::from_nv12(picture, timestamp))
                .map_err(|error| {
                    refused(match error {
                        FrameError::PoolExhausted => "every buffer of the picture pool is in use",
                        _ => "the decoded picture cannot be read",
                    })
                });
        }
        Ok(GpuFrame {
            timestamp,
            width,
            height,
            surface: Surface::PixelBuffer(PixelBuffer {
                buffer: NativeHandle::new(buffer),
                layout: SurfaceLayout {
                    surface_width: held.0,
                    surface_height: held.1,
                    ..SurfaceLayout::uncropped(width, height, PixelFormat::Nv12)
                },
            }),
        })
    }
}

impl VideoDecoder for VideoToolboxDecoder {
    fn decode(&mut self, frame: &EncodedFrame) -> Result<Option<GpuFrame>, DecodeError> {
        if frame.codec != self.codec {
            return Err(DecodeError::WrongCodec {
                expected: self.codec,
                got: frame.codec,
            });
        }
        if frame.data.len() > MAX_ENCODED_FRAME_BYTES {
            return Err(DecodeError::FrameTooLarge {
                len: frame.data.len(),
                max: MAX_ENCODED_FRAME_BYTES,
            });
        }
        if frame.keyframe || self.session.is_none() {
            self.follow(&frame.data)?;
        }
        let Some(session) = &self.session else {
            return Err(refused("no keyframe yet"));
        };
        let unit: &[u8] = if self.codec == Codec::Av1 {
            &frame.data
        } else {
            self.sample.clear();
            annexb_to_length_prefixed(self.codec, &frame.data, &mut self.sample);
            &self.sample
        };
        if unit.is_empty() {
            return Err(refused("an access unit without a picture"));
        }
        let size = session.size;
        match session.decode(unit) {
            Ok(None) => Ok(None),
            Ok(Some(buffer)) => self.picture(buffer, size, frame.timestamp).map(Some),
            Err(error) => {
                // The next keyframe gets a new session: some failures leave
                // the old one unusable (the machine slept, the decoder was
                // taken away), and after any of them the references are gone.
                self.session = None;
                Err(DecodeError::Corrupt(error))
            }
        }
    }

    fn info(&self) -> DecoderInfo {
        DecoderInfo {
            backend: BACKEND,
            codec: self.codec,
        }
    }
}

impl core::fmt::Debug for VideoToolboxDecoder {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("VideoToolboxDecoder")
            .field("codec", &self.codec)
            .field("on_card", &self.on_card)
            .field("size", &self.session.as_ref().map(|session| session.size))
            .finish_non_exhaustive()
    }
}

/// Makes [`VideoToolboxDecoder`]s for the
/// [`Registry`](crate::registry::Registry): the codecs this machine decodes
/// in hardware. Every Mac that macOS 13 runs on has H.264 and H.265 among
/// them, the ones from the M3 on AV1 as well.
#[derive(Clone, Copy, Debug, Default)]
pub struct VideoToolboxDecoderFactory;

impl DecoderFactory for VideoToolboxDecoderFactory {
    fn backend(&self) -> Backend {
        BACKEND
    }

    fn codecs(&self) -> Option<CodecSet> {
        let codecs = Codec::ALL
            .into_iter()
            .filter(|codec| hardware_decodes(*codec))
            .fold(CodecSet::EMPTY, CodecSet::with);
        (!codecs.is_empty()).then_some(codecs)
    }

    fn create(&self, config: &DecoderConfig) -> Result<Box<dyn VideoDecoder>, CreateError> {
        Ok(Box::new(VideoToolboxDecoder::new(config)?))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A header the system refuses would hide a decoder that is there.
    #[test]
    fn a_mac_that_promises_av1_is_asked_with_a_header_it_takes() {
        assert_eq!(sequence_size(&AV1_FULL_HD), Some((1920, 1080)));
        let (_, size) = describe_av1(&AV1_FULL_HD).expect("a description");
        assert_eq!(size, (1920, 1080));
        let started = std::time::Instant::now();
        let first = hardware_decodes(Codec::Av1);
        println!("AV1: {first}, asked in {:?}", started.elapsed());
        assert_eq!(first, hardware_decodes(Codec::Av1));
        let made = VideoToolboxDecoder::new(&DecoderConfig::new(Codec::Av1));
        assert_eq!(made.is_ok(), first);
    }
}
