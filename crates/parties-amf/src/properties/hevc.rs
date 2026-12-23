//! Properties of the HEVC encoder, component `AMFVideoEncoderHW_HEVC`
//! (`components/VideoEncoderHEVC.h`).
//
// The names, values and notes in this file are taken from `components/VideoEncoderHEVC.h` of AMF
// SDK 1.5.0, which is under the MIT licence, copyright (c) Advanced Micro
// Devices, Inc.; the full notice is in `src/ffi.rs`.

use crate::data::{Buffer, Surface};
use crate::properties::color::{
    ColorBitDepth, ColorPrimaries, ColorProfile, MatrixCoefficients, TransferCharacteristic,
};
use crate::property::Property;
use crate::types::{AccelerationType, MemoryType, Rate, Ratio, Size};

amf_enum! {
    /// `AMF_VIDEO_ENCODER_HEVC_USAGE_ENUM`.
    pub enum Usage {
        /// `AMF_VIDEO_ENCODER_HEVC_USAGE_TRANSCODING`: fixed typo.
        Transcoding = 0,
        /// `AMF_VIDEO_ENCODER_HEVC_USAGE_ULTRA_LOW_LATENCY`.
        UltraLowLatency = 1,
        /// `AMF_VIDEO_ENCODER_HEVC_USAGE_LOW_LATENCY`.
        LowLatency = 2,
        /// `AMF_VIDEO_ENCODER_HEVC_USAGE_WEBCAM`.
        Webcam = 3,
        /// `AMF_VIDEO_ENCODER_HEVC_USAGE_HIGH_QUALITY`.
        HighQuality = 4,
        /// `AMF_VIDEO_ENCODER_HEVC_USAGE_LOW_LATENCY_HIGH_QUALITY`.
        LowLatencyHighQuality = 5,
    }
}

amf_enum! {
    /// `AMF_VIDEO_ENCODER_HEVC_PROFILE_ENUM`.
    pub enum Profile {
        /// `AMF_VIDEO_ENCODER_HEVC_PROFILE_MAIN`.
        Main = 1,
        /// `AMF_VIDEO_ENCODER_HEVC_PROFILE_MAIN_10`.
        Main10 = 2,
    }
}

amf_enum! {
    /// `AMF_VIDEO_ENCODER_HEVC_TIER_ENUM`.
    pub enum Tier {
        /// `AMF_VIDEO_ENCODER_HEVC_TIER_MAIN`.
        Main = 0,
        /// `AMF_VIDEO_ENCODER_HEVC_TIER_HIGH`.
        High = 1,
    }
}

amf_enum! {
    /// `AMF_VIDEO_ENCODER_LEVEL_ENUM`.
    pub enum Level {
        /// `AMF_LEVEL_1`.
        L1 = 30,
        /// `AMF_LEVEL_2`.
        L2 = 60,
        /// `AMF_LEVEL_2_1`.
        L2_1 = 63,
        /// `AMF_LEVEL_3`.
        L3 = 90,
        /// `AMF_LEVEL_3_1`.
        L3_1 = 93,
        /// `AMF_LEVEL_4`.
        L4 = 120,
        /// `AMF_LEVEL_4_1`.
        L4_1 = 123,
        /// `AMF_LEVEL_5`.
        L5 = 150,
        /// `AMF_LEVEL_5_1`.
        L5_1 = 153,
        /// `AMF_LEVEL_5_2`.
        L5_2 = 156,
        /// `AMF_LEVEL_6`.
        L6 = 180,
        /// `AMF_LEVEL_6_1`.
        L6_1 = 183,
        /// `AMF_LEVEL_6_2`.
        L6_2 = 186,
    }
}

amf_enum! {
    /// `AMF_VIDEO_ENCODER_HEVC_RATE_CONTROL_METHOD_ENUM`.
    pub enum RateControlMethod {
        /// `AMF_VIDEO_ENCODER_HEVC_RATE_CONTROL_METHOD_UNKNOWN`.
        Unknown = -1,
        /// `AMF_VIDEO_ENCODER_HEVC_RATE_CONTROL_METHOD_CONSTANT_QP`.
        ConstantQp = 0,
        /// `AMF_VIDEO_ENCODER_HEVC_RATE_CONTROL_METHOD_LATENCY_CONSTRAINED_VBR`.
        LatencyConstrainedVbr = 1,
        /// `AMF_VIDEO_ENCODER_HEVC_RATE_CONTROL_METHOD_PEAK_CONSTRAINED_VBR`.
        PeakConstrainedVbr = 2,
        /// `AMF_VIDEO_ENCODER_HEVC_RATE_CONTROL_METHOD_CBR`.
        Cbr = 3,
        /// `AMF_VIDEO_ENCODER_HEVC_RATE_CONTROL_METHOD_QUALITY_VBR`.
        QualityVbr = 4,
        /// `AMF_VIDEO_ENCODER_HEVC_RATE_CONTROL_METHOD_HIGH_QUALITY_VBR`.
        HighQualityVbr = 5,
        /// `AMF_VIDEO_ENCODER_HEVC_RATE_CONTROL_METHOD_HIGH_QUALITY_CBR`.
        HighQualityCbr = 6,
    }
}

amf_enum! {
    /// `AMF_VIDEO_ENCODER_HEVC_PICTURE_TYPE_ENUM`.
    pub enum PictureType {
        /// `AMF_VIDEO_ENCODER_HEVC_PICTURE_TYPE_NONE`.
        None = 0,
        /// `AMF_VIDEO_ENCODER_HEVC_PICTURE_TYPE_SKIP`.
        Skip = 1,
        /// `AMF_VIDEO_ENCODER_HEVC_PICTURE_TYPE_IDR`.
        Idr = 2,
        /// `AMF_VIDEO_ENCODER_HEVC_PICTURE_TYPE_I`.
        I = 3,
        /// `AMF_VIDEO_ENCODER_HEVC_PICTURE_TYPE_P`.
        P = 4,
    }
}

amf_enum! {
    /// `AMF_VIDEO_ENCODER_HEVC_OUTPUT_DATA_TYPE_ENUM`.
    pub enum OutputDataType {
        /// `AMF_VIDEO_ENCODER_HEVC_OUTPUT_DATA_TYPE_IDR`.
        Idr = 0,
        /// `AMF_VIDEO_ENCODER_HEVC_OUTPUT_DATA_TYPE_I`.
        I = 1,
        /// `AMF_VIDEO_ENCODER_HEVC_OUTPUT_DATA_TYPE_P`.
        P = 2,
    }
}

amf_enum! {
    /// `AMF_VIDEO_ENCODER_HEVC_QUALITY_PRESET_ENUM`.
    pub enum QualityPreset {
        /// `AMF_VIDEO_ENCODER_HEVC_QUALITY_PRESET_QUALITY`.
        Quality = 0,
        /// `AMF_VIDEO_ENCODER_HEVC_QUALITY_PRESET_BALANCED`.
        Balanced = 5,
        /// `AMF_VIDEO_ENCODER_HEVC_QUALITY_PRESET_SPEED`.
        Speed = 10,
        /// `AMF_VIDEO_ENCODER_HEVC_QUALITY_PRESET_HIGH_QUALITY`.
        HighQuality = 15,
    }
}

amf_enum! {
    /// `AMF_VIDEO_ENCODER_HEVC_HEADER_INSERTION_MODE_ENUM`.
    pub enum HeaderInsertionMode {
        /// `AMF_VIDEO_ENCODER_HEVC_HEADER_INSERTION_MODE_NONE`.
        None = 0,
        /// `AMF_VIDEO_ENCODER_HEVC_HEADER_INSERTION_MODE_GOP_ALIGNED`.
        GopAligned = 1,
        /// `AMF_VIDEO_ENCODER_HEVC_HEADER_INSERTION_MODE_IDR_ALIGNED`.
        IdrAligned = 2,
        /// `AMF_VIDEO_ENCODER_HEVC_HEADER_INSERTION_MODE_SUPPRESSED`.
        Suppressed = 3,
    }
}

amf_enum! {
    /// `AMF_VIDEO_ENCODER_HEVC_PICTURE_TRANSFER_MODE_ENUM`.
    pub enum PictureTransferMode {
        /// `AMF_VIDEO_ENCODER_HEVC_PICTURE_TRANSFER_MODE_OFF`.
        Off = 0,
        /// `AMF_VIDEO_ENCODER_HEVC_PICTURE_TRANSFER_MODE_ON`.
        On = 1,
    }
}

amf_enum! {
    /// `AMF_VIDEO_ENCODER_HEVC_NOMINAL_RANGE`.
    pub enum NominalRange {
        /// `AMF_VIDEO_ENCODER_HEVC_NOMINAL_RANGE_STUDIO`.
        Studio = 0,
        /// `AMF_VIDEO_ENCODER_HEVC_NOMINAL_RANGE_FULL`.
        Full = 1,
    }
}

amf_enum! {
    /// `AMF_VIDEO_ENCODER_HEVC_LTR_MODE_ENUM`.
    pub enum LtrMode {
        /// `AMF_VIDEO_ENCODER_HEVC_LTR_MODE_RESET_UNUSED`.
        ResetUnused = 0,
        /// `AMF_VIDEO_ENCODER_HEVC_LTR_MODE_KEEP_UNUSED`.
        KeepUnused = 1,
    }
}

amf_enum! {
    /// `AMF_VIDEO_ENCODER_HEVC_OUTPUT_MODE_ENUM`.
    pub enum OutputMode {
        /// `AMF_VIDEO_ENCODER_HEVC_OUTPUT_MODE_FRAME`.
        Frame = 0,
        /// `AMF_VIDEO_ENCODER_HEVC_OUTPUT_MODE_SLICE`.
        Slice = 1,
    }
}

amf_enum! {
    /// `AMF_VIDEO_ENCODER_HEVC_OUTPUT_BUFFER_TYPE_ENUM`.
    pub enum OutputBufferType {
        /// `AMF_VIDEO_ENCODER_HEVC_OUTPUT_BUFFER_TYPE_FRAME`.
        Frame = 0,
        /// `AMF_VIDEO_ENCODER_HEVC_OUTPUT_BUFFER_TYPE_SLICE`.
        Slice = 1,
        /// `AMF_VIDEO_ENCODER_HEVC_OUTPUT_BUFFER_TYPE_SLICE_LAST`.
        SliceLast = 2,
    }
}

/// `AMF_VIDEO_ENCODER_HEVC_INSTANCE_INDEX`. Component property, static: set it before `init`.
///
/// Header note: amf_int64; selected instance idx
pub const INSTANCE_INDEX: Property<i64> = property!("HevcEncoderInstance");

/// `AMF_VIDEO_ENCODER_HEVC_FRAMESIZE`. Component property, static: set it before `init`.
///
/// Header note: AMFSize; default = 0,0; Frame size
pub const FRAMESIZE: Property<Size> = property!("HevcFrameSize");

/// `AMF_VIDEO_ENCODER_HEVC_USAGE`. Component property, static: set it before `init`.
///
/// Header note: amf_int64(AMF_VIDEO_ENCODER_HEVC_USAGE_ENUM); default = N/A;
/// Encoder usage type. fully configures parameter set.
pub const USAGE: Property<Usage> = property!("HevcUsage");

/// `AMF_VIDEO_ENCODER_HEVC_PROFILE`. Component property, static: set it before `init`.
///
/// Header note: amf_int64(AMF_VIDEO_ENCODER_HEVC_PROFILE_ENUM) ; default =
/// AMF_VIDEO_ENCODER_HEVC_PROFILE_MAIN;
pub const PROFILE: Property<Profile> = property!("HevcProfile");

/// `AMF_VIDEO_ENCODER_HEVC_TIER`. Component property, static: set it before `init`.
///
/// Header note: amf_int64(AMF_VIDEO_ENCODER_HEVC_TIER_ENUM) ; default =
/// AMF_VIDEO_ENCODER_HEVC_TIER_MAIN;
pub const TIER: Property<Tier> = property!("HevcTier");

/// `AMF_VIDEO_ENCODER_HEVC_PROFILE_LEVEL`. Component property, static: set it before `init`.
///
/// Header note: amf_int64 (AMF_VIDEO_ENCODER_LEVEL_ENUM, default depends on HW
/// capabilities);
pub const PROFILE_LEVEL: Property<i64> = property!("HevcProfileLevel");

/// `AMF_VIDEO_ENCODER_HEVC_MAX_LTR_FRAMES`. Component property, static: set it before `init`.
///
/// Header note: amf_int64; default = 0; Max number of LTR frames
pub const MAX_LTR_FRAMES: Property<i64> = property!("HevcMaxOfLTRFrames");

/// `AMF_VIDEO_ENCODER_HEVC_LTR_MODE`. Component property, static: set it before `init`.
///
/// Header note: amf_int64(AMF_VIDEO_ENCODER_HEVC_LTR_MODE_ENUM); default =
/// AMF_VIDEO_ENCODER_HEVC_LTR_MODE_RESET_UNUSED; remove/keep unused LTRs (not
/// specified in property AMF_VIDEO_ENCODER_HEVC_FORCE_LTR_REFERENCE_BITFIELD)
pub const LTR_MODE: Property<LtrMode> = property!("HevcLTRMode");

/// `AMF_VIDEO_ENCODER_HEVC_MAX_NUM_REFRAMES`. Component property, static: set it before `init`.
///
/// Header note: amf_int64; default = 1; Maximum number of reference frames
pub const MAX_NUM_REFRAMES: Property<i64> = property!("HevcMaxNumRefFrames");

/// `AMF_VIDEO_ENCODER_HEVC_QUALITY_PRESET`. Component property, static: set it before `init`.
///
/// Header note: amf_int64(AMF_VIDEO_ENCODER_HEVC_QUALITY_PRESET_ENUM); default
/// = depends on USAGE; Quality Preset
pub const QUALITY_PRESET: Property<QualityPreset> = property!("HevcQualityPreset");

/// `AMF_VIDEO_ENCODER_HEVC_EXTRADATA`. Component property, static: set it before `init`.
///
/// Header note: AMFInterface* - \> AMFBuffer*; SPS/PPS buffer - read-only
pub const EXTRADATA: Property<Buffer> = property!("HevcExtraData");

/// `AMF_VIDEO_ENCODER_HEVC_ASPECT_RATIO`. Component property, static: set it before `init`.
///
/// Header note: AMFRatio; default = 1, 1
pub const ASPECT_RATIO: Property<Ratio> = property!("HevcAspectRatio");

/// `AMF_VIDEO_ENCODER_HEVC_LOWLATENCY_MODE`. Component property, static: set it before `init`.
///
/// Header note: bool; default = false, enables low latency mode
pub const LOWLATENCY_MODE: Property<bool> = property!("LowLatencyInternal");

/// `AMF_VIDEO_ENCODER_HEVC_PRE_ANALYSIS_ENABLE`. Component property, static: set it before `init`.
///
/// Header note: bool; default = false; enables the pre-analysis module.
/// Currently only works in
/// AMF_VIDEO_ENCODER_HEVC_RATE_CONTROL_METHOD_PEAK_CONSTRAINED_VBR mode. Refer
/// to AMF Video PreAnalysis API reference for more details.
pub const PRE_ANALYSIS_ENABLE: Property<bool> = property!("HevcEnablePreAnalysis");

/// `AMF_VIDEO_ENCODER_HEVC_INPUT_FULL_RANGE_COLOR`. Component property, static: set it before `init`.
///
/// Header note: bool; default = false; indicates color range of RGB/YUV input
/// is FULL. e.g. for 8bit (0,255)
pub const INPUT_FULL_RANGE_COLOR: Property<bool> = property!("HevcInputFullRangeColor");

/// `AMF_VIDEO_ENCODER_HEVC_OUTPUT_FULL_RANGE_COLOR`. Component property, static: set it before `init`.
///
/// Header note: amf_int64(AMF_VIDEO_ENCODER_HEVC_NOMINAL_RANGE); default =
/// amf_int64(AMF_VIDEO_ENCODER_HEVC_NOMINAL_RANGE_STUDIO); property is bool but
/// amf_int64 also works for backward compatibility.
pub const OUTPUT_FULL_RANGE_COLOR: Property<NominalRange> = property!("HevcNominalRange");

/// `AMF_VIDEO_ENCODER_HEVC_MAX_NUM_TEMPORAL_LAYERS`. Component property, static: set it before `init`.
///
/// Header note: amf_int64; default = 1; Max number of temporal layers.
pub const MAX_NUM_TEMPORAL_LAYERS: Property<i64> = property!("HevcMaxNumOfTemporalLayers");

/// `AMF_VIDEO_ENCODER_HEVC_NUM_GOPS_PER_IDR`. Component property, static: set it before `init`.
///
/// Header note: amf_int64; default = 1; The frequency to insert IDR as start of
/// a GOP. 0 means no IDR will be inserted.
pub const NUM_GOPS_PER_IDR: Property<i64> = property!("HevcGOPSPerIDR");

/// `AMF_VIDEO_ENCODER_HEVC_GOP_SIZE`. Component property, static: set it before `init`.
///
/// Header note: amf_int64; default = 60; GOP Size, in frames
pub const GOP_SIZE: Property<i64> = property!("HevcGOPSize");

/// `AMF_VIDEO_ENCODER_HEVC_DE_BLOCKING_FILTER_DISABLE`. Component property, static: set it before `init`.
///
/// Header note: bool; default = depends on USAGE; De-blocking Filter
pub const DE_BLOCKING_FILTER_DISABLE: Property<bool> = property!("HevcDeBlockingFilter");

/// `AMF_VIDEO_ENCODER_HEVC_SLICES_PER_FRAME`. Component property, static: set it before `init`.
///
/// Header note: amf_int64; default = 1; Number of slices Per Frame
pub const SLICES_PER_FRAME: Property<i64> = property!("HevcSlicesPerFrame");

/// `AMF_VIDEO_ENCODER_HEVC_HEADER_INSERTION_MODE`. Component property, static: set it before `init`.
///
/// Header note: amf_int64(AMF_VIDEO_ENCODER_HEVC_HEADER_INSERTION_MODE_ENUM);
/// default = NONE
pub const HEADER_INSERTION_MODE: Property<HeaderInsertionMode> =
    property!("HevcHeaderInsertionMode");

/// `AMF_VIDEO_ENCODER_HEVC_INTRA_REFRESH_NUM_CTBS_PER_SLOT`. Component property, static: set it before `init`.
///
/// Header note: amf_int64; default = depends on USAGE; Intra Refresh CTBs
/// Number Per Slot in 64x64 CTB
pub const INTRA_REFRESH_NUM_CTBS_PER_SLOT: Property<i64> =
    property!("HevcIntraRefreshCTBsNumberPerSlot");

/// `AMF_VIDEO_ENCODER_HEVC_RATE_CONTROL_METHOD`. Component property, static: set it before `init`.
///
/// Header note: amf_int64(AMF_VIDEO_ENCODER_HEVC_RATE_CONTROL_METHOD_ENUM);
/// default = depends on USAGE; Rate Control Method
pub const RATE_CONTROL_METHOD: Property<RateControlMethod> = property!("HevcRateControlMethod");

/// `AMF_VIDEO_ENCODER_HEVC_QVBR_QUALITY_LEVEL`. Component property, static: set it before `init`.
///
/// Header note: amf_int64; default = 23; QVBR quality level; range = 1-51
pub const QVBR_QUALITY_LEVEL: Property<i64> = property!("HevcQvbrQualityLevel");

/// `AMF_VIDEO_ENCODER_HEVC_VBV_BUFFER_SIZE`. Component property, static: set it before `init`.
///
/// Header note: amf_int64; default = depends on USAGE; VBV Buffer Size in bits
pub const VBV_BUFFER_SIZE: Property<i64> = property!("HevcVBVBufferSize");

/// `AMF_VIDEO_ENCODER_HEVC_INITIAL_VBV_BUFFER_FULLNESS`. Component property, static: set it before `init`.
///
/// Header note: amf_int64; default =  64; Initial VBV Buffer Fullness 0=0%
/// 64=100%
pub const INITIAL_VBV_BUFFER_FULLNESS: Property<i64> = property!("HevcInitialVBVBufferFullness");

/// `AMF_VIDEO_ENCODER_HEVC_ENABLE_VBAQ`. Component property, static: set it before `init`.
///
/// Header note: bool; default = depends on USAGE; Enable auto VBAQ
pub const ENABLE_VBAQ: Property<bool> = property!("HevcEnableVBAQ");

/// `AMF_VIDEO_ENCODER_HEVC_HIGH_MOTION_QUALITY_BOOST_ENABLE`. Component property, static: set it before `init`.
///
/// Header note: bool; default = depends on USAGE; Enable High motion quality
/// boost mode
pub const HIGH_MOTION_QUALITY_BOOST_ENABLE: Property<bool> =
    property!("HevcHighMotionQualityBoostEnable");

/// `AMF_VIDEO_ENCODER_HEVC_PREENCODE_ENABLE`. Component property, static: set it before `init`.
///
/// Header note: bool; default =  depends on USAGE; enables pre-encode assisted
/// rate control
pub const PREENCODE_ENABLE: Property<bool> = property!("HevcRateControlPreAnalysisEnable");

/// `AMF_VIDEO_ENCODER_HEVC_MOTION_HALF_PIXEL`. Component property, static: set it before `init`.
///
/// Header note: bool; default= true; Half Pixel
pub const MOTION_HALF_PIXEL: Property<bool> = property!("HevcHalfPixel");

/// `AMF_VIDEO_ENCODER_HEVC_MOTION_QUARTERPIXEL`. Component property, static: set it before `init`.
///
/// Header note: bool; default= true; Quarter Pixel
pub const MOTION_QUARTERPIXEL: Property<bool> = property!("HevcQuarterPixel");

/// `AMF_VIDEO_ENCODER_HEVC_COLOR_BIT_DEPTH`. Component property, static: set it before `init`.
///
/// Header note: amf_int64(AMF_COLOR_BIT_DEPTH_ENUM); default =
/// AMF_COLOR_BIT_DEPTH_8
pub const COLOR_BIT_DEPTH: Property<ColorBitDepth> = property!("HevcColorBitDepth");

/// `AMF_VIDEO_ENCODER_HEVC_INPUT_COLOR_PROFILE`. Component property, static: set it before `init`.
///
/// Header note: amf_int64(AMF_VIDEO_CONVERTER_COLOR_PROFILE_ENUM); default =
/// AMF_VIDEO_CONVERTER_COLOR_PROFILE_UNKNOWN - mean AUTO by size
pub const INPUT_COLOR_PROFILE: Property<ColorProfile> = property!("HevcInColorProfile");

/// `AMF_VIDEO_ENCODER_HEVC_INPUT_TRANSFER_CHARACTERISTIC`. Component property, static: set it before `init`.
///
/// Header note: amf_int64(AMF_COLOR_TRANSFER_CHARACTERISTIC_ENUM); default =
/// AMF_COLOR_TRANSFER_CHARACTERISTIC_UNDEFINED, ISO/IEC 23001-8_2013 section
/// 7.2 See VideoDecoderUVD.h for enum
pub const INPUT_TRANSFER_CHARACTERISTIC: Property<TransferCharacteristic> =
    property!("HevcInColorTransferChar");

/// `AMF_VIDEO_ENCODER_HEVC_INPUT_COLOR_PRIMARIES`. Component property, static: set it before `init`.
///
/// Header note: amf_int64(AMF_COLOR_PRIMARIES_ENUM); default =
/// AMF_COLOR_PRIMARIES_UNDEFINED, ISO/IEC 23001-8_2013 section 7.1 See
/// ColorSpace.h for enum
pub const INPUT_COLOR_PRIMARIES: Property<ColorPrimaries> = property!("HevcInColorPrimaries");

/// `AMF_VIDEO_ENCODER_HEVC_INPUT_MATRIX_COEFF`. Component property, static: set it before `init`.
///
/// Header note: amf_int64(AMF_COLOR_MATRIX_COEFF_ENUM); default =
/// AMF_COLOR_MATRIX_COEFF_UNKNOWN - mean AUTO by size
pub const INPUT_MATRIX_COEFF: Property<MatrixCoefficients> = property!("HevcInMatrixCoeff");

/// `AMF_VIDEO_ENCODER_HEVC_OUTPUT_COLOR_PROFILE`. Component property, static: set it before `init`.
///
/// Header note: amf_int64(AMF_VIDEO_CONVERTER_COLOR_PROFILE_ENUM); default =
/// AMF_VIDEO_CONVERTER_COLOR_PROFILE_UNKNOWN - mean AUTO by size
pub const OUTPUT_COLOR_PROFILE: Property<ColorProfile> = property!("HevcOutColorProfile");

/// `AMF_VIDEO_ENCODER_HEVC_OUTPUT_TRANSFER_CHARACTERISTIC`. Component property, static: set it before `init`.
///
/// Header note: amf_int64(AMF_COLOR_TRANSFER_CHARACTERISTIC_ENUM); default =
/// AMF_COLOR_TRANSFER_CHARACTERISTIC_UNDEFINED, ISO/IEC 23001-8_2013 ?7.2 See
/// VideoDecoderUVD.h for enum
pub const OUTPUT_TRANSFER_CHARACTERISTIC: Property<TransferCharacteristic> =
    property!("HevcOutColorTransferChar");

/// `AMF_VIDEO_ENCODER_HEVC_OUTPUT_COLOR_PRIMARIES`. Component property, static: set it before `init`.
///
/// Header note: amf_int64(AMF_COLOR_PRIMARIES_ENUM); default =
/// AMF_COLOR_PRIMARIES_UNDEFINED, ISO/IEC 23001-8_2013 section 7.1 See
/// ColorSpace.h for enum
pub const OUTPUT_COLOR_PRIMARIES: Property<ColorPrimaries> = property!("HevcOutColorPrimaries");

/// `AMF_VIDEO_ENCODER_HEVC_OUTPUT_MATRIX_COEFF`. Component property, static: set it before `init`.
///
/// Header note: amf_int64(AMF_COLOR_MATRIX_COEFF_ENUM); default =
/// AMF_COLOR_MATRIX_COEFF_UNKNOWN - mean AUTO by size
pub const OUTPUT_MATRIX_COEFF: Property<MatrixCoefficients> = property!("HevcOutMatrixCoeff");

/// `AMF_VIDEO_ENCODER_HEVC_OUTPUT_MODE`. Component property, static: set it before `init`.
///
/// Header note: amf_int64(AMF_VIDEO_ENCODER_HEVC_OUTPUT_MODE_ENUM); default =
/// AMF_VIDEO_ENCODER_HEVC_OUTPUT_MODE_FRAME - defines encoder output mode
pub const OUTPUT_MODE: Property<OutputMode> = property!("HevcOutputMode");

/// `AMF_VIDEO_ENCODER_HEVC_FRAMERATE`. Component property, dynamic: it can change after `init`.
///
/// Header note: AMFRate; default = depends on usage; Frame Rate
pub const FRAMERATE: Property<Rate> = property!("HevcFrameRate");

/// `AMF_VIDEO_ENCODER_HEVC_ENFORCE_HRD`. Component property, dynamic: it can change after `init`.
///
/// Header note: bool; default = depends on USAGE; Enforce HRD
pub const ENFORCE_HRD: Property<bool> = property!("HevcEnforceHRD");

/// `AMF_VIDEO_ENCODER_HEVC_FILLER_DATA_ENABLE`. Component property, dynamic: it can change after `init`.
///
/// Header note: bool; default = depends on USAGE; Enforce HRD
pub const FILLER_DATA_ENABLE: Property<bool> = property!("HevcFillerDataEnable");

/// `AMF_VIDEO_ENCODER_HEVC_TARGET_BITRATE`. Component property, dynamic: it can change after `init`.
///
/// Header note: amf_int64; default = depends on USAGE; Target bit rate in bits
pub const TARGET_BITRATE: Property<i64> = property!("HevcTargetBitrate");

/// `AMF_VIDEO_ENCODER_HEVC_PEAK_BITRATE`. Component property, dynamic: it can change after `init`.
///
/// Header note: amf_int64; default = depends on USAGE; Peak bit rate in bits
pub const PEAK_BITRATE: Property<i64> = property!("HevcPeakBitrate");

/// `AMF_VIDEO_ENCODER_HEVC_MAX_AU_SIZE`. Component property, dynamic: it can change after `init`.
///
/// Header note: amf_int64; default = 60; Max AU Size in bits
pub const MAX_AU_SIZE: Property<i64> = property!("HevcMaxAUSize");

/// `AMF_VIDEO_ENCODER_HEVC_MIN_QP_I`. Component property, dynamic: it can change after `init`.
///
/// Header note: amf_int64; default = depends on USAGE; Min QP; range =
pub const MIN_QP_I: Property<i64> = property!("HevcMinQP_I");

/// `AMF_VIDEO_ENCODER_HEVC_MAX_QP_I`. Component property, dynamic: it can change after `init`.
///
/// Header note: amf_int64; default = depends on USAGE; Max QP; range =
pub const MAX_QP_I: Property<i64> = property!("HevcMaxQP_I");

/// `AMF_VIDEO_ENCODER_HEVC_MIN_QP_P`. Component property, dynamic: it can change after `init`.
///
/// Header note: amf_int64; default = depends on USAGE; Min QP; range =
pub const MIN_QP_P: Property<i64> = property!("HevcMinQP_P");

/// `AMF_VIDEO_ENCODER_HEVC_MAX_QP_P`. Component property, dynamic: it can change after `init`.
///
/// Header note: amf_int64; default = depends on USAGE; Max QP; range =
pub const MAX_QP_P: Property<i64> = property!("HevcMaxQP_P");

/// `AMF_VIDEO_ENCODER_HEVC_QP_I`. Component property, dynamic: it can change after `init`.
///
/// Header note: amf_int64; default = 26; P-frame QP; range = 0-51
pub const QP_I: Property<i64> = property!("HevcQP_I");

/// `AMF_VIDEO_ENCODER_HEVC_QP_P`. Component property, dynamic: it can change after `init`.
///
/// Header note: amf_int64; default = 26; P-frame QP; range = 0-51
pub const QP_P: Property<i64> = property!("HevcQP_P");

/// `AMF_VIDEO_ENCODER_HEVC_RATE_CONTROL_SKIP_FRAME_ENABLE`. Component property, dynamic: it can change after `init`.
///
/// Header note: bool; default =  depends on USAGE; Rate Control Based Frame
/// Skip
pub const RATE_CONTROL_SKIP_FRAME_ENABLE: Property<bool> =
    property!("HevcRateControlSkipFrameEnable");

/// `AMF_VIDEO_ENCODER_HEVC_INPUT_HDR_METADATA`. Component property, dynamic: it can change after `init`.
///
/// Header note: AMFBuffer containing AMFHDRMetadata; default NULL
pub const INPUT_HDR_METADATA: Property<Buffer> = property!("HevcInHDRMetadata");

/// `AMF_VIDEO_ENCODER_HEVC_NUM_TEMPORAL_LAYERS`. Component property, dynamic: it can change after `init`.
///
/// Header note: amf_int64; default = 1; Number of temporal layers. Can be
/// changed at any time but the change is only applied when encoding next base
/// layer frame.
pub const NUM_TEMPORAL_LAYERS: Property<i64> = property!("HevcNumOfTemporalLayers");

/// `AMF_VIDEO_ENCODER_HEVC_PICTURE_TRANSFER_MODE`. Component property, dynamic: it can change after `init`.
///
/// Header note: amf_int64(AMF_VIDEO_ENCODER_HEVC_PICTURE_TRANSFER_MODE_ENUM);
/// default = AMF_VIDEO_ENCODER_HEVC_PICTURE_TRANSFER_MODE_OFF - whether to
/// exchange reference/reconstructed pic between encoder and application
pub const PICTURE_TRANSFER_MODE: Property<PictureTransferMode> = property!("HevcPicTransferMode");

/// `AMF_VIDEO_ENCODER_HEVC_QUERY_TIMEOUT`. Component property, dynamic: it can change after `init`.
///
/// Header note: amf_int64; default = 0 (no wait); timeout for QueryOutput call
/// in ms.
pub const QUERY_TIMEOUT: Property<i64> = property!("HevcQueryTimeout");

/// `AMF_VIDEO_ENCODER_HEVC_MEMORY_TYPE`. Component property, dynamic: it can change after `init`.
///
/// Header note: amf_int64(AMF_MEMORY_TYPE) , default is AMF_MEMORY_UNKNOWN,
/// Values : AMF_MEMORY_DX11, AMF_MEMORY_DX9, AMF_MEMORY_UNKNOWN (auto)
pub const MEMORY_TYPE: Property<MemoryType> = property!("HevcEncoderMemoryType");

/// `AMF_VIDEO_ENCODER_HEVC_ENABLE_SMART_ACCESS_VIDEO`. Component property, dynamic: it can change after `init`.
///
/// Header note: amf_bool; default = false; true = enables smart access video
/// feature
pub const ENABLE_SMART_ACCESS_VIDEO: Property<bool> =
    property!("HevcEnableEncoderSmartAccessVideo");

/// `AMF_VIDEO_ENCODER_HEVC_INPUT_QUEUE_SIZE`. Component property, dynamic: it can change after `init`.
///
/// Header note: amf_int64; default 16; Set amf input queue size
pub const INPUT_QUEUE_SIZE: Property<i64> = property!("HevcInputQueueSize");

/// `AMF_VIDEO_ENCODER_HEVC_END_OF_SEQUENCE`. Per frame: set it on the input surface.
///
/// Header note: bool; default = false; generate end of sequence
pub const END_OF_SEQUENCE: Property<bool> = property!("HevcEndOfSequence");

/// `AMF_VIDEO_ENCODER_HEVC_FORCE_PICTURE_TYPE`. Per frame: set it on the input surface.
///
/// Header note: amf_int64(AMF_VIDEO_ENCODER_HEVC_PICTURE_TYPE_ENUM); default =
/// AMF_VIDEO_ENCODER_HEVC_PICTURE_TYPE_NONE; generate particular picture type
pub const FORCE_PICTURE_TYPE: Property<PictureType> = property!("HevcForcePictureType");

/// `AMF_VIDEO_ENCODER_HEVC_INSERT_AUD`. Per frame: set it on the input surface.
///
/// Header note: bool; default = false; insert AUD
pub const INSERT_AUD: Property<bool> = property!("HevcInsertAUD");

/// `AMF_VIDEO_ENCODER_HEVC_INSERT_HEADER`. Per frame: set it on the input surface.
///
/// Header note: bool; default = false; insert header(SPS, PPS, VPS)
pub const INSERT_HEADER: Property<bool> = property!("HevcInsertHeader");

/// `AMF_VIDEO_ENCODER_HEVC_MARK_CURRENT_WITH_LTR_INDEX`. Per frame: set it on the input surface.
///
/// Header note: amf_int64; default = N/A; Mark current frame with LTR index
pub const MARK_CURRENT_WITH_LTR_INDEX: Property<i64> = property!("HevcMarkCurrentWithLTRIndex");

/// `AMF_VIDEO_ENCODER_HEVC_FORCE_LTR_REFERENCE_BITFIELD`. Per frame: set it on the input surface.
///
/// Header note: amf_int64; default = 0; force LTR bit-field
pub const FORCE_LTR_REFERENCE_BITFIELD: Property<i64> = property!("HevcForceLTRReferenceBitfield");

/// `AMF_VIDEO_ENCODER_HEVC_ROI_DATA`. Per frame: set it on the input surface.
///
/// Header note: 2D AMFSurface, surface format: AMF_SURFACE_GRAY32; Importance
/// value for each 64x64 block ranges from '0' (least important) to '10' (most
/// important), stored in 32bit unsigned format.
pub const ROI_DATA: Property<Surface> = property!("HevcROIData");

/// `AMF_VIDEO_ENCODER_HEVC_REFERENCE_PICTURE`. Per frame: set it on the input surface.
///
/// Header note: AMFInterface(AMFSurface); surface used for frame injection
pub const REFERENCE_PICTURE: Property<Surface> = property!("HevcReferencePicture");

/// `AMF_VIDEO_ENCODER_HEVC_PSNR_FEEDBACK`. Per frame: set it on the input surface.
///
/// Header note: amf_bool; default = false; Signal encoder to calculate PSNR
/// score
pub const PSNR_FEEDBACK: Property<bool> = property!("HevcPSNRFeedback");

/// `AMF_VIDEO_ENCODER_HEVC_SSIM_FEEDBACK`. Per frame: set it on the input surface.
///
/// Header note: amf_bool; default = false; Signal encoder to calculate SSIM
/// score
pub const SSIM_FEEDBACK: Property<bool> = property!("HevcSSIMFeedback");

/// `AMF_VIDEO_ENCODER_HEVC_STATISTICS_FEEDBACK`. Per frame: set it on the input surface.
///
/// Header note: amf_bool; default = false; Signal encoder to collect and
/// feedback encoder statistics
pub const STATISTICS_FEEDBACK: Property<bool> = property!("HevcStatisticsFeedback");

/// `AMF_VIDEO_ENCODER_HEVC_BLOCK_QP_FEEDBACK`. Per frame: set it on the input surface.
///
/// Header note: amf_bool; default = false; Signal encoder to collect and
/// feedback block level QP values
pub const BLOCK_QP_FEEDBACK: Property<bool> = property!("HevcBlockQpFeedback");

/// `AMF_VIDEO_ENCODER_HEVC_OUTPUT_DATA_TYPE`. Output: read it from the encoded buffer.
///
/// Header note: amf_int64(AMF_VIDEO_ENCODER_HEVC_OUTPUT_DATA_TYPE_ENUM);
/// default = N/A
pub const OUTPUT_DATA_TYPE: Property<OutputDataType> = property!("HevcOutputDataType");

/// `AMF_VIDEO_ENCODER_HEVC_OUTPUT_MARKED_LTR_INDEX`. Output: read it from the encoded buffer.
///
/// Header note: amf_int64; default = -1; Marked LTR index
pub const OUTPUT_MARKED_LTR_INDEX: Property<i64> = property!("HevcMarkedLTRIndex");

/// `AMF_VIDEO_ENCODER_HEVC_OUTPUT_REFERENCED_LTR_INDEX_BITFIELD`. Output: read it from the encoded buffer.
///
/// Header note: amf_int64; default = 0; referenced LTR bit-field
pub const OUTPUT_REFERENCED_LTR_INDEX_BITFIELD: Property<i64> =
    property!("HevcReferencedLTRIndexBitfield");

/// `AMF_VIDEO_ENCODER_HEVC_OUTPUT_TEMPORAL_LAYER`. Output: read it from the encoded buffer.
///
/// Header note: amf_int64; Temporal layer
pub const OUTPUT_TEMPORAL_LAYER: Property<i64> = property!("HevcOutputTemporalLayer");

/// `AMF_VIDEO_ENCODER_HEVC_OUTPUT_BUFFER_TYPE`. Output: read it from the encoded buffer.
///
/// Header note: amf_int64(AMF_VIDEO_ENCODER_HEVC_OUTPUT_BUFFER_TYPE_ENUM);
/// encoder output buffer type
pub const OUTPUT_BUFFER_TYPE: Property<OutputBufferType> = property!("HevcOutputBufferType");

/// `AMF_VIDEO_ENCODER_HEVC_RECONSTRUCTED_PICTURE`. Output: read it from the encoded buffer.
///
/// Header note: AMFInterface(AMFSurface); returns reconstructed picture as an
/// AMFSurface attached to the output buffer as property
/// AMF_VIDEO_ENCODER_RECONSTRUCTED_PICTURE of AMFInterface type
pub const RECONSTRUCTED_PICTURE: Property<Surface> = property!("HevcReconstructedPicture");

/// `AMF_VIDEO_ENCODER_HEVC_STATISTIC_PSNR_Y`. Output: read it from the encoded buffer.
///
/// Header note: double; PSNR Y
pub const STATISTIC_PSNR_Y: Property<f64> = property!("PSNRY");

/// `AMF_VIDEO_ENCODER_HEVC_STATISTIC_PSNR_U`. Output: read it from the encoded buffer.
///
/// Header note: double; PSNR U
pub const STATISTIC_PSNR_U: Property<f64> = property!("PSNRU");

/// `AMF_VIDEO_ENCODER_HEVC_STATISTIC_PSNR_V`. Output: read it from the encoded buffer.
///
/// Header note: double; PSNR V
pub const STATISTIC_PSNR_V: Property<f64> = property!("PSNRV");

/// `AMF_VIDEO_ENCODER_HEVC_STATISTIC_PSNR_ALL`. Output: read it from the encoded buffer.
///
/// Header note: double; PSNR All
pub const STATISTIC_PSNR_ALL: Property<f64> = property!("PSNRALL");

/// `AMF_VIDEO_ENCODER_HEVC_STATISTIC_SSIM_Y`. Output: read it from the encoded buffer.
///
/// Header note: double; SSIM Y
pub const STATISTIC_SSIM_Y: Property<f64> = property!("SSIMY");

/// `AMF_VIDEO_ENCODER_HEVC_STATISTIC_SSIM_U`. Output: read it from the encoded buffer.
///
/// Header note: double; SSIM U
pub const STATISTIC_SSIM_U: Property<f64> = property!("SSIMU");

/// `AMF_VIDEO_ENCODER_HEVC_STATISTIC_SSIM_V`. Output: read it from the encoded buffer.
///
/// Header note: double; SSIM V
pub const STATISTIC_SSIM_V: Property<f64> = property!("SSIMV");

/// `AMF_VIDEO_ENCODER_HEVC_STATISTIC_SSIM_ALL`. Output: read it from the encoded buffer.
///
/// Header note: double; SSIM ALL
pub const STATISTIC_SSIM_ALL: Property<f64> = property!("SSIMALL");

/// `AMF_VIDEO_ENCODER_HEVC_STATISTIC_FRAME_QP`. Output: read it from the encoded buffer.
///
/// Header note: amf_int64; Rate control base frame/initial QP
pub const STATISTIC_FRAME_QP: Property<i64> = property!("HevcStatisticsFeedbackFrameQP");

/// `AMF_VIDEO_ENCODER_HEVC_STATISTIC_AVERAGE_QP`. Output: read it from the encoded buffer.
///
/// Header note: amf_int64; Average QP of all encoded CTBs in a picture. Value
/// may be different from the one reported by bitstream analyzer when there are
/// skipped CTBs.
pub const STATISTIC_AVERAGE_QP: Property<i64> = property!("HevcStatisticsFeedbackAvgQP");

/// `AMF_VIDEO_ENCODER_HEVC_STATISTIC_MAX_QP`. Output: read it from the encoded buffer.
///
/// Header note: amf_int64; Max QP among all encoded CTBs in a picture. Value
/// may be different from the one reported by bitstream analyzer when there are
/// skipped CTBs.
pub const STATISTIC_MAX_QP: Property<i64> = property!("HevcStatisticsFeedbackMaxQP");

/// `AMF_VIDEO_ENCODER_HEVC_STATISTIC_MIN_QP`. Output: read it from the encoded buffer.
///
/// Header note: amf_int64; Min QP among all encoded CTBs in a picture. Value
/// may be different from the one reported by bitstream analyzer when there are
/// skipped CTBs.
pub const STATISTIC_MIN_QP: Property<i64> = property!("HevcStatisticsFeedbackMinQP");

/// `AMF_VIDEO_ENCODER_HEVC_STATISTIC_PIX_NUM_INTRA`. Output: read it from the encoded buffer.
///
/// Header note: amf_int64; Number of the intra encoded pixels
pub const STATISTIC_PIX_NUM_INTRA: Property<i64> = property!("HevcStatisticsFeedbackPixNumIntra");

/// `AMF_VIDEO_ENCODER_HEVC_STATISTIC_PIX_NUM_INTER`. Output: read it from the encoded buffer.
///
/// Header note: amf_int64; Number of the inter encoded pixels
pub const STATISTIC_PIX_NUM_INTER: Property<i64> = property!("HevcStatisticsFeedbackPixNumInter");

/// `AMF_VIDEO_ENCODER_HEVC_STATISTIC_PIX_NUM_SKIP`. Output: read it from the encoded buffer.
///
/// Header note: amf_int64; Number of the skip mode pixels
pub const STATISTIC_PIX_NUM_SKIP: Property<i64> = property!("HevcStatisticsFeedbackPixNumSkip");

/// `AMF_VIDEO_ENCODER_HEVC_STATISTIC_BITCOUNT_RESIDUAL`. Output: read it from the encoded buffer.
///
/// Header note: amf_int64; The bit count that corresponds to residual data
pub const STATISTIC_BITCOUNT_RESIDUAL: Property<i64> =
    property!("HevcStatisticsFeedbackBitcountResidual");

/// `AMF_VIDEO_ENCODER_HEVC_STATISTIC_BITCOUNT_MOTION`. Output: read it from the encoded buffer.
///
/// Header note: amf_int64; The bit count that corresponds to motion vectors
pub const STATISTIC_BITCOUNT_MOTION: Property<i64> =
    property!("HevcStatisticsFeedbackBitcountMotion");

/// `AMF_VIDEO_ENCODER_HEVC_STATISTIC_BITCOUNT_INTER`. Output: read it from the encoded buffer.
///
/// Header note: amf_int64; The bit count that are assigned to inter CTBs
pub const STATISTIC_BITCOUNT_INTER: Property<i64> =
    property!("HevcStatisticsFeedbackBitcountInter");

/// `AMF_VIDEO_ENCODER_HEVC_STATISTIC_BITCOUNT_INTRA`. Output: read it from the encoded buffer.
///
/// Header note: amf_int64; The bit count that are assigned to intra CTBs
pub const STATISTIC_BITCOUNT_INTRA: Property<i64> =
    property!("HevcStatisticsFeedbackBitcountIntra");

/// `AMF_VIDEO_ENCODER_HEVC_STATISTIC_BITCOUNT_ALL_MINUS_HEADER`. Output: read it from the encoded buffer.
///
/// Header note: amf_int64; The bit count of the bitstream excluding header
pub const STATISTIC_BITCOUNT_ALL_MINUS_HEADER: Property<i64> =
    property!("HevcStatisticsFeedbackBitcountAllMinusHeader");

/// `AMF_VIDEO_ENCODER_HEVC_STATISTIC_MV_X`. Output: read it from the encoded buffer.
///
/// Header note: amf_int64; Accumulated absolute values of horizontal MV's
pub const STATISTIC_MV_X: Property<i64> = property!("HevcStatisticsFeedbackMvX");

/// `AMF_VIDEO_ENCODER_HEVC_STATISTIC_MV_Y`. Output: read it from the encoded buffer.
///
/// Header note: amf_int64; Accumulated absolute values of vertical MV's
pub const STATISTIC_MV_Y: Property<i64> = property!("HevcStatisticsFeedbackMvY");

/// `AMF_VIDEO_ENCODER_HEVC_STATISTIC_RD_COST_FINAL`. Output: read it from the encoded buffer.
///
/// Header note: amf_int64; Frame level final RD cost for full encoding
pub const STATISTIC_RD_COST_FINAL: Property<i64> = property!("HevcStatisticsFeedbackRdCostFinal");

/// `AMF_VIDEO_ENCODER_HEVC_STATISTIC_RD_COST_INTRA`. Output: read it from the encoded buffer.
///
/// Header note: amf_int64; Frame level intra RD cost for full encoding
pub const STATISTIC_RD_COST_INTRA: Property<i64> = property!("HevcStatisticsFeedbackRdCostIntra");

/// `AMF_VIDEO_ENCODER_HEVC_STATISTIC_RD_COST_INTER`. Output: read it from the encoded buffer.
///
/// Header note: amf_int64; Frame level inter RD cost for full encoding
pub const STATISTIC_RD_COST_INTER: Property<i64> = property!("HevcStatisticsFeedbackRdCostInter");

/// `AMF_VIDEO_ENCODER_HEVC_STATISTIC_SAD_FINAL`. Output: read it from the encoded buffer.
///
/// Header note: amf_int64; Frame level final SAD for full encoding
pub const STATISTIC_SAD_FINAL: Property<i64> = property!("HevcStatisticsFeedbackSadFinal");

/// `AMF_VIDEO_ENCODER_HEVC_STATISTIC_SAD_INTRA`. Output: read it from the encoded buffer.
///
/// Header note: amf_int64; Frame level intra SAD for full encoding
pub const STATISTIC_SAD_INTRA: Property<i64> = property!("HevcStatisticsFeedbackSadIntra");

/// `AMF_VIDEO_ENCODER_HEVC_STATISTIC_SAD_INTER`. Output: read it from the encoded buffer.
///
/// Header note: amf_int64; Frame level inter SAD for full encoding
pub const STATISTIC_SAD_INTER: Property<i64> = property!("HevcStatisticsFeedbackSadInter");

/// `AMF_VIDEO_ENCODER_HEVC_STATISTIC_VARIANCE`. Output: read it from the encoded buffer.
///
/// Header note: amf_int64; Frame level variance for full encoding
pub const STATISTIC_VARIANCE: Property<i64> = property!("HevcStatisticsFeedbackVariance");

/// `AMF_VIDEO_ENCODER_HEVC_BLOCK_QP_MAP`. Output: read it from the encoded buffer.
///
/// Header note: AMFInterface(AMFSurface); AMFSurface of format
/// AMF_SURFACE_GRAY32 containing block level QP values
pub const BLOCK_QP_MAP: Property<Surface> = property!("HevcBlockQpMap");

/// `AMF_VIDEO_ENCODER_HEVC_CAP_MAX_BITRATE`. Capability: read it from `Caps`.
///
/// Header note: amf_int64; Maximum bit rate in bits
pub const CAP_MAX_BITRATE: Property<i64> = property!("HevcMaxBitrate");

/// `AMF_VIDEO_ENCODER_HEVC_CAP_NUM_OF_STREAMS`. Capability: read it from `Caps`.
///
/// Header note: amf_int64; maximum number of encode streams supported
pub const CAP_NUM_OF_STREAMS: Property<i64> = property!("HevcNumOfStreams");

/// `AMF_VIDEO_ENCODER_HEVC_CAP_MAX_PROFILE`. Capability: read it from `Caps`.
///
/// Header note: amf_int64(AMF_VIDEO_ENCODER_HEVC_PROFILE_ENUM)
pub const CAP_MAX_PROFILE: Property<Profile> = property!("HevcMaxProfile");

/// `AMF_VIDEO_ENCODER_HEVC_CAP_MAX_TIER`. Capability: read it from `Caps`.
///
/// Header note: amf_int64(AMF_VIDEO_ENCODER_HEVC_TIER_ENUM) maximum profile
/// tier
pub const CAP_MAX_TIER: Property<Tier> = property!("HevcMaxTier");

/// `AMF_VIDEO_ENCODER_HEVC_CAP_MAX_LEVEL`. Capability: read it from `Caps`.
///
/// Header note: amf_int64 maximum profile level
pub const CAP_MAX_LEVEL: Property<i64> = property!("HevcMaxLevel");

/// `AMF_VIDEO_ENCODER_HEVC_CAP_MIN_REFERENCE_FRAMES`. Capability: read it from `Caps`.
///
/// Header note: amf_int64 minimum number of reference frames
pub const CAP_MIN_REFERENCE_FRAMES: Property<i64> = property!("HevcMinReferenceFrames");

/// `AMF_VIDEO_ENCODER_HEVC_CAP_MAX_REFERENCE_FRAMES`. Capability: read it from `Caps`.
///
/// Header note: amf_int64 maximum number of reference frames
pub const CAP_MAX_REFERENCE_FRAMES: Property<i64> = property!("HevcMaxReferenceFrames");

/// `AMF_VIDEO_ENCODER_HEVC_CAP_MAX_TEMPORAL_LAYERS`. Capability: read it from `Caps`.
///
/// Header note: amf_int64 maximum number of temporal layers
pub const CAP_MAX_TEMPORAL_LAYERS: Property<i64> = property!("HevcMaxTemporalLayers");

/// `AMF_VIDEO_ENCODER_HEVC_CAP_NUM_OF_HW_INSTANCES`. Capability: read it from `Caps`.
///
/// Header note: amf_int64 number of HW encoder instances
pub const CAP_NUM_OF_HW_INSTANCES: Property<i64> = property!("HevcNumOfHwInstances");

/// `AMF_VIDEO_ENCODER_HEVC_CAP_COLOR_CONVERSION`. Capability: read it from `Caps`.
///
/// Header note: amf_int64(AMF_ACCELERATION_TYPE) - type of supported color
/// conversion. default AMF_ACCEL_GPU
pub const CAP_COLOR_CONVERSION: Property<AccelerationType> = property!("HevcColorConversion");

/// `AMF_VIDEO_ENCODER_HEVC_CAP_PRE_ANALYSIS`. Capability: read it from `Caps`.
///
/// Header note: amf_bool - pre analysis module is available.
pub const CAP_PRE_ANALYSIS: Property<bool> = property!("HevcPreAnalysis");

/// `AMF_VIDEO_ENCODER_HEVC_CAP_ROI`. Capability: read it from `Caps`.
///
/// Header note: amf_bool - ROI map support is available.
pub const CAP_ROI: Property<bool> = property!("HevcROIMap");

/// `AMF_VIDEO_ENCODER_HEVC_CAP_MAX_THROUGHPUT`. Capability: read it from `Caps`.
///
/// Header note: amf_int64 - MAX throughput for HEVC encoder in MB (16 x 16
/// pixel)
pub const CAP_MAX_THROUGHPUT: Property<i64> = property!("HevcMaxThroughput");

/// `AMF_VIDEO_ENCODER_HEVC_CAP_REQUESTED_THROUGHPUT`. Capability: read it from `Caps`.
///
/// Header note: amf_int64 - Currently total requested throughput for HEVC
/// encode in MB (16 x 16 pixel)
pub const CAP_REQUESTED_THROUGHPUT: Property<i64> = property!("HevcRequestedThroughput");

/// `AMF_VIDEO_ENCODER_HEVC_CAP_QUERY_TIMEOUT_SUPPORT`. Capability: read it from `Caps`.
///
/// Header note: amf_bool - Timeout supported for QueryOutput call
pub const CAP_QUERY_TIMEOUT_SUPPORT: Property<bool> = property!("HevcQueryTimeoutSupport");

/// `AMF_VIDEO_ENCODER_HEVC_CAP_SUPPORT_SLICE_OUTPUT`. Capability: read it from `Caps`.
///
/// Header note: amf_bool - if slice output is supported
pub const CAP_SUPPORT_SLICE_OUTPUT: Property<bool> = property!("HevcSupportSliceOutput");

/// `AMF_VIDEO_ENCODER_HEVC_CAP_SUPPORT_SMART_ACCESS_VIDEO`. Capability: read it from `Caps`.
///
/// Header note: amf_bool; returns true if system supports SmartAccess Video
pub const CAP_SUPPORT_SMART_ACCESS_VIDEO: Property<bool> =
    property!("HevcEncoderSupportSmartAccessVideo");

/// `AMF_VIDEO_ENCODER_HEVC_MULTI_HW_INSTANCE_ENCODE`. Component property, static: set it before `init`.
///
/// Header note: amf_bool; flag to enable multi VCN encode.
pub const MULTI_HW_INSTANCE_ENCODE: Property<bool> = property!("HevcMultiHwInstanceEncode");
