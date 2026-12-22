//! Software H.264: the last resort for encoding, and the software decoder
//! of H.264. Port of `encdec/src/openh264/openh264_{encoder,decoder}.{h,cpp}`
//! on Cisco's OpenH264, built from source by `openh264-sys2` (feature
//! `software-h264`).
//!
//! # Why `openh264-sys2`
//!
//! | Crate | Licence | Builds with cargo alone | Verdict |
//! |---|---|---|---|
//! | `openh264-sys2` 0.9 (bindings, and the OpenH264 sources it compiles with `cc`) | BSD-2-Clause | Yes: the C++ compiler cargo finds; `nasm` is used when it is on the PATH and silently skipped otherwise | **Chosen** |
//! | `openh264` 0.9 (the safe layer over it) | BSD-2-Clause | Yes | Not used: it does not set the maximum bitrate, sets its own QP range and deblocking, and re-creates the encoder on a size change, so the C++ settings could not be reproduced through it |
//! | `less-avc`, `x264` bindings | MIT / GPL | | Rejected: `less-avc` writes uncompressed I-frames only; x264 is GPL |
//!
//! The C++ links the same OpenH264 (from vcpkg, also built from source).
//! Building from source means Cisco's offer to pay the H.264 patent
//! royalties, which covers only its own binary, does not apply: that is
//! the same situation as the C++ client, and is listed in D-18.
//!
//! The binding is the C interface of OpenH264: a pointer to a table of
//! function pointers. Every call is in a small method of [`RawEncoder`] or
//! [`RawDecoder`] next to its `SAFETY` comment; the rest of the file is
//! safe code.
//!
//! # The encoder (`OpenH264Encoder`)
//!
//! The settings of `OpenH264Encoder::init`, one for one: screen content in
//! real time, bitrate rate control with the maximum pinned to the target
//! and frame skipping on (OpenH264 has no VBV, see
//! [`crate::rate_control`]), threads chosen by OpenH264, a keyframe safety
//! interval of [`keyframe_interval_frames`], one reference frame, no
//! denoising, adaptive quantisation, no long-term references, one spatial
//! layer in the baseline profile (so no B-frames) and OpenH264's default
//! of one slice per picture. A bitrate change raises the maximum first on
//! the way up and lowers it last on the way down, for the stream and for
//! its one layer.
//!
//! Input:
//!
//! - [`Surface::I420`]: encoded directly. A picture with an odd side is
//!   padded by repeating its last column or row to the even size the
//!   encoder was made for ([`EncoderConfig::normalized`] rounds up, as
//!   `create_encoder` does); this is new, the C++ only takes textures.
//! - [`Surface::D3d11`] (Windows): a BGRA texture of the encoder's size,
//!   read back through a staging texture and converted to I420 on the CPU
//!   ([`crate::convert::bgra_to_i420`]): the C++ path, and the one place in
//!   this crate where a frame of the GPU path goes to system memory.
//!
//! A frame that rate control skips gives `Ok(None)`, and a keyframe that
//! was asked for with it stays pending for the next frame (the C++ fix
//! that keeps a skipped IDR request from being lost).
//!
//! # The decoder (`OpenH264Decoder`)
//!
//! Annex B in, [`Surface::I420`] out, one picture per access unit at most
//! (`DecodeFrameNoDelay`, and `FlushFrame` when that holds the picture
//! back for a reordering no stream of Parties has: the picture of a unit
//! is handed out with that unit), with OpenH264's slice-copy error
//! concealment. Any
//! decoding state beyond "frame pending" is [`DecodeError::Corrupt`] and the
//! concealed picture is not shown: the C++ fix that stops concealment from
//! smearing damage forward until the next IDR.
//!
//! # What differs, on purpose
//!
//! - **The library does not log.** OpenH264 writes warnings to standard
//!   error by default, and what the decoder would write is driven by what a
//!   peer sends. Both are set to quiet.
//! - **Pictures are copied out**, as in the software AV1 decoder: no
//!   pointer of the decoder leaves this file.
//! - **Sizes OpenH264 cannot encode are refused up front**
//!   ([`supports_encode_size`]) with [`CreateError::UnsupportedSize`],
//!   where the C++ would see `InitializeExt` fail.

use core::ffi::{c_int, c_long, c_uchar, c_void};
use core::ptr::NonNull;

use openh264_sys2::source::APILoader;
use openh264_sys2::{
    DECODER_OPTION_TRACE_LEVEL, DECODING_STATE, ENCODER_OPTION, ENCODER_OPTION_BITRATE,
    ENCODER_OPTION_MAX_BITRATE, ENCODER_OPTION_TRACE_LEVEL, ERROR_CON_SLICE_COPY, ISVCDecoder,
    ISVCEncoder, LAYER_NUM, LEVEL_UNKNOWN, PRO_BASELINE, RC_BITRATE_MODE, SBitrateInfo,
    SBufferInfo, SCREEN_CONTENT_REAL_TIME, SDecodingParam, SEncParamExt, SFrameBSInfo,
    SPATIAL_LAYER_0, SPATIAL_LAYER_ALL, SSourcePicture, VIDEO_BITSTREAM_AVC, WELS_LOG_QUIET,
    cmResultSuccess, dsBitstreamError, dsErrorFree, dsFramePending, videoFormatI420,
    videoFrameTypeI, videoFrameTypeIDR, videoFrameTypeSkip,
};

use crate::codec::{Backend, Codec, CodecSet};
use crate::config::{DecoderConfig, EncoderConfig, keyframe_interval_frames};
use crate::convert::{i420_len, pad_i420};
use crate::decoder::{DecoderInfo, VideoDecoder};
use crate::encoder::{EncoderInfo, VideoEncoder};
use crate::error::{BackendFailure, CreateError, DecodeError, EncodeError};
use crate::frame::{EncodedFrame, GpuFrame, I420Frame, Surface};
use crate::limits::{MAX_ENCODED_FRAME_BYTES, MAX_FRAME_PIXELS};
use crate::rate_control::make_stream_cbr_rate_control;
use crate::registry::{DecoderFactory, EncoderFactory};

/// The longer side OpenH264 encodes at most: level 5.2 tops out at 3840
/// by 2160, in either orientation.
pub const MAX_ENCODE_LONG_SIDE: u32 = 3840;

/// The shorter side OpenH264 encodes at most.
pub const MAX_ENCODE_SHORT_SIDE: u32 = 2160;

/// The result of a call into the table of the encoder or decoder that is
/// missing from it. OpenH264's own results are small non-negative numbers,
/// so this cannot be confused with one.
const MISSING_ENTRY: i64 = -1;

/// Whether OpenH264 encodes a picture of `width` by `height`: both sides
/// even and not 0, and within 3840 by 2160 in either orientation.
#[must_use]
pub const fn supports_encode_size(width: u32, height: u32) -> bool {
    let (long, short) = if width >= height {
        (width, height)
    } else {
        (height, width)
    };
    width != 0
        && height != 0
        && width.is_multiple_of(2)
        && height.is_multiple_of(2)
        && long <= MAX_ENCODE_LONG_SIDE
        && short <= MAX_ENCODE_SHORT_SIDE
}

/// The two option values of a bitrate change, in the order they are
/// applied: the maximum first when the rate goes up, last when it goes
/// down, so that the target never exceeds the maximum in between
/// (OpenH264 checks the pair on every update). `current` is the bitrate
/// the encoder runs at.
#[must_use]
pub fn bitrate_update_order(current: u32, target: u32, peak: u32) -> [(BitrateOption, u32); 2] {
    if target > current {
        [(BitrateOption::Max, peak), (BitrateOption::Target, target)]
    } else {
        [(BitrateOption::Target, target), (BitrateOption::Max, peak)]
    }
}

/// One of the two bitrate options of OpenH264.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum BitrateOption {
    /// `ENCODER_OPTION_BITRATE`: the target.
    Target,
    /// `ENCODER_OPTION_MAX_BITRATE`: the maximum.
    Max,
}

impl BitrateOption {
    const fn option(self) -> ENCODER_OPTION {
        match self {
            Self::Target => ENCODER_OPTION_BITRATE,
            Self::Max => ENCODER_OPTION_MAX_BITRATE,
        }
    }
}

/// The OpenH264 decoding state of `state` as an error, or `None` when it is
/// clean: "frame pending" alone is not an error (`(state & ~dsFramePending)
/// != 0` in C++).
#[must_use]
pub const fn decoding_state_error(state: i32) -> Option<BackendFailure> {
    if state & !dsFramePending == 0 {
        None
    } else {
        Some(BackendFailure {
            backend: Backend::OpenH264,
            operation: "DecodeFrameNoDelay",
            code: state as i64,
        })
    }
}

/// The error for a failed call.
const fn failure(operation: &'static str, code: i64) -> BackendFailure {
    BackendFailure {
        backend: Backend::OpenH264,
        operation,
        code,
    }
}

/// A result OpenH264 gives as a `long`: 32 bits on Windows, 64 elsewhere.
#[allow(clippy::useless_conversion)] // It is one where a `long` has 64 bits.
fn from_c_long(result: c_long) -> i64 {
    i64::from(result)
}

/// A value as the `int` OpenH264 takes, saturating.
fn as_c_int(value: u32) -> c_int {
    c_int::try_from(value).unwrap_or(c_int::MAX)
}

/// The entries of the encoder's table that this file calls.
#[allow(clippy::type_complexity)]
struct EncoderTable {
    initialize_ext: unsafe extern "C" fn(*mut ISVCEncoder, *const SEncParamExt) -> c_int,
    get_default_params: unsafe extern "C" fn(*mut ISVCEncoder, *mut SEncParamExt) -> c_int,
    uninitialize: unsafe extern "C" fn(*mut ISVCEncoder) -> c_int,
    encode_frame:
        unsafe extern "C" fn(*mut ISVCEncoder, *const SSourcePicture, *mut SFrameBSInfo) -> c_int,
    force_intra_frame: unsafe extern "C" fn(*mut ISVCEncoder, bool) -> c_int,
    set_option: unsafe extern "C" fn(*mut ISVCEncoder, ENCODER_OPTION, *mut c_void) -> c_int,
}

/// An OpenH264 encoder instance. Destroyed (and uninitialized, if it was
/// initialized) when dropped.
struct RawEncoder {
    encoder: NonNull<ISVCEncoder>,
    table: EncoderTable,
    initialized: bool,
}

// SAFETY: an OpenH264 encoder is a plain heap object with no affinity to
// the thread that made it; its own worker threads are internal. `RawEncoder`
// is not `Sync` and every call goes through `&mut self` or `&self` of the
// one owner, so calls never overlap.
#[allow(unsafe_code)]
unsafe impl Send for RawEncoder {}

impl RawEncoder {
    /// `WelsCreateSVCEncoder`.
    fn create() -> Result<Self, CreateError> {
        let mut encoder: *mut ISVCEncoder = core::ptr::null_mut();
        // SAFETY: `encoder` is valid to write the new instance to.
        #[allow(unsafe_code)]
        let result = unsafe { APILoader::WelsCreateSVCEncoder(&raw mut encoder) };
        let encoder = NonNull::new(encoder)
            .filter(|_| result == 0)
            .ok_or(CreateError::Backend(failure(
                "WelsCreateSVCEncoder",
                i64::from(result),
            )))?;
        // SAFETY: a successful `WelsCreateSVCEncoder` returns a pointer to
        // the instance, whose first field points to its table of functions,
        // which lives as long as the library (static).
        #[allow(unsafe_code)]
        let vtbl = unsafe { **encoder.as_ptr() };
        let missing = || {
            // SAFETY: `encoder` came from `WelsCreateSVCEncoder` and is not
            // used again.
            #[allow(unsafe_code)]
            unsafe {
                APILoader::WelsDestroySVCEncoder(encoder.as_ptr());
            }
            CreateError::Backend(failure("ISVCEncoderVtbl", MISSING_ENTRY))
        };
        let (
            Some(initialize_ext),
            Some(get_default_params),
            Some(uninitialize),
            Some(encode_frame),
            Some(force_intra_frame),
            Some(set_option),
        ) = (
            vtbl.InitializeExt,
            vtbl.GetDefaultParams,
            vtbl.Uninitialize,
            vtbl.EncodeFrame,
            vtbl.ForceIntraFrame,
            vtbl.SetOption,
        )
        else {
            return Err(missing());
        };
        Ok(Self {
            encoder,
            table: EncoderTable {
                initialize_ext,
                get_default_params,
                uninitialize,
                encode_frame,
                force_intra_frame,
                set_option,
            },
            initialized: false,
        })
    }

    /// `GetDefaultParams`.
    fn default_params(&self) -> Result<SEncParamExt, c_int> {
        let mut params = SEncParamExt::default();
        // SAFETY: `self.encoder` is a live instance and `params` is valid
        // to write to.
        #[allow(unsafe_code)]
        let result =
            unsafe { (self.table.get_default_params)(self.encoder.as_ptr(), &raw mut params) };
        if result == cmResultSuccess {
            Ok(params)
        } else {
            Err(result)
        }
    }

    /// `InitializeExt`.
    fn initialize(&mut self, params: &SEncParamExt) -> c_int {
        // SAFETY: `self.encoder` is a live instance and `params` is valid
        // to read from for the duration of the call.
        #[allow(unsafe_code)]
        let result = unsafe { (self.table.initialize_ext)(self.encoder.as_ptr(), params) };
        if result == cmResultSuccess {
            self.initialized = true;
        }
        result
    }

    /// `SetOption` with a value of type `T`, which must be the type
    /// OpenH264 reads for `option`.
    fn set_option<T>(&mut self, option: ENCODER_OPTION, value: &mut T) -> c_int {
        // SAFETY: `self.encoder` is a live instance; `value` is valid to
        // read and write for the duration of the call, and every caller
        // passes the type the option is documented to take (`int` for the
        // trace level, `SBitrateInfo` for the bitrates).
        #[allow(unsafe_code)]
        unsafe {
            (self.table.set_option)(self.encoder.as_ptr(), option, (value as *mut T).cast())
        }
    }

    /// `ForceIntraFrame(true)`: the next frame is an IDR.
    fn force_idr(&mut self) -> c_int {
        // SAFETY: `self.encoder` is a live, initialized instance.
        #[allow(unsafe_code)]
        unsafe {
            (self.table.force_intra_frame)(self.encoder.as_ptr(), true)
        }
    }

    /// `EncodeFrame` of a tightly packed I420 picture. Returns the frame
    /// type and the concatenated NAL units (with their start codes).
    fn encode(
        &mut self,
        i420: &[u8],
        width: u32,
        height: u32,
        timestamp_ms: i64,
    ) -> Result<(c_int, Vec<u8>), c_int> {
        let luma = width as usize * height as usize;
        let chroma = (width / 2) as usize * (height / 2) as usize;
        if i420.len() < luma + 2 * chroma {
            return Err(MISSING_ENTRY as c_int);
        }
        let base = i420.as_ptr().cast_mut();
        let picture = SSourcePicture {
            iColorFormat: videoFormatI420 as c_int,
            iStride: [as_c_int(width), as_c_int(width / 2), as_c_int(width / 2), 0],
            // OpenH264 reads the planes and never writes them: the pointers
            // are `*mut` only because the C structure says so.
            pData: [
                base,
                base.wrapping_add(luma),
                base.wrapping_add(luma + chroma),
                core::ptr::null_mut(),
            ],
            iPicWidth: as_c_int(width),
            iPicHeight: as_c_int(height),
            uiTimeStamp: timestamp_ms,
            bPsnrY: false,
            bPsnrU: false,
            bPsnrV: false,
        };
        let mut info = Box::<SFrameBSInfo>::default();
        // SAFETY: `self.encoder` is a live, initialized instance of
        // `width` by `height`. The three plane pointers point into `i420`,
        // which was checked above to hold the Y plane and both chroma
        // planes at the strides given, and outlives the call. `info` is
        // valid to write to.
        #[allow(unsafe_code)]
        let result =
            unsafe { (self.table.encode_frame)(self.encoder.as_ptr(), &picture, &raw mut *info) };
        if result != cmResultSuccess {
            return Err(result);
        }
        let mut output = Vec::new();
        if info.eFrameType != videoFrameTypeSkip {
            collect_nal_units(&info, &mut output).ok_or(MISSING_ENTRY as c_int)?;
        }
        Ok((info.eFrameType, output))
    }
}

/// Concatenates the NAL units of every layer of `info` into `output`.
/// `None` when the encoder reported lengths that do not add up.
fn collect_nal_units(info: &SFrameBSInfo, output: &mut Vec<u8>) -> Option<()> {
    let layers = usize::try_from(info.iLayerNum).ok()?;
    for layer in info.sLayerInfo.get(..layers)? {
        let count = usize::try_from(layer.iNalCount).ok()?;
        if count == 0 {
            continue;
        }
        if layer.pNalLengthInByte.is_null() || layer.pBsBuf.is_null() {
            return None;
        }
        // SAFETY: after a successful `EncodeFrame`, `pNalLengthInByte` of
        // each of the first `iLayerNum` layers points to `iNalCount`
        // lengths, valid until the next call into the encoder, which
        // cannot happen while `info` is borrowed.
        #[allow(unsafe_code)]
        let lengths = unsafe { core::slice::from_raw_parts(layer.pNalLengthInByte, count) };
        let mut total = 0_usize;
        for length in lengths {
            total = total.checked_add(usize::try_from(*length).ok()?)?;
        }
        if total > MAX_ENCODED_FRAME_BYTES {
            return None;
        }
        // SAFETY: `pBsBuf` points to the NAL units of the layer, back to
        // back, whose lengths were summed above; valid as the lengths are.
        #[allow(unsafe_code)]
        let bytes = unsafe { core::slice::from_raw_parts(layer.pBsBuf, total) };
        output.extend_from_slice(bytes);
    }
    Some(())
}

impl Drop for RawEncoder {
    fn drop(&mut self) {
        // SAFETY: `self.encoder` came from `WelsCreateSVCEncoder` and is
        // released here once: uninitialized if it was initialized (the C++
        // destructor), then destroyed.
        #[allow(unsafe_code)]
        unsafe {
            if self.initialized {
                (self.table.uninitialize)(self.encoder.as_ptr());
            }
            APILoader::WelsDestroySVCEncoder(self.encoder.as_ptr());
        }
    }
}

/// The parameters of `OpenH264Encoder::init` on top of OpenH264's defaults.
fn encoder_params(
    defaults: SEncParamExt,
    width: u32,
    height: u32,
    fps: u32,
    bitrate: u32,
) -> SEncParamExt {
    let rate_control = make_stream_cbr_rate_control(bitrate, fps);
    let mut params = defaults;
    params.iUsageType = SCREEN_CONTENT_REAL_TIME;
    params.iPicWidth = as_c_int(width);
    params.iPicHeight = as_c_int(height);
    params.iTargetBitrate = as_c_int(rate_control.average_bitrate);
    params.iMaxBitrate = as_c_int(rate_control.peak_bitrate);
    params.iRCMode = RC_BITRATE_MODE;
    params.fMaxFrameRate = fps as f32;
    params.bEnableFrameSkip = true;
    params.iMultipleThreadIdc = 0;
    params.uiIntraPeriod = keyframe_interval_frames(fps);
    params.iNumRefFrame = 1;
    params.bEnableDenoise = false;
    params.bEnableAdaptiveQuant = true;
    params.bEnableLongTermReference = false;
    params.iSpatialLayerNum = 1;
    let layer = &mut params.sSpatialLayers[0];
    layer.iVideoWidth = as_c_int(width);
    layer.iVideoHeight = as_c_int(height);
    layer.fFrameRate = fps as f32;
    layer.iSpatialBitrate = as_c_int(rate_control.average_bitrate);
    layer.iMaxSpatialBitrate = as_c_int(rate_control.peak_bitrate);
    layer.uiProfileIdc = PRO_BASELINE;
    layer.uiLevelIdc = LEVEL_UNKNOWN;
    params
}

/// The software H.264 encoder (`OpenH264Encoder`). See the
/// [module documentation](self).
pub struct OpenH264Encoder {
    encoder: RawEncoder,
    width: u32,
    height: u32,
    fps: u32,
    current_bitrate: u32,
    /// A keyframe was asked for but the frame was skipped.
    keyframe_pending: bool,
    /// The I420 picture handed to the encoder, reused between frames.
    i420: Vec<u8>,
    #[cfg(windows)]
    readback: Option<super::d3d11::Readback>,
}

impl OpenH264Encoder {
    /// Makes an encoder for `config`, which is normalized first
    /// (`OpenH264Encoder::init`). With a device in the configuration it
    /// also makes the staging texture for Direct3D 11 input, as the C++
    /// does; without one it takes frames in system memory only.
    ///
    /// # Errors
    ///
    /// [`CreateError::Config`] for an invalid configuration;
    /// [`CreateError::UnsupportedSize`] beyond what OpenH264 encodes;
    /// [`CreateError::Backend`] when OpenH264 refuses the parameters or the
    /// staging texture cannot be made.
    pub fn new(config: &EncoderConfig) -> Result<Self, CreateError> {
        let config = config.normalized()?;
        let (width, height, fps) = (config.width, config.height, config.fps);
        if !supports_encode_size(width, height) {
            return Err(CreateError::UnsupportedSize {
                backend: Backend::OpenH264,
                width,
                height,
            });
        }
        let mut encoder = RawEncoder::create()?;
        let defaults = encoder
            .default_params()
            .map_err(|code| failure("GetDefaultParams", i64::from(code)))?;
        let params = encoder_params(defaults, width, height, fps, config.bitrate);
        // Silenced before `InitializeExt`, which warns about the settings
        // that do not apply to screen content (adaptive quantisation and
        // background detection, which it then turns off, as in C++).
        // Failing to silence the library is not a reason to fail.
        let mut quiet: c_int = WELS_LOG_QUIET as c_int;
        let _ = encoder.set_option(ENCODER_OPTION_TRACE_LEVEL, &mut quiet);
        let result = encoder.initialize(&params);
        if result != cmResultSuccess {
            return Err(failure("InitializeExt", i64::from(result)).into());
        }

        #[cfg(windows)]
        let readback = match super::d3d11::device_of(config.device.as_ref()) {
            Some(device) => Some(
                super::d3d11::Readback::new(&device, width, height)
                    .map_err(|error| failure("CreateTexture2D", i64::from(error.code().0)))?,
            ),
            None => None,
        };

        Ok(Self {
            encoder,
            width,
            height,
            fps,
            current_bitrate: make_stream_cbr_rate_control(config.bitrate, fps).average_bitrate,
            keyframe_pending: false,
            i420: Vec::with_capacity(i420_len(width, height)),
            #[cfg(windows)]
            readback,
        })
    }

    /// The error for a frame of the wrong size.
    const fn wrong_size(&self, width: u32, height: u32) -> EncodeError {
        EncodeError::FrameSize {
            backend: Backend::OpenH264,
            expected_width: self.width,
            expected_height: self.height,
            width,
            height,
        }
    }

    /// Puts the picture of `frame` into `self.i420`.
    fn load_picture(&mut self, frame: &GpuFrame) -> Result<(), EncodeError> {
        match &frame.surface {
            Surface::I420(picture) => self.load_i420(picture),
            #[cfg(windows)]
            Surface::D3d11(texture) => self.load_texture(texture),
            other => Err(EncodeError::UnsupportedSurface {
                backend: Backend::OpenH264,
                kind: other.kind(),
            }),
        }
    }

    /// An I420 picture of the encoder's size, or one smaller by an odd
    /// pixel that rounds up to it.
    fn load_i420(&mut self, picture: &I420Frame) -> Result<(), EncodeError> {
        let (width, height) = (picture.width(), picture.height());
        let rounds_up = |side: u32, to: u32| side == to || (side % 2 == 1 && side + 1 == to);
        if !rounds_up(width, self.width) || !rounds_up(height, self.height) {
            return Err(self.wrong_size(width, height));
        }
        pad_i420(picture, self.width, self.height, &mut self.i420)
            .ok_or_else(|| self.wrong_size(width, height))
    }

    /// A BGRA texture read back and converted (the C++ path).
    #[cfg(windows)]
    fn load_texture(&mut self, texture: &crate::frame::D3d11Texture) -> Result<(), EncodeError> {
        use crate::frame::{PixelFormat, SurfaceKind};

        let unsupported = EncodeError::UnsupportedSurface {
            backend: Backend::OpenH264,
            kind: SurfaceKind::D3d11,
        };
        let layout = texture.layout;
        if layout.format != PixelFormat::Bgra8 {
            return Err(unsupported);
        }
        if (layout.surface_width, layout.surface_height) != (self.width, self.height)
            || layout.crop_x != 0
            || layout.crop_y != 0
        {
            return Err(self.wrong_size(layout.surface_width, layout.surface_height));
        }
        let (Some(readback), Some(source)) = (
            self.readback.as_mut(),
            super::d3d11::texture_of(&texture.texture),
        ) else {
            return Err(unsupported);
        };
        let (width, height) = (self.width, self.height);
        let i420 = &mut self.i420;
        i420.clear();
        i420.resize(i420_len(width, height), 0);
        let converted = readback
            .read(&source, |bytes, pitch| {
                crate::convert::bgra_to_i420(bytes, pitch, width, height, i420)
            })
            .map_err(|error| {
                let code = error.code().0;
                if super::hresult::is_device_lost(code) {
                    EncodeError::DeviceLost {
                        backend: Backend::OpenH264,
                    }
                } else {
                    failure("Map", i64::from(code)).into()
                }
            })?;
        converted.ok_or(EncodeError::Backend(failure("Map", MISSING_ENTRY)))
    }
}

impl VideoEncoder for OpenH264Encoder {
    fn encode(
        &mut self,
        frame: &GpuFrame,
        force_keyframe: bool,
    ) -> Result<Option<EncodedFrame>, EncodeError> {
        self.load_picture(frame)?;
        let requested_keyframe = force_keyframe || core::mem::take(&mut self.keyframe_pending);
        if requested_keyframe {
            // A refusal shows up as a delta frame, which keeps the request
            // pending below.
            let _ = self.encoder.force_idr();
        }
        let (frame_type, data) = self
            .encoder
            .encode(
                &self.i420,
                self.width,
                self.height,
                frame.timestamp / 10_000,
            )
            .map_err(|code| failure("EncodeFrame", i64::from(code)))?;
        let keyframe = frame_type == videoFrameTypeIDR || frame_type == videoFrameTypeI;
        if frame_type == videoFrameTypeSkip || data.is_empty() {
            // Rate control skipped this frame. Keep a requested IDR pending
            // so it is not lost with it.
            self.keyframe_pending = requested_keyframe;
            return Ok(None);
        }
        if requested_keyframe && !keyframe {
            self.keyframe_pending = true;
        }
        Ok(Some(EncodedFrame {
            codec: Codec::H264,
            keyframe,
            timestamp: frame.timestamp,
            data,
        }))
    }

    fn set_bitrate(&mut self, bits_per_second: u32) {
        let rate_control = make_stream_cbr_rate_control(bits_per_second, self.fps);
        for (option, value) in bitrate_update_order(
            self.current_bitrate,
            rate_control.average_bitrate,
            rate_control.peak_bitrate,
        ) {
            for layer in [SPATIAL_LAYER_ALL, SPATIAL_LAYER_0] {
                let mut info = SBitrateInfo {
                    iLayer: layer as LAYER_NUM,
                    iBitrate: as_c_int(value),
                };
                // The C++ logs a refusal and carries on; the encoder keeps
                // whichever rate OpenH264 accepted.
                let _ = self.encoder.set_option(option.option(), &mut info);
            }
        }
        self.current_bitrate = rate_control.average_bitrate;
    }

    fn info(&self) -> EncoderInfo {
        EncoderInfo {
            backend: Backend::OpenH264,
            codec: Codec::H264,
            width: self.width,
            height: self.height,
        }
    }
}

impl core::fmt::Debug for OpenH264Encoder {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("OpenH264Encoder")
            .field("width", &self.width)
            .field("height", &self.height)
            .field("fps", &self.fps)
            .field("current_bitrate", &self.current_bitrate)
            .finish_non_exhaustive()
    }
}

/// The entries of the decoder's table that this file calls.
#[allow(clippy::type_complexity)]
struct DecoderTable {
    initialize: unsafe extern "C" fn(*mut ISVCDecoder, *const SDecodingParam) -> c_long,
    uninitialize: unsafe extern "C" fn(*mut ISVCDecoder) -> c_long,
    decode_frame_no_delay: unsafe extern "C" fn(
        *mut ISVCDecoder,
        *const c_uchar,
        c_int,
        *mut *mut c_uchar,
        *mut SBufferInfo,
    ) -> DECODING_STATE,
    flush_frame: unsafe extern "C" fn(
        *mut ISVCDecoder,
        *mut *mut c_uchar,
        *mut SBufferInfo,
    ) -> DECODING_STATE,
    set_option: unsafe extern "C" fn(*mut ISVCDecoder, c_int, *mut c_void) -> c_long,
}

/// An OpenH264 decoder instance. Destroyed (and uninitialized, if it was
/// initialized) when dropped.
struct RawDecoder {
    decoder: NonNull<ISVCDecoder>,
    table: DecoderTable,
    initialized: bool,
}

// SAFETY: as for `RawEncoder`: a heap object without thread affinity, used
// by one owner at a time through `&mut self`.
#[allow(unsafe_code)]
unsafe impl Send for RawDecoder {}

impl RawDecoder {
    /// `WelsCreateDecoder` and `Initialize` with the parameters of
    /// `OpenH264Decoder::init`.
    fn open() -> Result<Self, CreateError> {
        let mut decoder: *mut ISVCDecoder = core::ptr::null_mut();
        // SAFETY: `decoder` is valid to write the new instance to.
        #[allow(unsafe_code)]
        let result = unsafe { APILoader::WelsCreateDecoder(&raw mut decoder) };
        let decoder = NonNull::new(decoder)
            .filter(|_| result == 0)
            .ok_or(CreateError::Backend(failure(
                "WelsCreateDecoder",
                from_c_long(result),
            )))?;
        // SAFETY: as in `RawEncoder::create`: the first field of the
        // instance points to its static table.
        #[allow(unsafe_code)]
        let vtbl = unsafe { **decoder.as_ptr() };
        let (
            Some(initialize),
            Some(uninitialize),
            Some(decode_frame_no_delay),
            Some(flush_frame),
            Some(set_option),
        ) = (
            vtbl.Initialize,
            vtbl.Uninitialize,
            vtbl.DecodeFrameNoDelay,
            vtbl.FlushFrame,
            vtbl.SetOption,
        )
        else {
            // SAFETY: `decoder` came from `WelsCreateDecoder` and is not
            // used again.
            #[allow(unsafe_code)]
            unsafe {
                APILoader::WelsDestroyDecoder(decoder.as_ptr());
            }
            return Err(failure("ISVCDecoderVtbl", MISSING_ENTRY).into());
        };
        let mut this = Self {
            decoder,
            table: DecoderTable {
                initialize,
                uninitialize,
                decode_frame_no_delay,
                flush_frame,
                set_option,
            },
            initialized: false,
        };
        let mut params = SDecodingParam::default();
        params.sVideoProperty.eVideoBsType = VIDEO_BITSTREAM_AVC;
        params.eEcActiveIdc = ERROR_CON_SLICE_COPY;
        // SAFETY: `this.decoder` is a live instance and `params` is valid to
        // read from for the duration of the call.
        #[allow(unsafe_code)]
        let result = unsafe { (this.table.initialize)(this.decoder.as_ptr(), &params) };
        if result != c_long::from(cmResultSuccess) {
            return Err(failure("Initialize", from_c_long(result)).into());
        }
        this.initialized = true;
        let mut quiet: c_int = WELS_LOG_QUIET as c_int;
        // SAFETY: the trace level option takes an `int`, which `quiet` is,
        // valid for the duration of the call.
        #[allow(unsafe_code)]
        unsafe {
            (this.table.set_option)(
                this.decoder.as_ptr(),
                DECODER_OPTION_TRACE_LEVEL,
                (&raw mut quiet).cast(),
            );
        }
        Ok(this)
    }

    /// `DecodeFrameNoDelay`. Returns the decoding state and the picture,
    /// if one is ready, copied out.
    fn decode(&mut self, data: &[u8]) -> (DECODING_STATE, Option<Result<I420Frame, ()>>) {
        let Ok(len) = c_int::try_from(data.len()) else {
            return (dsBitstreamError, None);
        };
        let mut planes: [*mut c_uchar; 3] = [core::ptr::null_mut(); 3];
        let mut info = SBufferInfo::default();
        // SAFETY: `self.decoder` is a live, initialized instance; `data` is
        // `len` readable bytes that OpenH264 only reads (it copies what it
        // keeps); `planes` and `info` are valid to write to.
        #[allow(unsafe_code)]
        let state = unsafe {
            (self.table.decode_frame_no_delay)(
                self.decoder.as_ptr(),
                data.as_ptr(),
                len,
                planes.as_mut_ptr(),
                &raw mut info,
            )
        };
        (state, picture(&planes, &info))
    }

    /// `FlushFrame`.
    fn flush(&mut self) -> (DECODING_STATE, Option<Result<I420Frame, ()>>) {
        let mut planes: [*mut c_uchar; 3] = [core::ptr::null_mut(); 3];
        let mut info = SBufferInfo::default();
        // SAFETY: `self.decoder` is a live, initialized instance; `planes`
        // and `info` are valid to write to.
        #[allow(unsafe_code)]
        let state = unsafe {
            (self.table.flush_frame)(self.decoder.as_ptr(), planes.as_mut_ptr(), &raw mut info)
        };
        (state, picture(&planes, &info))
    }
}

impl Drop for RawDecoder {
    fn drop(&mut self) {
        // SAFETY: `self.decoder` came from `WelsCreateDecoder` and is
        // released here once.
        #[allow(unsafe_code)]
        unsafe {
            if self.initialized {
                (self.table.uninitialize)(self.decoder.as_ptr());
            }
            APILoader::WelsDestroyDecoder(self.decoder.as_ptr());
        }
    }
}

/// The picture a decode or flush call made ready, copied out; `None` when
/// none is ready, `Err` when OpenH264 described it inconsistently.
fn picture(planes: &[*mut c_uchar; 3], info: &SBufferInfo) -> Option<Result<I420Frame, ()>> {
    if info.iBufferStatus != 1 || planes.iter().any(|plane| plane.is_null()) {
        return None;
    }
    // SAFETY: with `iBufferStatus == 1` OpenH264 has filled the system
    // buffer member of the union (the only member).
    #[allow(unsafe_code)]
    let buffer = unsafe { info.UsrData.sSystemBuffer };
    let checked = || -> Option<I420Frame> {
        let width = u32::try_from(buffer.iWidth).ok().filter(|w| *w != 0)?;
        let height = u32::try_from(buffer.iHeight).ok().filter(|h| *h != 0)?;
        if u64::from(width) * u64::from(height) > u64::from(MAX_FRAME_PIXELS) {
            return None;
        }
        let y_stride = usize::try_from(buffer.iStride[0]).ok()?;
        let uv_stride = usize::try_from(buffer.iStride[1]).ok()?;
        let (chroma_width, chroma_height) = (width.div_ceil(2), height.div_ceil(2));
        if y_stride < width as usize || uv_stride < chroma_width as usize {
            return None;
        }
        let plane_len = |stride: usize, row_len: u32, rows: u32| {
            stride * (rows as usize - 1) + row_len as usize
        };
        // SAFETY: with a picture ready, `planes[0]` points to `iHeight`
        // rows of `iStride[0]` bytes whose first `iWidth` are samples, and
        // `planes[1]` and `planes[2]` to `(iHeight + 1) / 2` rows of
        // `iStride[1]` bytes; the strides were checked to cover a row, so
        // each length stays inside its plane. The planes stay valid until
        // the next call into the decoder, which cannot happen while these
        // borrows live.
        #[allow(unsafe_code)]
        let (y, u, v) = unsafe {
            (
                core::slice::from_raw_parts(planes[0], plane_len(y_stride, width, height)),
                core::slice::from_raw_parts(
                    planes[1],
                    plane_len(uv_stride, chroma_width, chroma_height),
                ),
                core::slice::from_raw_parts(
                    planes[2],
                    plane_len(uv_stride, chroma_width, chroma_height),
                ),
            )
        };
        I420Frame::from_planes(width, height, y, y_stride, u, v, uv_stride).ok()
    };
    Some(checked().ok_or(()))
}

/// The software H.264 decoder (`OpenH264Decoder`). See the
/// [module documentation](self).
///
/// It outputs [`Surface::I420`] frames, at most one per access unit, and
/// holds none between calls, so it needs no queue.
pub struct OpenH264Decoder {
    decoder: RawDecoder,
    /// An access unit failed since the last clean IDR, so the decoder's
    /// state may hold the remains of a broken picture.
    damaged: bool,
}

/// Whether the decoder is to be made anew before decoding `data`: an
/// earlier access unit failed (`damaged`) and this one carries an IDR
/// picture, from which a fresh decoder starts cleanly.
///
/// This is new. OpenH264 conceals the damage of a broken access unit when
/// the next one arrives and reports it in that call, so the keyframe the
/// pipeline asked for would itself come back as an error and a second
/// keyframe would be needed. Starting the keyframe on a fresh decoder
/// makes the first one enough.
#[must_use]
pub fn restart_before(damaged: bool, data: &[u8]) -> bool {
    damaged
        && crate::bitstream::annexb::nal_units(data).any(|nal| {
            nal.first()
                .is_some_and(|header| crate::bitstream::annexb::h264_nal_type(*header) == 5)
        })
}

impl OpenH264Decoder {
    /// Makes a decoder (`OpenH264Decoder::init`). The size in the
    /// configuration is not used: the decoder follows the bitstream.
    ///
    /// # Errors
    ///
    /// [`CreateError::UnsupportedCodec`] when the codec is not H.264;
    /// [`CreateError::Config`] for an invalid announced size;
    /// [`CreateError::Backend`] when OpenH264 cannot start.
    pub fn new(config: &DecoderConfig) -> Result<Self, CreateError> {
        if config.codec != Codec::H264 {
            return Err(CreateError::UnsupportedCodec {
                backend: Backend::OpenH264,
                codec: config.codec,
            });
        }
        config.validate()?;
        Ok(Self {
            decoder: RawDecoder::open()?,
            damaged: false,
        })
    }

    /// Decodes `data` on the current decoder.
    fn decode_data(
        &mut self,
        data: &[u8],
        timestamp: i64,
    ) -> Result<Option<GpuFrame>, DecodeError> {
        let (state, mut picture) = self.decoder.decode(data);
        if let Some(failure) = decoding_state_error(state) {
            return Err(DecodeError::Corrupt(failure));
        }
        if picture.is_none() && state == dsErrorFree {
            // OpenH264 holds a picture back while a later one could come
            // before it in display order, which it assumes of every stream
            // above the baseline profile that does not say otherwise:
            // NVENC's H.264 came out one picture late, each under the time
            // of the unit after it. No encoder of Parties reorders (none
            // makes B-frames), so the picture of this unit is the one that
            // is held, and it is taken out now.
            let (flushed, held) = self.decoder.flush();
            if flushed == dsErrorFree {
                picture = held;
            }
        }
        match picture {
            None => Ok(None),
            Some(Ok(picture)) => Ok(Some(GpuFrame::from_i420(picture, timestamp))),
            Some(Err(())) => Err(malformed_picture()),
        }
    }
}

/// The error for a picture OpenH264 described inconsistently.
const fn malformed_picture() -> DecodeError {
    DecodeError::Corrupt(failure("DecodeFrameNoDelay", dsBitstreamError as i64))
}

impl VideoDecoder for OpenH264Decoder {
    fn decode(&mut self, frame: &EncodedFrame) -> Result<Option<GpuFrame>, DecodeError> {
        if frame.codec != Codec::H264 {
            return Err(DecodeError::WrongCodec {
                expected: Codec::H264,
                got: frame.codec,
            });
        }
        if frame.data.len() > MAX_ENCODED_FRAME_BYTES {
            return Err(DecodeError::FrameTooLarge {
                len: frame.data.len(),
                max: MAX_ENCODED_FRAME_BYTES,
            });
        }
        if frame.data.is_empty() {
            // OpenH264 reads an empty buffer as the end of the stream.
            return Err(malformed_picture());
        }
        if restart_before(self.damaged, &frame.data) {
            // On failure the old decoder stays, still marked damaged.
            self.decoder = RawDecoder::open().map_err(|_| malformed_picture())?;
            self.damaged = false;
        }
        let result = self.decode_data(&frame.data, frame.timestamp);
        if result.is_err() {
            self.damaged = true;
        }
        result
    }

    fn flush(&mut self) -> Result<Option<GpuFrame>, DecodeError> {
        let (state, picture) = self.decoder.flush();
        if state != dsErrorFree {
            return Ok(None);
        }
        match picture {
            None => Ok(None),
            Some(Ok(picture)) => Ok(Some(GpuFrame::from_i420(picture, 0))),
            Some(Err(())) => Err(malformed_picture()),
        }
    }

    fn info(&self) -> DecoderInfo {
        DecoderInfo {
            backend: Backend::OpenH264,
            codec: Codec::H264,
        }
    }
}

impl core::fmt::Debug for OpenH264Decoder {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("OpenH264Decoder").finish_non_exhaustive()
    }
}

/// Makes [`OpenH264Encoder`]s for the [`Registry`](crate::registry::Registry).
#[derive(Clone, Copy, Debug, Default)]
pub struct OpenH264EncoderFactory;

impl EncoderFactory for OpenH264EncoderFactory {
    fn backend(&self) -> Backend {
        Backend::OpenH264
    }

    fn codecs(&self) -> Option<CodecSet> {
        Some(CodecSet::of(Codec::H264))
    }

    fn create(
        &self,
        config: &EncoderConfig,
        codec: Codec,
    ) -> Result<Box<dyn crate::encoder::VideoEncoder>, CreateError> {
        if codec != Codec::H264 {
            return Err(CreateError::UnsupportedCodec {
                backend: Backend::OpenH264,
                codec,
            });
        }
        Ok(Box::new(OpenH264Encoder::new(config)?))
    }
}

/// Makes [`OpenH264Decoder`]s for the [`Registry`](crate::registry::Registry).
#[derive(Clone, Copy, Debug, Default)]
pub struct OpenH264DecoderFactory;

impl DecoderFactory for OpenH264DecoderFactory {
    fn backend(&self) -> Backend {
        Backend::OpenH264
    }

    fn codecs(&self) -> Option<CodecSet> {
        Some(CodecSet::of(Codec::H264))
    }

    fn create(&self, config: &DecoderConfig) -> Result<Box<dyn VideoDecoder>, CreateError> {
        Ok(Box::new(OpenH264Decoder::new(config)?))
    }
}
