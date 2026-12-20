//! What an encoder is configured with, and how that becomes the SDK's
//! structures.
//!
//! The safe configuration covers low-latency streaming, the way the C++
//! encoder of Parties sets NVENC up: a preset and a tuning, constant bitrate
//! with an explicit buffer, no B-frames, headers repeated with every
//! keyframe, and either a keyframe interval or intra refresh. Three things
//! are not the C++'s, each for a measured reason: a single-pass rate
//! control with spatial adaptive quantisation
//! ([`EncoderConfig::low_latency`]), and the colours of the stream said in
//! it (BT.709 in the studio range). [`EncoderConfig::apply`] is a pure
//! function over the raw configuration, so it is tested without a GPU.

use crate::Guid;
use crate::codec::Codec;
use crate::error::{Error, Result};
use crate::sys::nvenc as sys;

/// The pixel layout of an encoder input.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BufferFormat {
    /// 4:2:0, 8 bits: a luma plane, then one plane of interleaved U and V.
    Nv12,
    /// 4:2:0, 8 bits, planar: Y, V, U.
    Yv12,
    /// 4:2:0, 8 bits, planar: Y, U, V.
    Iyuv,
    /// 4:4:4, 8 bits, planar.
    Yuv444,
    /// 4:2:0, 10 bits in 16-bit samples, semi-planar.
    Yuv420P10,
    /// 4:4:4, 10 bits in 16-bit samples, planar.
    Yuv444P10,
    /// Packed 8-bit BGRA in memory order (`DXGI_FORMAT_B8G8R8A8_UNORM`).
    Argb,
    /// Packed 10-bit A2R10G10B10.
    Argb10,
    /// Packed 8-bit AYUV.
    Ayuv,
    /// Packed 8-bit RGBA in memory order (`DXGI_FORMAT_R8G8B8A8_UNORM`).
    Abgr,
    /// Packed 10-bit A2B10G10R10.
    Abgr10,
    /// 4:2:2, 8 bits, semi-planar.
    Nv16,
    /// 4:2:2, 10 bits in 16-bit samples, semi-planar.
    P210,
}

impl BufferFormat {
    /// Every format the header defines for input pictures.
    pub const ALL: [BufferFormat; 13] = [
        BufferFormat::Nv12,
        BufferFormat::Yv12,
        BufferFormat::Iyuv,
        BufferFormat::Yuv444,
        BufferFormat::Yuv420P10,
        BufferFormat::Yuv444P10,
        BufferFormat::Argb,
        BufferFormat::Argb10,
        BufferFormat::Ayuv,
        BufferFormat::Abgr,
        BufferFormat::Abgr10,
        BufferFormat::Nv16,
        BufferFormat::P210,
    ];

    pub(crate) const fn raw(self) -> sys::NV_ENC_BUFFER_FORMAT {
        match self {
            BufferFormat::Nv12 => sys::NV_ENC_BUFFER_FORMAT_NV12,
            BufferFormat::Yv12 => sys::NV_ENC_BUFFER_FORMAT_YV12,
            BufferFormat::Iyuv => sys::NV_ENC_BUFFER_FORMAT_IYUV,
            BufferFormat::Yuv444 => sys::NV_ENC_BUFFER_FORMAT_YUV444,
            BufferFormat::Yuv420P10 => sys::NV_ENC_BUFFER_FORMAT_YUV420_10BIT,
            BufferFormat::Yuv444P10 => sys::NV_ENC_BUFFER_FORMAT_YUV444_10BIT,
            BufferFormat::Argb => sys::NV_ENC_BUFFER_FORMAT_ARGB,
            BufferFormat::Argb10 => sys::NV_ENC_BUFFER_FORMAT_ARGB10,
            BufferFormat::Ayuv => sys::NV_ENC_BUFFER_FORMAT_AYUV,
            BufferFormat::Abgr => sys::NV_ENC_BUFFER_FORMAT_ABGR,
            BufferFormat::Abgr10 => sys::NV_ENC_BUFFER_FORMAT_ABGR10,
            BufferFormat::Nv16 => sys::NV_ENC_BUFFER_FORMAT_NV16,
            BufferFormat::P210 => sys::NV_ENC_BUFFER_FORMAT_P210,
        }
    }

    pub(crate) fn from_raw(raw: sys::NV_ENC_BUFFER_FORMAT) -> Option<Self> {
        BufferFormat::ALL
            .into_iter()
            .find(|format| format.raw() == raw)
    }

    /// How many bytes a locked system-memory buffer of this format spans
    /// for a picture of `height` rows at `pitch` bytes a row, for the
    /// formats this crate lets a caller write: NV12 and the two packed
    /// 8-bit RGB layouts. `None` for the others, and on overflow.
    pub(crate) fn locked_len(self, pitch: usize, height: usize) -> Option<usize> {
        match self {
            // The chroma plane has half the rows at the same pitch.
            BufferFormat::Nv12 => pitch
                .checked_mul(height)?
                .checked_add(pitch.checked_mul(height / 2)?),
            BufferFormat::Argb | BufferFormat::Abgr => pitch.checked_mul(height),
            _ => None,
        }
    }
}

/// The speed and quality trade-off, from fastest (`P1`) to best (`P7`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Preset {
    /// Fastest.
    P1,
    /// Faster.
    P2,
    /// Fast.
    P3,
    /// Medium: what the C++ encoder uses.
    P4,
    /// Slow.
    P5,
    /// Slower.
    P6,
    /// Slowest, best quality.
    P7,
}

impl Preset {
    /// The GUID the encoder knows the preset by.
    #[must_use]
    pub const fn guid(self) -> Guid {
        match self {
            Preset::P1 => sys::NV_ENC_PRESET_P1_GUID,
            Preset::P2 => sys::NV_ENC_PRESET_P2_GUID,
            Preset::P3 => sys::NV_ENC_PRESET_P3_GUID,
            Preset::P4 => sys::NV_ENC_PRESET_P4_GUID,
            Preset::P5 => sys::NV_ENC_PRESET_P5_GUID,
            Preset::P6 => sys::NV_ENC_PRESET_P6_GUID,
            Preset::P7 => sys::NV_ENC_PRESET_P7_GUID,
        }
    }
}

/// What the preset is tuned for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Tuning {
    /// Offline quality.
    HighQuality,
    /// Low latency.
    LowLatency,
    /// The lowest latency: NVIDIA's setting for constant-bitrate streaming
    /// with a buffer of about a frame.
    UltraLowLatency,
    /// Lossless.
    Lossless,
}

impl Tuning {
    pub(crate) const fn raw(self) -> sys::NV_ENC_TUNING_INFO {
        match self {
            Tuning::HighQuality => sys::NV_ENC_TUNING_INFO_HIGH_QUALITY,
            Tuning::LowLatency => sys::NV_ENC_TUNING_INFO_LOW_LATENCY,
            Tuning::UltraLowLatency => sys::NV_ENC_TUNING_INFO_ULTRA_LOW_LATENCY,
            Tuning::Lossless => sys::NV_ENC_TUNING_INFO_LOSSLESS,
        }
    }
}

/// Whether the rate control looks at a picture before it encodes it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MultiPass {
    /// One pass.
    Disabled,
    /// A first pass at a quarter of the resolution. It lets the rate
    /// control size a keyframe inside a small buffer instead of
    /// overshooting and recovering; this is what the C++ encoder uses.
    QuarterResolution,
    /// A first pass at full resolution.
    FullResolution,
}

impl MultiPass {
    const fn raw(self) -> sys::NV_ENC_MULTI_PASS {
        match self {
            MultiPass::Disabled => sys::NV_ENC_MULTI_PASS_DISABLED,
            MultiPass::QuarterResolution => sys::NV_ENC_TWO_PASS_QUARTER_RESOLUTION,
            MultiPass::FullResolution => sys::NV_ENC_TWO_PASS_FULL_RESOLUTION,
        }
    }
}

/// Constant bitrate with its buffer (the VBV, or HRD buffer).
///
/// The encoder never lets the buffer overflow, so its size bounds how many
/// bits a single frame, a keyframe included, may take: a buffer of two
/// frame intervals keeps every frame within two frame intervals of link
/// time. Filler data stays off: the rate is a ceiling, not a floor.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ConstantBitrate {
    /// The target, and the peak, in bits per second.
    pub bitrate: u32,
    /// The size of the buffer, in bits.
    pub buffer_bits: u32,
    /// How full the buffer is before the first frame, in bits.
    pub initial_bits: u32,
}

impl ConstantBitrate {
    /// A buffer that holds `frames` frame intervals at `bitrate`, and never
    /// less than `floor_bits`; it starts full.
    ///
    /// A frame rate of zero is treated as 30, as the C++ rate control does.
    #[must_use]
    pub fn with_buffer_of_frames(
        bitrate: u32,
        frame_rate: FrameRate,
        frames: u32,
        floor_bits: u32,
    ) -> Self {
        let (numerator, denominator) = if frame_rate.numerator == 0 || frame_rate.denominator == 0 {
            (30, 1)
        } else {
            (frame_rate.numerator, frame_rate.denominator)
        };
        // bits per frame = bitrate / (numerator / denominator)
        let per_frame = u64::from(bitrate) * u64::from(denominator) / u64::from(numerator);
        let buffer = per_frame.saturating_mul(u64::from(frames));
        let buffer = u32::try_from(buffer).unwrap_or(u32::MAX).max(floor_bits);
        Self {
            bitrate,
            buffer_bits: buffer,
            initial_bits: buffer,
        }
    }
}

/// Frames per second, as a fraction.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct FrameRate {
    /// Frames.
    pub numerator: u32,
    /// Per this many seconds.
    pub denominator: u32,
}

impl FrameRate {
    /// A whole number of frames per second.
    #[must_use]
    pub const fn fps(frames_per_second: u32) -> Self {
        Self {
            numerator: frames_per_second,
            denominator: 1,
        }
    }
}

/// How a viewer that joins late, or lost a frame, gets a clean picture.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Refresh {
    /// A keyframe every `frames` frames, and whenever one is asked for.
    KeyframeInterval {
        /// The distance between keyframes, in frames. At least one.
        frames: u32,
    },
    /// Keyframes only when asked for.
    OnDemand,
    /// No periodic keyframes: a band of intra-coded blocks sweeps across
    /// the picture instead, so the bitrate stays flat. A keyframe can still
    /// be forced.
    IntraRefresh {
        /// A new sweep starts every this many frames.
        period: u32,
        /// A sweep takes this many frames. Less than `period`.
        frames: u32,
    },
}

/// The configuration of an encoder session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EncoderConfig {
    /// The codec.
    pub codec: Codec,
    /// The width of the coded picture, in pixels.
    pub width: u32,
    /// The height of the coded picture, in pixels.
    pub height: u32,
    /// The frame rate the rate control assumes.
    pub frame_rate: FrameRate,
    /// The preset.
    pub preset: Preset,
    /// The tuning.
    pub tuning: Tuning,
    /// A tuning to fall back to when the driver refuses [`tuning`] for this
    /// codec. The C++ encoder falls back from ultra-low latency to low
    /// latency.
    ///
    /// [`tuning`]: EncoderConfig::tuning
    pub fallback_tuning: Option<Tuning>,
    /// The rate control.
    pub rate_control: ConstantBitrate,
    /// The first pass of the rate control.
    pub multi_pass: MultiPass,
    /// Spatial adaptive quantisation (`enableAQ`, strength chosen by the
    /// driver): flat parts of a picture are coded finer and busy parts
    /// coarser, for the same bitrate.
    pub spatial_aq: bool,
    /// Periodic keyframes, or intra refresh.
    pub refresh: Refresh,
    /// Whether the stream headers (SPS and PPS, or the AV1 sequence header)
    /// are repeated with every keyframe, so that a decoder can start at any
    /// of them.
    pub repeat_headers: bool,
}

/// The largest width and height the configuration accepts before asking the
/// driver, which has its own, smaller limit per codec
/// ([`EncodeCapabilities`](super::EncodeCapabilities)).
pub const MAX_DIMENSION: u32 = 16_384;

impl EncoderConfig {
    /// The configuration for a live stream: preset P4, ultra-low-latency
    /// tuning with low latency as the fallback, constant bitrate, headers
    /// with every keyframe, and a keyframe every `keyframe_interval`
    /// frames, as the C++ encoder; and, unlike it, one pass of rate control
    /// with spatial adaptive quantisation.
    ///
    /// The C++ ran a first pass at quarter resolution without adaptive
    /// quantisation. Measured on an RTX 5090 (2026-12-20) with the scene
    /// of `parties-video`'s `gpu_share_path` test: a 1986x1080 window with
    /// a flat dark side bar next to a picture that takes every bit, at
    /// 8 Mbit/s and 60 frames per second, without and with text in the
    /// side bar. "Off" is the largest share, in any frame after the first
    /// second, of the chroma samples of the flat colour within 64 pixels
    /// of something else that are more than 3 steps wrong:
    ///
    /// | | Quarter pass, no AQ | One pass, spatial AQ |
    /// |---|---|---|
    /// | AV1: off | 2.80 % and 3.31 % | 1.03 % and 1.31 % |
    /// | H.265: off | 1.05 % and 3.85 % | 0.27 % and 0.57 % |
    /// | H.264: off | 1.50 % and 2.56 % | 0.09 % and 0.11 % |
    /// | AV1: bitrate reached of 8000 kbit/s | 8000 and 7999 | 8004 and 8003 |
    /// | H.265: the same | 1882 and 1858 | 7804 and 7794 |
    /// | H.264: the same | 7373 and 7351 | 7708 and 7744 |
    /// | Mean luma error of the busy part, AV1 / H.265 / H.264 | 9.0 / 7.9 / 10.1 | 8.8 / 2.0 / 10.3 |
    ///
    /// The damage of the first column does not heal: a keyframe has to
    /// fit two frame intervals of bits, what it gets wrong in the chroma
    /// of a flat part stays while the part stands still (the next keyframe
    /// is two minutes away), and it shows as a fine regular pattern of
    /// coloured dots on a dark flat colour. And the quarter pass made
    /// H.265 use a quarter of its bitrate on this picture. Tried and
    /// without effect on the pattern: a longer buffer of the rate control
    /// short of one that overshoots the bitrate, temporal adaptive
    /// quantisation, intra refresh, chroma quantiser offsets, the
    /// low-latency and high-quality tunings, presets P2 and P6, and a
    /// first pass at full resolution (worse).
    #[must_use]
    pub fn low_latency(
        codec: Codec,
        width: u32,
        height: u32,
        frame_rate: FrameRate,
        rate_control: ConstantBitrate,
        keyframe_interval: u32,
    ) -> Self {
        Self {
            codec,
            width,
            height,
            frame_rate,
            preset: Preset::P4,
            tuning: Tuning::UltraLowLatency,
            fallback_tuning: Some(Tuning::LowLatency),
            rate_control,
            multi_pass: MultiPass::Disabled,
            spatial_aq: true,
            refresh: Refresh::KeyframeInterval {
                frames: keyframe_interval,
            },
            repeat_headers: true,
        }
    }

    /// Checks what can be checked without the driver.
    ///
    /// # Errors
    ///
    /// [`Error::InvalidArgument`] with the field that is wrong.
    pub fn validate(&self) -> Result<()> {
        if self.width == 0 || self.height == 0 {
            return Err(Error::InvalidArgument("width and height must not be zero"));
        }
        if self.width > MAX_DIMENSION || self.height > MAX_DIMENSION {
            return Err(Error::InvalidArgument(
                "width or height is larger than MAX_DIMENSION",
            ));
        }
        if self.frame_rate.numerator == 0 || self.frame_rate.denominator == 0 {
            return Err(Error::InvalidArgument("the frame rate must not be zero"));
        }
        validate_rate(&self.rate_control)?;
        match self.refresh {
            Refresh::KeyframeInterval { frames: 0 } => Err(Error::InvalidArgument(
                "the keyframe interval must be at least one frame",
            )),
            Refresh::IntraRefresh { period, frames } if frames == 0 || frames >= period => Err(
                Error::InvalidArgument("an intra refresh sweep must be shorter than its period"),
            ),
            _ => Ok(()),
        }
    }

    /// Writes the configuration over the preset configuration the driver
    /// returned for [`codec`](EncoderConfig::codec).
    ///
    /// Everything the function does not touch keeps the value of the
    /// preset.
    pub(crate) fn apply(&self, raw: &mut sys::NV_ENC_CONFIG) {
        raw.version = sys::NVCODEC_NV_ENC_CONFIG_VER;
        apply_rate(&self.rate_control, &mut raw.rcParams);
        raw.rcParams.multiPass = self.multi_pass.raw();
        // The strength is the driver's choice (0), which follows the
        // picture; a fixed strength of 15 measured the same. Temporal
        // adaptive quantisation stays as the preset has it (off): it
        // changed nothing in the measurement of `low_latency`.
        raw.rcParams.set_enableAQ(u32::from(self.spatial_aq));
        raw.rcParams.set_aqStrength(0);
        // Reference pictures only in the past: nothing is held back, every
        // input picture produces its bitstream at once.
        raw.frameIntervalP = 1;
        raw.rcParams.lookaheadDepth = 0;
        raw.rcParams.set_enableLookahead(0);

        let (gop_length, intra_refresh) = match self.refresh {
            Refresh::KeyframeInterval { frames } => (frames, None),
            Refresh::OnDemand => (sys::NVENC_INFINITE_GOPLENGTH, None),
            Refresh::IntraRefresh { period, frames } => {
                (sys::NVENC_INFINITE_GOPLENGTH, Some((period, frames)))
            }
        };
        raw.gopLength = gop_length;
        let repeat = u32::from(self.repeat_headers);
        let (refresh_on, refresh_period, refresh_frames) = match intra_refresh {
            Some((period, frames)) => (1, period, frames),
            None => (0, 0, 0),
        };

        // The IDR period is set and not left to "same as the GOP length":
        // every GOP boundary is then a keyframe a late viewer can start
        // from. Filler data stays off (AV1 has no such switch).
        match self.codec {
            Codec::H264 => {
                // SAFETY: the union member read and written is the one the
                // driver filled for this codec; all members are plain data.
                let codec = unsafe { &mut raw.encodeCodecConfig.h264Config };
                codec.set_repeatSPSPPS(repeat);
                codec.idrPeriod = gop_length;
                codec.set_enableFillerDataInsertion(0);
                codec.set_enableIntraRefresh(refresh_on);
                codec.intraRefreshPeriod = refresh_period;
                codec.intraRefreshCnt = refresh_frames;
                apply_colour(&mut codec.h264VUIParameters);
            }
            Codec::Hevc => {
                // SAFETY: as above.
                let codec = unsafe { &mut raw.encodeCodecConfig.hevcConfig };
                codec.set_repeatSPSPPS(repeat);
                codec.idrPeriod = gop_length;
                codec.set_enableFillerDataInsertion(0);
                codec.set_enableIntraRefresh(refresh_on);
                codec.intraRefreshPeriod = refresh_period;
                codec.intraRefreshCnt = refresh_frames;
                apply_colour(&mut codec.hevcVUIParameters);
            }
            Codec::Av1 => {
                // SAFETY: as above.
                let codec = unsafe { &mut raw.encodeCodecConfig.av1Config };
                codec.set_repeatSeqHdr(repeat);
                codec.idrPeriod = gop_length;
                codec.set_enableIntraRefresh(refresh_on);
                codec.intraRefreshPeriod = refresh_period;
                codec.intraRefreshCnt = refresh_frames;
                codec.colorPrimaries = sys::NV_ENC_VUI_COLOR_PRIMARIES_BT709;
                codec.transferCharacteristics = sys::NV_ENC_VUI_TRANSFER_CHARACTERISTIC_BT709;
                codec.matrixCoefficients = sys::NV_ENC_VUI_MATRIX_COEFFS_BT709;
                codec.colorRange = COLOUR_RANGE_LIMITED;
            }
        }
    }
}

/// `colorRange` of AV1 and `videoFullRangeFlag` of H.264 and H.265 for the
/// studio range: luma 16 to 235, chroma 16 to 240.
const COLOUR_RANGE_LIMITED: u32 = 0;

/// Writes the colour of every stream: BT.709 in the studio range.
///
/// The driver converts an RGB input picture with the matrix the stream
/// signals, and a stream that signals none gets one chosen by its size:
/// BT.601 up to 720 columns, BT.709 above (measured on an RTX 5090,
/// 2026-12-20: 642x362 came out as BT.601, 854x480 and larger as BT.709).
/// A viewer converts every stream back with one matrix, so a small picture
/// (a camera, a small window) had its colours shifted. Signalled, the
/// matrix is the same at every size, and a decoder that reads the
/// description is told the truth.
const fn apply_colour(vui: &mut sys::NV_ENC_CONFIG_H264_VUI_PARAMETERS) {
    vui.videoSignalTypePresentFlag = 1;
    vui.videoFormat = sys::NV_ENC_VUI_VIDEO_FORMAT_UNSPECIFIED;
    vui.videoFullRangeFlag = COLOUR_RANGE_LIMITED;
    vui.colourDescriptionPresentFlag = 1;
    vui.colourPrimaries = sys::NV_ENC_VUI_COLOR_PRIMARIES_BT709;
    vui.transferCharacteristics = sys::NV_ENC_VUI_TRANSFER_CHARACTERISTIC_BT709;
    vui.colourMatrix = sys::NV_ENC_VUI_MATRIX_COEFFS_BT709;
}

/// Checks a rate control without the driver.
pub(crate) fn validate_rate(rate: &ConstantBitrate) -> Result<()> {
    if rate.bitrate == 0 {
        return Err(Error::InvalidArgument("the bitrate must not be zero"));
    }
    if rate.buffer_bits == 0 {
        return Err(Error::InvalidArgument(
            "the rate control buffer must not be empty",
        ));
    }
    if rate.initial_bits > rate.buffer_bits {
        return Err(Error::InvalidArgument(
            "the buffer cannot start fuller than its size",
        ));
    }
    Ok(())
}

/// Writes a constant-bitrate rate control. Used at initialisation and for
/// every bitrate change.
pub(crate) fn apply_rate(rate: &ConstantBitrate, raw: &mut sys::NV_ENC_RC_PARAMS) {
    raw.rateControlMode = sys::NV_ENC_PARAMS_RC_CBR;
    raw.averageBitRate = rate.bitrate;
    raw.maxBitRate = rate.bitrate;
    raw.vbvBufferSize = rate.buffer_bits;
    raw.vbvInitialDelay = rate.initial_bits;
    raw.set_enableMinQP(0);
    raw.set_enableMaxQP(0);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The stream says BT.709 in the studio range.
    fn assert_bt709(vui: &sys::NV_ENC_CONFIG_H264_VUI_PARAMETERS) {
        assert_eq!(vui.videoSignalTypePresentFlag, 1);
        assert_eq!(vui.videoFullRangeFlag, 0);
        assert_eq!(vui.colourDescriptionPresentFlag, 1);
        assert_eq!(vui.colourPrimaries, 1);
        assert_eq!(vui.transferCharacteristics, 1);
        assert_eq!(vui.colourMatrix, 1);
    }

    fn config(codec: Codec) -> EncoderConfig {
        let frame_rate = FrameRate::fps(60);
        EncoderConfig::low_latency(
            codec,
            1920,
            1080,
            frame_rate,
            ConstantBitrate::with_buffer_of_frames(6_000_000, frame_rate, 2, 50_000),
            60 * 120,
        )
    }

    #[test]
    fn the_buffer_holds_the_asked_number_of_frame_intervals() {
        let rate = ConstantBitrate::with_buffer_of_frames(6_000_000, FrameRate::fps(60), 2, 50_000);
        assert_eq!(
            rate,
            ConstantBitrate {
                bitrate: 6_000_000,
                buffer_bits: 200_000,
                initial_bits: 200_000
            }
        );
        // The floor wins at low bitrates and high frame rates.
        let low = ConstantBitrate::with_buffer_of_frames(300_000, FrameRate::fps(60), 2, 50_000);
        assert_eq!(low.buffer_bits, 50_000);
        // A fractional frame rate: 30000/1001.
        let ntsc = ConstantBitrate::with_buffer_of_frames(
            3_000_000,
            FrameRate {
                numerator: 30_000,
                denominator: 1001,
            },
            2,
            0,
        );
        assert_eq!(ntsc.buffer_bits, 200_200);
        // A frame rate of zero counts as 30, and nothing overflows.
        let zero = ConstantBitrate::with_buffer_of_frames(u32::MAX, FrameRate::fps(0), u32::MAX, 0);
        assert_eq!(zero.buffer_bits, u32::MAX);
    }

    #[test]
    fn the_low_latency_configuration_is_set_field_by_field() {
        for codec in Codec::ALL {
            let config = config(codec);
            config.validate().expect("valid");
            assert_eq!(config.preset, Preset::P4);
            assert_eq!(config.tuning, Tuning::UltraLowLatency);
            assert_eq!(config.fallback_tuning, Some(Tuning::LowLatency));

            // A preset that would hold frames back, to see it overridden.
            let mut raw = sys::NV_ENC_CONFIG {
                frameIntervalP: 3,
                ..Default::default()
            };
            raw.rcParams.lookaheadDepth = 8;
            raw.rcParams.set_enableLookahead(1);
            raw.rcParams.set_enableMinQP(1);
            config.apply(&mut raw);

            assert_eq!(raw.version, sys::NVCODEC_NV_ENC_CONFIG_VER);
            assert_eq!(raw.rcParams.rateControlMode, sys::NV_ENC_PARAMS_RC_CBR);
            assert_eq!(raw.rcParams.averageBitRate, 6_000_000);
            assert_eq!(raw.rcParams.maxBitRate, 6_000_000);
            assert_eq!(raw.rcParams.vbvBufferSize, 200_000);
            assert_eq!(raw.rcParams.vbvInitialDelay, 200_000);
            // One pass, with spatial adaptive quantisation at the driver's
            // strength: see `low_latency`.
            assert_eq!(raw.rcParams.multiPass, sys::NV_ENC_MULTI_PASS_DISABLED);
            assert_eq!(raw.rcParams.enableAQ(), 1);
            assert_eq!(raw.rcParams.aqStrength(), 0);
            assert_eq!(raw.rcParams.enableMinQP(), 0);
            assert_eq!(raw.rcParams.enableMaxQP(), 0);
            assert_eq!(raw.rcParams.enableLookahead(), 0);
            assert_eq!(raw.rcParams.lookaheadDepth, 0);
            assert_eq!(raw.frameIntervalP, 1);
            assert_eq!(raw.gopLength, 7200);

            // SAFETY: the member read is the one `apply` wrote for the codec.
            unsafe {
                match codec {
                    Codec::H264 => {
                        let codec = &raw.encodeCodecConfig.h264Config;
                        assert_eq!(codec.repeatSPSPPS(), 1);
                        assert_eq!(codec.idrPeriod, 7200);
                        assert_eq!(codec.enableFillerDataInsertion(), 0);
                        assert_eq!(codec.enableIntraRefresh(), 0);
                        assert_bt709(&codec.h264VUIParameters);
                    }
                    Codec::Hevc => {
                        let codec = &raw.encodeCodecConfig.hevcConfig;
                        assert_eq!(codec.repeatSPSPPS(), 1);
                        assert_eq!(codec.idrPeriod, 7200);
                        assert_eq!(codec.enableFillerDataInsertion(), 0);
                        assert_eq!(codec.enableIntraRefresh(), 0);
                        assert_bt709(&codec.hevcVUIParameters);
                    }
                    Codec::Av1 => {
                        let codec = &raw.encodeCodecConfig.av1Config;
                        assert_eq!(codec.repeatSeqHdr(), 1);
                        assert_eq!(codec.idrPeriod, 7200);
                        assert_eq!(codec.enableIntraRefresh(), 0);
                        // BT.709 in the studio range, at every size.
                        assert_eq!(codec.colorPrimaries, 1);
                        assert_eq!(codec.transferCharacteristics, 1);
                        assert_eq!(codec.matrixCoefficients, 1);
                        assert_eq!(codec.colorRange, 0);
                    }
                }
            }
        }
    }

    #[test]
    fn intra_refresh_replaces_periodic_keyframes() {
        for codec in Codec::ALL {
            let mut config = config(codec);
            config.refresh = Refresh::IntraRefresh {
                period: 120,
                frames: 30,
            };
            config.validate().expect("valid");
            let mut raw = sys::NV_ENC_CONFIG::default();
            config.apply(&mut raw);
            assert_eq!(raw.gopLength, sys::NVENC_INFINITE_GOPLENGTH);
            // SAFETY: the member read is the one `apply` wrote for the codec.
            let (on, period, frames, idr) = unsafe {
                match codec {
                    Codec::H264 => {
                        let c = &raw.encodeCodecConfig.h264Config;
                        (
                            c.enableIntraRefresh(),
                            c.intraRefreshPeriod,
                            c.intraRefreshCnt,
                            c.idrPeriod,
                        )
                    }
                    Codec::Hevc => {
                        let c = &raw.encodeCodecConfig.hevcConfig;
                        (
                            c.enableIntraRefresh(),
                            c.intraRefreshPeriod,
                            c.intraRefreshCnt,
                            c.idrPeriod,
                        )
                    }
                    Codec::Av1 => {
                        let c = &raw.encodeCodecConfig.av1Config;
                        (
                            c.enableIntraRefresh(),
                            c.intraRefreshPeriod,
                            c.intraRefreshCnt,
                            c.idrPeriod,
                        )
                    }
                }
            };
            assert_eq!(
                (on, period, frames, idr),
                (1, 120, 30, sys::NVENC_INFINITE_GOPLENGTH)
            );
        }

        let mut on_demand = config(Codec::H264);
        on_demand.refresh = Refresh::OnDemand;
        let mut raw = sys::NV_ENC_CONFIG::default();
        on_demand.apply(&mut raw);
        assert_eq!(raw.gopLength, sys::NVENC_INFINITE_GOPLENGTH);
    }

    #[test]
    fn a_configuration_the_driver_would_refuse_is_refused_first() {
        let valid = config(Codec::H264);
        let mut cases: Vec<EncoderConfig> = Vec::new();
        cases.push(EncoderConfig {
            width: 0,
            ..valid.clone()
        });
        cases.push(EncoderConfig {
            height: MAX_DIMENSION + 1,
            ..valid.clone()
        });
        cases.push(EncoderConfig {
            frame_rate: FrameRate::fps(0),
            ..valid.clone()
        });
        cases.push(EncoderConfig {
            rate_control: ConstantBitrate {
                bitrate: 0,
                buffer_bits: 1,
                initial_bits: 1,
            },
            ..valid.clone()
        });
        cases.push(EncoderConfig {
            rate_control: ConstantBitrate {
                bitrate: 1,
                buffer_bits: 0,
                initial_bits: 0,
            },
            ..valid.clone()
        });
        cases.push(EncoderConfig {
            rate_control: ConstantBitrate {
                bitrate: 1,
                buffer_bits: 10,
                initial_bits: 11,
            },
            ..valid.clone()
        });
        cases.push(EncoderConfig {
            refresh: Refresh::KeyframeInterval { frames: 0 },
            ..valid.clone()
        });
        cases.push(EncoderConfig {
            refresh: Refresh::IntraRefresh {
                period: 30,
                frames: 30,
            },
            ..valid.clone()
        });
        cases.push(EncoderConfig {
            refresh: Refresh::IntraRefresh {
                period: 30,
                frames: 0,
            },
            ..valid.clone()
        });
        for case in cases {
            assert!(
                matches!(case.validate(), Err(Error::InvalidArgument(_))),
                "{case:?}"
            );
        }
    }

    #[test]
    fn formats_map_to_the_sdk_and_back() {
        for format in BufferFormat::ALL {
            assert_eq!(BufferFormat::from_raw(format.raw()), Some(format));
        }
        assert_eq!(
            BufferFormat::from_raw(sys::NV_ENC_BUFFER_FORMAT_UNDEFINED),
            None
        );
        assert_eq!(BufferFormat::from_raw(sys::NV_ENC_BUFFER_FORMAT_U8), None);
    }

    #[test]
    fn a_locked_buffer_spans_its_planes() {
        assert_eq!(
            BufferFormat::Nv12.locked_len(1280, 720),
            Some(1280 * 720 * 3 / 2)
        );
        assert_eq!(BufferFormat::Argb.locked_len(5120, 720), Some(5120 * 720));
        assert_eq!(BufferFormat::Abgr.locked_len(5120, 720), Some(5120 * 720));
        assert_eq!(BufferFormat::Yuv444.locked_len(1280, 720), None);
        assert_eq!(BufferFormat::Nv12.locked_len(usize::MAX, 2), None);
    }
}
