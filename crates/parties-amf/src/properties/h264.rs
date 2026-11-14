//! Properties of the H.264 encoder, component `AMFVideoEncoderVCE_AVC`
//! (`components/VideoEncoderVCE.h`).
//
// The names, values and notes in this file are taken from `components/VideoEncoderVCE.h` of AMF
// SDK 1.5.0, which is under the MIT licence, copyright (c) Advanced Micro
// Devices, Inc.; the full notice is in `src/ffi.rs`.

use crate::data::{Buffer, Surface};
use crate::properties::color::{
    ColorBitDepth, ColorPrimaries, ColorProfile, MatrixCoefficients, TransferCharacteristic,
};
use crate::property::Property;
use crate::types::{AccelerationType, MemoryType, Rate, Ratio, Size};

amf_enum! {
    /// `AMF_VIDEO_ENCODER_USAGE_ENUM`.
    pub enum Usage {
        /// `AMF_VIDEO_ENCODER_USAGE_TRANSCODING`: fixed typo.
        Transcoding = 0,
        /// `AMF_VIDEO_ENCODER_USAGE_ULTRA_LOW_LATENCY`.
        UltraLowLatency = 1,
        /// `AMF_VIDEO_ENCODER_USAGE_LOW_LATENCY`.
        LowLatency = 2,
        /// `AMF_VIDEO_ENCODER_USAGE_WEBCAM`.
        Webcam = 3,
        /// `AMF_VIDEO_ENCODER_USAGE_HIGH_QUALITY`.
        HighQuality = 4,
        /// `AMF_VIDEO_ENCODER_USAGE_LOW_LATENCY_HIGH_QUALITY`.
        LowLatencyHighQuality = 5,
    }
}

amf_enum! {
    /// `AMF_VIDEO_ENCODER_PROFILE_ENUM`.
    pub enum Profile {
        /// `AMF_VIDEO_ENCODER_PROFILE_UNKNOWN`.
        Unknown = 0,
        /// `AMF_VIDEO_ENCODER_PROFILE_BASELINE`.
        Baseline = 66,
        /// `AMF_VIDEO_ENCODER_PROFILE_MAIN`.
        Main = 77,
        /// `AMF_VIDEO_ENCODER_PROFILE_HIGH`.
        High = 100,
        /// `AMF_VIDEO_ENCODER_PROFILE_CONSTRAINED_BASELINE`.
        ConstrainedBaseline = 256,
        /// `AMF_VIDEO_ENCODER_PROFILE_CONSTRAINED_HIGH`.
        ConstrainedHigh = 257,
    }
}

amf_enum! {
    /// `AMF_VIDEO_ENCODER_H264_LEVEL_ENUM`.
    pub enum Level {
        /// `AMF_H264_LEVEL__1`.
        L1 = 10,
        /// `AMF_H264_LEVEL__1_1`.
        L1_1 = 11,
        /// `AMF_H264_LEVEL__1_2`.
        L1_2 = 12,
        /// `AMF_H264_LEVEL__1_3`.
        L1_3 = 13,
        /// `AMF_H264_LEVEL__2`.
        L2 = 20,
        /// `AMF_H264_LEVEL__2_1`.
        L2_1 = 21,
        /// `AMF_H264_LEVEL__2_2`.
        L2_2 = 22,
        /// `AMF_H264_LEVEL__3`.
        L3 = 30,
        /// `AMF_H264_LEVEL__3_1`.
        L3_1 = 31,
        /// `AMF_H264_LEVEL__3_2`.
        L3_2 = 32,
        /// `AMF_H264_LEVEL__4`.
        L4 = 40,
        /// `AMF_H264_LEVEL__4_1`.
        L4_1 = 41,
        /// `AMF_H264_LEVEL__4_2`.
        L4_2 = 42,
        /// `AMF_H264_LEVEL__5`.
        L5 = 50,
        /// `AMF_H264_LEVEL__5_1`.
        L5_1 = 51,
        /// `AMF_H264_LEVEL__5_2`.
        L5_2 = 52,
        /// `AMF_H264_LEVEL__6`.
        L6 = 60,
        /// `AMF_H264_LEVEL__6_1`.
        L6_1 = 61,
        /// `AMF_H264_LEVEL__6_2`.
        L6_2 = 62,
    }
}

amf_enum! {
    /// `AMF_VIDEO_ENCODER_SCANTYPE_ENUM`.
    pub enum ScanType {
        /// `AMF_VIDEO_ENCODER_SCANTYPE_PROGRESSIVE`.
        Progressive = 0,
        /// `AMF_VIDEO_ENCODER_SCANTYPE_INTERLACED`.
        Interlaced = 1,
    }
}

amf_enum! {
    /// `AMF_VIDEO_ENCODER_RATE_CONTROL_METHOD_ENUM`.
    pub enum RateControlMethod {
        /// `AMF_VIDEO_ENCODER_RATE_CONTROL_METHOD_UNKNOWN`.
        Unknown = -1,
        /// `AMF_VIDEO_ENCODER_RATE_CONTROL_METHOD_CONSTANT_QP`.
        ConstantQp = 0,
        /// `AMF_VIDEO_ENCODER_RATE_CONTROL_METHOD_CBR`.
        Cbr = 1,
        /// `AMF_VIDEO_ENCODER_RATE_CONTROL_METHOD_PEAK_CONSTRAINED_VBR`.
        PeakConstrainedVbr = 2,
        /// `AMF_VIDEO_ENCODER_RATE_CONTROL_METHOD_LATENCY_CONSTRAINED_VBR`.
        LatencyConstrainedVbr = 3,
        /// `AMF_VIDEO_ENCODER_RATE_CONTROL_METHOD_QUALITY_VBR`.
        QualityVbr = 4,
        /// `AMF_VIDEO_ENCODER_RATE_CONTROL_METHOD_HIGH_QUALITY_VBR`.
        HighQualityVbr = 5,
        /// `AMF_VIDEO_ENCODER_RATE_CONTROL_METHOD_HIGH_QUALITY_CBR`.
        HighQualityCbr = 6,
    }
}

amf_enum! {
    /// `AMF_VIDEO_ENCODER_QUALITY_PRESET_ENUM`.
    pub enum QualityPreset {
        /// `AMF_VIDEO_ENCODER_QUALITY_PRESET_BALANCED`.
        Balanced = 0,
        /// `AMF_VIDEO_ENCODER_QUALITY_PRESET_SPEED`.
        Speed = 1,
        /// `AMF_VIDEO_ENCODER_QUALITY_PRESET_QUALITY`.
        Quality = 2,
        /// `AMF_VIDEO_ENCODER_QUALITY_PRESET_HIGH_QUALITY`.
        HighQuality = 3,
    }
}

amf_enum! {
    /// `AMF_VIDEO_ENCODER_PICTURE_STRUCTURE_ENUM`.
    pub enum PictureStructure {
        /// `AMF_VIDEO_ENCODER_PICTURE_STRUCTURE_NONE`.
        None = 0,
        /// `AMF_VIDEO_ENCODER_PICTURE_STRUCTURE_FRAME`.
        Frame = 1,
        /// `AMF_VIDEO_ENCODER_PICTURE_STRUCTURE_TOP_FIELD`.
        TopField = 2,
        /// `AMF_VIDEO_ENCODER_PICTURE_STRUCTURE_BOTTOM_FIELD`.
        BottomField = 3,
    }
}

amf_enum! {
    /// `AMF_VIDEO_ENCODER_PICTURE_TYPE_ENUM`.
    pub enum PictureType {
        /// `AMF_VIDEO_ENCODER_PICTURE_TYPE_NONE`.
        None = 0,
        /// `AMF_VIDEO_ENCODER_PICTURE_TYPE_SKIP`.
        Skip = 1,
        /// `AMF_VIDEO_ENCODER_PICTURE_TYPE_IDR`.
        Idr = 2,
        /// `AMF_VIDEO_ENCODER_PICTURE_TYPE_I`.
        I = 3,
        /// `AMF_VIDEO_ENCODER_PICTURE_TYPE_P`.
        P = 4,
        /// `AMF_VIDEO_ENCODER_PICTURE_TYPE_B`.
        B = 5,
    }
}

amf_enum! {
    /// `AMF_VIDEO_ENCODER_OUTPUT_DATA_TYPE_ENUM`.
    pub enum OutputDataType {
        /// `AMF_VIDEO_ENCODER_OUTPUT_DATA_TYPE_IDR`.
        Idr = 0,
        /// `AMF_VIDEO_ENCODER_OUTPUT_DATA_TYPE_I`.
        I = 1,
        /// `AMF_VIDEO_ENCODER_OUTPUT_DATA_TYPE_P`.
        P = 2,
        /// `AMF_VIDEO_ENCODER_OUTPUT_DATA_TYPE_B`.
        B = 3,
    }
}

amf_enum! {
    /// `AMF_VIDEO_ENCODER_PREENCODE_MODE_ENUM`.
    pub enum PreencodeMode {
        /// `AMF_VIDEO_ENCODER_PREENCODE_DISABLED`.
        Disabled = 0,
        /// `AMF_VIDEO_ENCODER_PREENCODE_ENABLED`.
        Enabled = 1,
    }
}

amf_enum! {
    /// `AMF_VIDEO_ENCODER_CODING_ENUM`.
    pub enum Coding {
        /// `AMF_VIDEO_ENCODER_UNDEFINED`: BASELINE = CALV; MAIN, HIGH = CABAC.
        Undefined = 0,
        /// `AMF_VIDEO_ENCODER_CABAC`.
        Cabac = 1,
        /// `AMF_VIDEO_ENCODER_CALV`.
        Calv = 2,
    }
}

amf_enum! {
    /// `AMF_VIDEO_ENCODER_PICTURE_TRANSFER_MODE_ENUM`.
    pub enum PictureTransferMode {
        /// `AMF_VIDEO_ENCODER_PICTURE_TRANSFER_MODE_OFF`.
        Off = 0,
        /// `AMF_VIDEO_ENCODER_PICTURE_TRANSFER_MODE_ON`.
        On = 1,
    }
}

amf_enum! {
    /// `AMF_VIDEO_ENCODER_LTR_MODE_ENUM`.
    pub enum LtrMode {
        /// `AMF_VIDEO_ENCODER_LTR_MODE_RESET_UNUSED`.
        ResetUnused = 0,
        /// `AMF_VIDEO_ENCODER_LTR_MODE_KEEP_UNUSED`.
        KeepUnused = 1,
    }
}

amf_enum! {
    /// `AMF_VIDEO_ENCODER_OUTPUT_MODE_ENUM`.
    pub enum OutputMode {
        /// `AMF_VIDEO_ENCODER_OUTPUT_MODE_FRAME`.
        Frame = 0,
        /// `AMF_VIDEO_ENCODER_OUTPUT_MODE_SLICE`.
        Slice = 1,
    }
}

amf_enum! {
    /// `AMF_VIDEO_ENCODER_OUTPUT_BUFFER_TYPE_ENUM`.
    pub enum OutputBufferType {
        /// `AMF_VIDEO_ENCODER_OUTPUT_BUFFER_TYPE_FRAME`.
        Frame = 0,
        /// `AMF_VIDEO_ENCODER_OUTPUT_BUFFER_TYPE_SLICE`.
        Slice = 1,
        /// `AMF_VIDEO_ENCODER_OUTPUT_BUFFER_TYPE_SLICE_LAST`.
        SliceLast = 2,
    }
}

/// `AMF_VIDEO_ENCODER_INSTANCE_INDEX`. Component property, static: set it before `init`.
///
/// Header note: amf_int64; selected HW instance idx
pub const INSTANCE_INDEX: Property<i64> = property!("EncoderInstance");

/// `AMF_VIDEO_ENCODER_FRAMESIZE`. Component property, static: set it before `init`.
///
/// Header note: AMFSize; default = 0,0; Frame size
pub const FRAMESIZE: Property<Size> = property!("FrameSize");

/// `AMF_VIDEO_ENCODER_EXTRADATA`. Component property, static: set it before `init`.
///
/// Header note: AMFInterface* - \> AMFBuffer*; SPS/PPS buffer in Annex B format
/// - read-only
pub const EXTRADATA: Property<Buffer> = property!("ExtraData");

/// `AMF_VIDEO_ENCODER_USAGE`. Component property, static: set it before `init`.
///
/// Header note: amf_int64(AMF_VIDEO_ENCODER_USAGE_ENUM); default = N/A; Encoder
/// usage type. fully configures parameter set.
pub const USAGE: Property<Usage> = property!("Usage");

/// `AMF_VIDEO_ENCODER_PROFILE`. Component property, static: set it before `init`.
///
/// Header note: amf_int64(AMF_VIDEO_ENCODER_PROFILE_ENUM) ; default =
/// AMF_VIDEO_ENCODER_PROFILE_MAIN;  H264 profile
pub const PROFILE: Property<Profile> = property!("Profile");

/// `AMF_VIDEO_ENCODER_PROFILE_LEVEL`. Component property, static: set it before `init`.
///
/// Header note: amf_int64(AMF_VIDEO_ENCODER_H264_LEVEL_ENUM); default =
/// AMF_H264_LEVEL__4_2; H264 level
pub const PROFILE_LEVEL: Property<Level> = property!("ProfileLevel");

/// `AMF_VIDEO_ENCODER_MAX_LTR_FRAMES`. Component property, static: set it before `init`.
///
/// Header note: amf_int64; default = 0; Max number of LTR frames
pub const MAX_LTR_FRAMES: Property<i64> = property!("MaxOfLTRFrames");

/// `AMF_VIDEO_ENCODER_LTR_MODE`. Component property, static: set it before `init`.
///
/// Header note: amf_int64(AMF_VIDEO_ENCODER_LTR_MODE_ENUM); default =
/// AMF_VIDEO_ENCODER_LTR_MODE_RESET_UNUSED; remove/keep unused LTRs (not
/// specified in property AMF_VIDEO_ENCODER_FORCE_LTR_REFERENCE_BITFIELD)
pub const LTR_MODE: Property<LtrMode> = property!("LTRMode");

/// `AMF_VIDEO_ENCODER_SCANTYPE`. Component property, static: set it before `init`.
///
/// Header note: amf_int64(AMF_VIDEO_ENCODER_SCANTYPE_ENUM); default =
/// AMF_VIDEO_ENCODER_SCANTYPE_PROGRESSIVE; indicates input stream type
pub const SCANTYPE: Property<ScanType> = property!("ScanType");

/// `AMF_VIDEO_ENCODER_MAX_NUM_REFRAMES`. Component property, static: set it before `init`.
///
/// Header note: amf_int64; Maximum number of reference frames
pub const MAX_NUM_REFRAMES: Property<i64> = property!("MaxNumRefFrames");

/// `AMF_VIDEO_ENCODER_MAX_CONSECUTIVE_BPICTURES`. Component property, static: set it before `init`.
///
/// Header note: amf_int64; Maximum number of consecutive B Pictures
pub const MAX_CONSECUTIVE_BPICTURES: Property<i64> = property!("MaxConsecutiveBPictures");

/// `AMF_VIDEO_ENCODER_ADAPTIVE_MINIGOP`. Component property, static: set it before `init`.
///
/// Header note: bool; default = false; Disable/Enable Adaptive MiniGOP
pub const ADAPTIVE_MINIGOP: Property<bool> = property!("AdaptiveMiniGOP");

/// `AMF_VIDEO_ENCODER_ASPECT_RATIO`. Component property, static: set it before `init`.
///
/// Header note: AMFRatio; default = 1, 1
pub const ASPECT_RATIO: Property<Ratio> = property!("AspectRatio");

/// `AMF_VIDEO_ENCODER_INPUT_FULL_RANGE_COLOR`. Component property, static: set it before `init`.
///
/// Header note: bool; default = false; indicates color range of RGB/YUV input
/// is FULL. e.g. for 8bit (0,255)
pub const INPUT_FULL_RANGE_COLOR: Property<bool> = property!("InputFullRangeColor");

/// `AMF_VIDEO_ENCODER_OUTPUT_FULL_RANGE_COLOR`. Component property, static: set it before `init`.
///
/// Header note: bool; default = false; indicates color range of YUV output is
/// FULL. e.g. for 8bit (0,255)
pub const OUTPUT_FULL_RANGE_COLOR: Property<bool> = property!("FullRangeColor");

/// `AMF_VIDEO_ENCODER_LOWLATENCY_MODE`. Component property, static: set it before `init`.
///
/// Header note: bool; default = false, enables low latency mode and POC mode 2
/// in the encoder
pub const LOWLATENCY_MODE: Property<bool> = property!("LowLatencyInternal");

/// `AMF_VIDEO_ENCODER_PRE_ANALYSIS_ENABLE`. Component property, static: set it before `init`.
///
/// Header note: bool; default = false; enables the pre-analysis module.
/// Currently only works in
/// AMF_VIDEO_ENCODER_RATE_CONTROL_METHOD_PEAK_CONSTRAINED_VBR mode. Refer to
/// AMF Video PreAnalysis API reference for more details.
pub const PRE_ANALYSIS_ENABLE: Property<bool> = property!("EnablePreAnalysis");

/// `AMF_VIDEO_ENCODER_PREENCODE_ENABLE`. Component property, static: set it before `init`.
///
/// Header note: amf_int64(AMF_VIDEO_ENCODER_PREENCODE_MODE_ENUM); default =
/// AMF_VIDEO_ENCODER_PREENCODE_DISABLED; enables pre-encode assisted rate
/// control
pub const PREENCODE_ENABLE: Property<PreencodeMode> = property!("RateControlPreanalysisEnable");

/// `AMF_VIDEO_ENCODER_RATE_CONTROL_METHOD`. Component property, static: set it before `init`.
///
/// Header note: amf_int64(AMF_VIDEO_ENCODER_RATE_CONTROL_METHOD_ENUM); default
/// = depends on USAGE; Rate Control Method
pub const RATE_CONTROL_METHOD: Property<RateControlMethod> = property!("RateControlMethod");

/// `AMF_VIDEO_ENCODER_QVBR_QUALITY_LEVEL`. Component property, static: set it before `init`.
///
/// Header note: amf_int64; default = 23; QVBR quality level; range = 1-51
pub const QVBR_QUALITY_LEVEL: Property<i64> = property!("QvbrQualityLevel");

/// `AMF_VIDEO_ENCODER_MAX_NUM_TEMPORAL_LAYERS`. Component property, static: set it before `init`.
///
/// Header note: amf_int64; default = 1; Max number of temporal layers.
pub const MAX_NUM_TEMPORAL_LAYERS: Property<i64> = property!("MaxNumOfTemporalLayers");

/// `AMF_VIDEO_ENCODER_QUALITY_PRESET`. Component property, static: set it before `init`.
///
/// Header note: amf_int64(AMF_VIDEO_ENCODER_QUALITY_PRESET_ENUM); default =
/// depends on USAGE; Quality Preset
pub const QUALITY_PRESET: Property<QualityPreset> = property!("QualityPreset");

/// `AMF_VIDEO_ENCODER_COLOR_BIT_DEPTH`. Component property, static: set it before `init`.
///
/// Header note: amf_int64(AMF_COLOR_BIT_DEPTH_ENUM); default =
/// AMF_COLOR_BIT_DEPTH_8
pub const COLOR_BIT_DEPTH: Property<ColorBitDepth> = property!("ColorBitDepth");

/// `AMF_VIDEO_ENCODER_INPUT_COLOR_PROFILE`. Component property, static: set it before `init`.
///
/// Header note: amf_int64(AMF_VIDEO_CONVERTER_COLOR_PROFILE_ENUM); default =
/// AMF_VIDEO_CONVERTER_COLOR_PROFILE_UNKNOWN - mean AUTO by size
pub const INPUT_COLOR_PROFILE: Property<ColorProfile> = property!("InColorProfile");

/// `AMF_VIDEO_ENCODER_INPUT_TRANSFER_CHARACTERISTIC`. Component property, static: set it before `init`.
///
/// Header note: amf_int64(AMF_COLOR_TRANSFER_CHARACTERISTIC_ENUM); default =
/// AMF_COLOR_TRANSFER_CHARACTERISTIC_UNDEFINED, ISO/IEC 23001-8_2013 ?7.2 See
/// VideoDecoderUVD.h for enum
pub const INPUT_TRANSFER_CHARACTERISTIC: Property<TransferCharacteristic> =
    property!("InColorTransferChar");

/// `AMF_VIDEO_ENCODER_INPUT_COLOR_PRIMARIES`. Component property, static: set it before `init`.
///
/// Header note: amf_int64(AMF_COLOR_PRIMARIES_ENUM); default =
/// AMF_COLOR_PRIMARIES_UNDEFINED, ISO/IEC 23001-8_2013 Section 7.1 See
/// ColorSpace.h for enum
pub const INPUT_COLOR_PRIMARIES: Property<ColorPrimaries> = property!("InColorPrimaries");

/// `AMF_VIDEO_ENCODER_INPUT_HDR_METADATA`. Component property, static: set it before `init`.
///
/// Header note: AMFBuffer containing AMFHDRMetadata; default NULL
pub const INPUT_HDR_METADATA: Property<Buffer> = property!("InHDRMetadata");

/// `AMF_VIDEO_ENCODER_INPUT_MATRIX_COEFF`. Component property, static: set it before `init`.
///
/// Header note: amf_int64(AMF_COLOR_MATRIX_COEFF_ENUM); default =
/// AMF_COLOR_MATRIX_COEFF_UNKNOWN - mean AUTO by size
pub const INPUT_MATRIX_COEFF: Property<MatrixCoefficients> = property!("InMatrixCoeff");

/// `AMF_VIDEO_ENCODER_OUTPUT_COLOR_PROFILE`. Component property, static: set it before `init`.
///
/// Header note: amf_int64(AMF_VIDEO_CONVERTER_COLOR_PROFILE_ENUM); default =
/// AMF_VIDEO_CONVERTER_COLOR_PROFILE_UNKNOWN - mean AUTO by size
pub const OUTPUT_COLOR_PROFILE: Property<ColorProfile> = property!("OutColorProfile");

/// `AMF_VIDEO_ENCODER_OUTPUT_TRANSFER_CHARACTERISTIC`. Component property, static: set it before `init`.
///
/// Header note: amf_int64(AMF_COLOR_TRANSFER_CHARACTERISTIC_ENUM); default =
/// AMF_COLOR_TRANSFER_CHARACTERISTIC_UNDEFINED, ISO/IEC 23001-8_2013 Section
/// 7.2 See VideoDecoderUVD.h for enum
pub const OUTPUT_TRANSFER_CHARACTERISTIC: Property<TransferCharacteristic> =
    property!("OutColorTransferChar");

/// `AMF_VIDEO_ENCODER_OUTPUT_COLOR_PRIMARIES`. Component property, static: set it before `init`.
///
/// Header note: amf_int64(AMF_COLOR_PRIMARIES_ENUM); default =
/// AMF_COLOR_PRIMARIES_UNDEFINED, ISO/IEC 23001-8_2013 Section 7.1 See
/// ColorSpace.h for enum
pub const OUTPUT_COLOR_PRIMARIES: Property<ColorPrimaries> = property!("OutColorPrimaries");

/// `AMF_VIDEO_ENCODER_OUTPUT_HDR_METADATA`. Component property, static: set it before `init`.
///
/// Header note: AMFBuffer containing AMFHDRMetadata; default NULL
pub const OUTPUT_HDR_METADATA: Property<Buffer> = property!("OutHDRMetadata");

/// `AMF_VIDEO_ENCODER_OUTPUT_MATRIX_COEFF`. Component property, static: set it before `init`.
///
/// Header note: amf_int64(AMF_COLOR_MATRIX_COEFF_ENUM); default =
/// AMF_COLOR_MATRIX_COEFF_UNKNOWN - mean AUTO by size
pub const OUTPUT_MATRIX_COEFF: Property<MatrixCoefficients> = property!("OutMatrixCoeff");

/// `AMF_VIDEO_ENCODER_OUTPUT_MODE`. Component property, static: set it before `init`.
///
/// Header note: amf_int64(AMF_VIDEO_ENCODER_OUTPUT_MODE_ENUM); default =
/// AMF_VIDEO_ENCODER_OUTPUT_MODE_FRAME - defines encoder output mode
pub const OUTPUT_MODE: Property<OutputMode> = property!("OutputMode");

/// `AMF_VIDEO_ENCODER_FRAMERATE`. Component property, dynamic: it can change after `init`.
///
/// Header note: AMFRate; default = depends on usage; Frame Rate
pub const FRAMERATE: Property<Rate> = property!("FrameRate");

/// `AMF_VIDEO_ENCODER_B_PIC_DELTA_QP`. Component property, dynamic: it can change after `init`.
///
/// Header note: amf_int64; default = depends on USAGE; B-picture Delta
pub const B_PIC_DELTA_QP: Property<i64> = property!("BPicturesDeltaQP");

/// `AMF_VIDEO_ENCODER_REF_B_PIC_DELTA_QP`. Component property, dynamic: it can change after `init`.
///
/// Header note: amf_int64; default = depends on USAGE; Reference B-picture
/// Delta
pub const REF_B_PIC_DELTA_QP: Property<i64> = property!("ReferenceBPicturesDeltaQP");

/// `AMF_VIDEO_ENCODER_ENFORCE_HRD`. Component property, dynamic: it can change after `init`.
///
/// Header note: bool; default = depends on USAGE; Enforce HRD
pub const ENFORCE_HRD: Property<bool> = property!("EnforceHRD");

/// `AMF_VIDEO_ENCODER_FILLER_DATA_ENABLE`. Component property, dynamic: it can change after `init`.
///
/// Header note: bool; default = false; Filler Data Enable
pub const FILLER_DATA_ENABLE: Property<bool> = property!("FillerDataEnable");

/// `AMF_VIDEO_ENCODER_ENABLE_VBAQ`. Component property, dynamic: it can change after `init`.
///
/// Header note: bool; default = depends on USAGE; Enable VBAQ
pub const ENABLE_VBAQ: Property<bool> = property!("EnableVBAQ");

/// `AMF_VIDEO_ENCODER_HIGH_MOTION_QUALITY_BOOST_ENABLE`. Component property, dynamic: it can change after `init`.
///
/// Header note: bool; default = depends on USAGE; Enable High motion quality
/// boost mode
pub const HIGH_MOTION_QUALITY_BOOST_ENABLE: Property<bool> =
    property!("HighMotionQualityBoostEnable");

/// `AMF_VIDEO_ENCODER_VBV_BUFFER_SIZE`. Component property, dynamic: it can change after `init`.
///
/// Header note: amf_int64; default = depends on USAGE; VBV Buffer Size in bits
pub const VBV_BUFFER_SIZE: Property<i64> = property!("VBVBufferSize");

/// `AMF_VIDEO_ENCODER_INITIAL_VBV_BUFFER_FULLNESS`. Component property, dynamic: it can change after `init`.
///
/// Header note: amf_int64; default =  64; Initial VBV Buffer Fullness 0=0%
/// 64=100%
pub const INITIAL_VBV_BUFFER_FULLNESS: Property<i64> = property!("InitialVBVBufferFullness");

/// `AMF_VIDEO_ENCODER_MAX_AU_SIZE`. Component property, dynamic: it can change after `init`.
///
/// Header note: amf_int64; default = 0; Max AU Size in bits
pub const MAX_AU_SIZE: Property<i64> = property!("MaxAUSize");

/// `AMF_VIDEO_ENCODER_MIN_QP`. Component property, dynamic: it can change after `init`.
///
/// Header note: amf_int64; default = depends on USAGE; Min QP; range = 0-51
pub const MIN_QP: Property<i64> = property!("MinQP");

/// `AMF_VIDEO_ENCODER_MAX_QP`. Component property, dynamic: it can change after `init`.
///
/// Header note: amf_int64; default = depends on USAGE; Max QP; range = 0-51
pub const MAX_QP: Property<i64> = property!("MaxQP");

/// `AMF_VIDEO_ENCODER_QP_I`. Component property, dynamic: it can change after `init`.
///
/// Header note: amf_int64; default = 22; I-frame QP; range = 0-51
pub const QP_I: Property<i64> = property!("QPI");

/// `AMF_VIDEO_ENCODER_QP_P`. Component property, dynamic: it can change after `init`.
///
/// Header note: amf_int64; default = 22; P-frame QP; range = 0-51
pub const QP_P: Property<i64> = property!("QPP");

/// `AMF_VIDEO_ENCODER_QP_B`. Component property, dynamic: it can change after `init`.
///
/// Header note: amf_int64; default = 22; B-frame QP; range = 0-51
pub const QP_B: Property<i64> = property!("QPB");

/// `AMF_VIDEO_ENCODER_TARGET_BITRATE`. Component property, dynamic: it can change after `init`.
///
/// Header note: amf_int64; default = depends on USAGE; Target bit rate in bits
pub const TARGET_BITRATE: Property<i64> = property!("TargetBitrate");

/// `AMF_VIDEO_ENCODER_PEAK_BITRATE`. Component property, dynamic: it can change after `init`.
///
/// Header note: amf_int64; default = depends on USAGE; Peak bit rate in bits
pub const PEAK_BITRATE: Property<i64> = property!("PeakBitrate");

/// `AMF_VIDEO_ENCODER_RATE_CONTROL_SKIP_FRAME_ENABLE`. Component property, dynamic: it can change after `init`.
///
/// Header note: bool; default =  depends on USAGE; Rate Control Based Frame
/// Skip
pub const RATE_CONTROL_SKIP_FRAME_ENABLE: Property<bool> = property!("RateControlSkipFrameEnable");

/// `AMF_VIDEO_ENCODER_HEADER_INSERTION_SPACING`. Component property, dynamic: it can change after `init`.
///
/// Header note: amf_int64; default = depends on USAGE; Header Insertion
/// Spacing; range 0-1000
pub const HEADER_INSERTION_SPACING: Property<i64> = property!("HeaderInsertionSpacing");

/// `AMF_VIDEO_ENCODER_B_PIC_PATTERN`. Component property, dynamic: it can change after `init`.
///
/// Header note: amf_int64; default = 0; B-picture Pattern (number of B-Frames)
pub const B_PIC_PATTERN: Property<i64> = property!("BPicturesPattern");

/// `AMF_VIDEO_ENCODER_DE_BLOCKING_FILTER`. Component property, dynamic: it can change after `init`.
///
/// Header note: bool; default = depends on USAGE; De-blocking Filter
pub const DE_BLOCKING_FILTER: Property<bool> = property!("DeBlockingFilter");

/// `AMF_VIDEO_ENCODER_B_REFERENCE_ENABLE`. Component property, dynamic: it can change after `init`.
///
/// Header note: bool; default = true; Enable Refrence to B-frames
pub const B_REFERENCE_ENABLE: Property<bool> = property!("BReferenceEnable");

/// `AMF_VIDEO_ENCODER_IDR_PERIOD`. Component property, dynamic: it can change after `init`.
///
/// Header note: amf_int64; default = depends on USAGE; IDR Period in frames
pub const IDR_PERIOD: Property<i64> = property!("IDRPeriod");

/// `AMF_VIDEO_ENCODER_INTRA_PERIOD`. Component property, dynamic: it can change after `init`.
///
/// Header note: amf_int64; default = 0; Intra period in frames
pub const INTRA_PERIOD: Property<i64> = property!("IntraPeriod");

/// `AMF_VIDEO_ENCODER_INTRA_REFRESH_NUM_MBS_PER_SLOT`. Component property, dynamic: it can change after `init`.
///
/// Header note: amf_int64; default = depends on USAGE; Intra Refresh MBs Number
/// Per Slot in Macroblocks
pub const INTRA_REFRESH_NUM_MBS_PER_SLOT: Property<i64> = property!("IntraRefreshMBsNumberPerSlot");

/// `AMF_VIDEO_ENCODER_SLICES_PER_FRAME`. Component property, dynamic: it can change after `init`.
///
/// Header note: amf_int64; default = 1; Number of slices Per Frame
pub const SLICES_PER_FRAME: Property<i64> = property!("SlicesPerFrame");

/// `AMF_VIDEO_ENCODER_CABAC_ENABLE`. Component property, dynamic: it can change after `init`.
///
/// Header note: amf_int64(AMF_VIDEO_ENCODER_CODING_ENUM) default =
/// AMF_VIDEO_ENCODER_UNDEFINED
pub const CABAC_ENABLE: Property<Coding> = property!("CABACEnable");

/// `AMF_VIDEO_ENCODER_MOTION_HALF_PIXEL`. Component property, dynamic: it can change after `init`.
///
/// Header note: bool; default= true; Half Pixel
pub const MOTION_HALF_PIXEL: Property<bool> = property!("HalfPixel");

/// `AMF_VIDEO_ENCODER_MOTION_QUARTERPIXEL`. Component property, dynamic: it can change after `init`.
///
/// Header note: bool; default= true; Quarter Pixel
pub const MOTION_QUARTERPIXEL: Property<bool> = property!("QuarterPixel");

/// `AMF_VIDEO_ENCODER_NUM_TEMPORAL_ENHANCMENT_LAYERS`. Component property, dynamic: it can change after `init`.
///
/// Header note: amf_int64; default = 1; range = 1-MaxTemporalLayers; Number of
/// temporal Layers (SVC)
pub const NUM_TEMPORAL_ENHANCMENT_LAYERS: Property<i64> =
    property!("NumOfTemporalEnhancmentLayers");

/// `AMF_VIDEO_ENCODER_PICTURE_TRANSFER_MODE`. Component property, dynamic: it can change after `init`.
///
/// Header note: amf_int64(AMF_VIDEO_ENCODER_PICTURE_TRANSFER_MODE_ENUM);
/// default = AMF_VIDEO_ENCODER_PICTURE_TRANSFER_MODE_OFF - whether to exchange
/// reference/reconstructed pic between encoder and application
pub const PICTURE_TRANSFER_MODE: Property<PictureTransferMode> = property!("PicTransferMode");

/// `AMF_VIDEO_ENCODER_QUERY_TIMEOUT`. Component property, dynamic: it can change after `init`.
///
/// Header note: amf_int64; default = 0 (no wait); timeout for QueryOutput call
/// in ms.
pub const QUERY_TIMEOUT: Property<i64> = property!("QueryTimeout");

/// `AMF_VIDEO_ENCODER_MEMORY_TYPE`. Component property, dynamic: it can change after `init`.
///
/// Header note: amf_int64(AMF_MEMORY_TYPE) , default is AMF_MEMORY_UNKNOWN,
/// Values : AMF_MEMORY_DX11, AMF_MEMORY_DX9, AMF_MEMORY_VULKAN or
/// AMF_MEMORY_UNKNOWN (auto)
pub const MEMORY_TYPE: Property<MemoryType> = property!("EncoderMemoryType");

/// `AMF_VIDEO_ENCODER_ENABLE_SMART_ACCESS_VIDEO`. Component property, dynamic: it can change after `init`.
///
/// Header note: amf_bool; default = false; true = enables smart access video
/// feature
pub const ENABLE_SMART_ACCESS_VIDEO: Property<bool> = property!("EnableEncoderSmartAccessVideo");

/// `AMF_VIDEO_ENCODER_INPUT_QUEUE_SIZE`. Component property, dynamic: it can change after `init`.
///
/// Header note: amf_int64; default 16; Set amf input queue size
pub const INPUT_QUEUE_SIZE: Property<i64> = property!("InputQueueSize");

/// `AMF_VIDEO_ENCODER_END_OF_SEQUENCE`. Per frame: set it on the input surface.
///
/// Header note: bool; default = false; generate end of sequence
pub const END_OF_SEQUENCE: Property<bool> = property!("EndOfSequence");

/// `AMF_VIDEO_ENCODER_END_OF_STREAM`. Per frame: set it on the input surface.
///
/// Header note: bool; default = false; generate end of stream
pub const END_OF_STREAM: Property<bool> = property!("EndOfStream");

/// `AMF_VIDEO_ENCODER_FORCE_PICTURE_TYPE`. Per frame: set it on the input surface.
///
/// Header note: amf_int64(AMF_VIDEO_ENCODER_PICTURE_TYPE_ENUM); default =
/// AMF_VIDEO_ENCODER_PICTURE_TYPE_NONE; generate particular picture type
pub const FORCE_PICTURE_TYPE: Property<PictureType> = property!("ForcePictureType");

/// `AMF_VIDEO_ENCODER_INSERT_AUD`. Per frame: set it on the input surface.
///
/// Header note: bool; default = false; insert AUD
pub const INSERT_AUD: Property<bool> = property!("InsertAUD");

/// `AMF_VIDEO_ENCODER_INSERT_SPS`. Per frame: set it on the input surface.
///
/// Header note: bool; default = false; insert SPS
pub const INSERT_SPS: Property<bool> = property!("InsertSPS");

/// `AMF_VIDEO_ENCODER_INSERT_PPS`. Per frame: set it on the input surface.
///
/// Header note: bool; default = false; insert PPS
pub const INSERT_PPS: Property<bool> = property!("InsertPPS");

/// `AMF_VIDEO_ENCODER_PICTURE_STRUCTURE`. Per frame: set it on the input surface.
///
/// Header note: amf_int64(AMF_VIDEO_ENCODER_PICTURE_STRUCTURE_ENUM); default =
/// AMF_VIDEO_ENCODER_PICTURE_STRUCTURE_FRAME; indicate picture type
pub const PICTURE_STRUCTURE: Property<PictureStructure> = property!("PictureStructure");

/// `AMF_VIDEO_ENCODER_MARK_CURRENT_WITH_LTR_INDEX`. Per frame: set it on the input surface.
///
/// Header note: amf_int64; default = N/A; Mark current frame with LTR index
pub const MARK_CURRENT_WITH_LTR_INDEX: Property<i64> = property!("MarkCurrentWithLTRIndex");

/// `AMF_VIDEO_ENCODER_FORCE_LTR_REFERENCE_BITFIELD`. Per frame: set it on the input surface.
///
/// Header note: amf_int64; default = 0; force LTR bit-field
pub const FORCE_LTR_REFERENCE_BITFIELD: Property<i64> = property!("ForceLTRReferenceBitfield");

/// `AMF_VIDEO_ENCODER_ROI_DATA`. Per frame: set it on the input surface.
///
/// Header note: 2D AMFSurface, surface format: AMF_SURFACE_GRAY32; Importance
/// value for each 16x16 macro block ranges from '0' (least important) to '10'
/// (most important), stored in 32bit unsigned format.
pub const ROI_DATA: Property<Surface> = property!("ROIData");

/// `AMF_VIDEO_ENCODER_REFERENCE_PICTURE`. Per frame: set it on the input surface.
///
/// Header note: AMFInterface(AMFSurface); surface used for frame injection
pub const REFERENCE_PICTURE: Property<Surface> = property!("ReferencePicture");

/// `AMF_VIDEO_ENCODER_PSNR_FEEDBACK`. Per frame: set it on the input surface.
///
/// Header note: amf_bool; default = false; Signal encoder to calculate PSNR
/// score
pub const PSNR_FEEDBACK: Property<bool> = property!("PSNRFeedback");

/// `AMF_VIDEO_ENCODER_SSIM_FEEDBACK`. Per frame: set it on the input surface.
///
/// Header note: amf_bool; default = false; Signal encoder to calculate SSIM
/// score
pub const SSIM_FEEDBACK: Property<bool> = property!("SSIMFeedback");

/// `AMF_VIDEO_ENCODER_STATISTICS_FEEDBACK`. Per frame: set it on the input surface.
///
/// Header note: amf_bool; default = false; Signal encoder to collect and
/// feedback statistics
pub const STATISTICS_FEEDBACK: Property<bool> = property!("StatisticsFeedback");

/// `AMF_VIDEO_ENCODER_BLOCK_QP_FEEDBACK`. Per frame: set it on the input surface.
///
/// Header note: amf_bool; default = false; Signal encoder to collect and
/// feedback block level QP values
pub const BLOCK_QP_FEEDBACK: Property<bool> = property!("BlockQpFeedback");

/// `AMF_VIDEO_ENCODER_OUTPUT_DATA_TYPE`. Output: read it from the encoded buffer.
///
/// Header note: amf_int64(AMF_VIDEO_ENCODER_OUTPUT_DATA_TYPE_ENUM); default =
/// N/A
pub const OUTPUT_DATA_TYPE: Property<OutputDataType> = property!("OutputDataType");

/// `AMF_VIDEO_ENCODER_OUTPUT_MARKED_LTR_INDEX`. Output: read it from the encoded buffer.
///
/// Header note: amf_int64; default = -1; Marked LTR index
pub const OUTPUT_MARKED_LTR_INDEX: Property<i64> = property!("MarkedLTRIndex");

/// `AMF_VIDEO_ENCODER_OUTPUT_REFERENCED_LTR_INDEX_BITFIELD`. Output: read it from the encoded buffer.
///
/// Header note: amf_int64; default = 0; referenced LTR bit-field
pub const OUTPUT_REFERENCED_LTR_INDEX_BITFIELD: Property<i64> =
    property!("ReferencedLTRIndexBitfield");

/// `AMF_VIDEO_ENCODER_OUTPUT_TEMPORAL_LAYER`. Output: read it from the encoded buffer.
///
/// Header note: amf_int64; Temporal layer
pub const OUTPUT_TEMPORAL_LAYER: Property<i64> = property!("OutputTemporalLayer");

/// `AMF_VIDEO_ENCODER_OUTPUT_BUFFER_TYPE`. Output: read it from the encoded buffer.
///
/// Header note: amf_int64(AMF_VIDEO_ENCODER_OUTPUT_BUFFER_TYPE_ENUM); encoder
/// output buffer type
pub const OUTPUT_BUFFER_TYPE: Property<OutputBufferType> = property!("OutputBufferType");

/// `AMF_VIDEO_ENCODER_PRESENTATION_TIME_STAMP`. Output: read it from the encoded buffer.
///
/// Header note: amf_int64; Presentation time stamp (PTS)
pub const PRESENTATION_TIME_STAMP: Property<i64> = property!("PresentationTimeStamp");

/// `AMF_VIDEO_ENCODER_RECONSTRUCTED_PICTURE`. Output: read it from the encoded buffer.
///
/// Header note: AMFInterface(AMFSurface); returns reconstructed picture as an
/// AMFSurface attached to the output buffer as property
/// AMF_VIDEO_ENCODER_RECONSTRUCTED_PICTURE of AMFInterface type
pub const RECONSTRUCTED_PICTURE: Property<Surface> = property!("ReconstructedPicture");

/// `AMF_VIDEO_ENCODER_STATISTIC_PSNR_Y`. Output: read it from the encoded buffer.
///
/// Header note: double; PSNR Y
pub const STATISTIC_PSNR_Y: Property<f64> = property!("PSNRY");

/// `AMF_VIDEO_ENCODER_STATISTIC_PSNR_U`. Output: read it from the encoded buffer.
///
/// Header note: double; PSNR U
pub const STATISTIC_PSNR_U: Property<f64> = property!("PSNRU");

/// `AMF_VIDEO_ENCODER_STATISTIC_PSNR_V`. Output: read it from the encoded buffer.
///
/// Header note: double; PSNR V
pub const STATISTIC_PSNR_V: Property<f64> = property!("PSNRV");

/// `AMF_VIDEO_ENCODER_STATISTIC_PSNR_ALL`. Output: read it from the encoded buffer.
///
/// Header note: double; PSNR All
pub const STATISTIC_PSNR_ALL: Property<f64> = property!("PSNRALL");

/// `AMF_VIDEO_ENCODER_STATISTIC_SSIM_Y`. Output: read it from the encoded buffer.
///
/// Header note: double; SSIM Y
pub const STATISTIC_SSIM_Y: Property<f64> = property!("SSIMY");

/// `AMF_VIDEO_ENCODER_STATISTIC_SSIM_U`. Output: read it from the encoded buffer.
///
/// Header note: double; SSIM U
pub const STATISTIC_SSIM_U: Property<f64> = property!("SSIMU");

/// `AMF_VIDEO_ENCODER_STATISTIC_SSIM_V`. Output: read it from the encoded buffer.
///
/// Header note: double; SSIM V
pub const STATISTIC_SSIM_V: Property<f64> = property!("SSIMV");

/// `AMF_VIDEO_ENCODER_STATISTIC_SSIM_ALL`. Output: read it from the encoded buffer.
///
/// Header note: double; SSIM ALL
pub const STATISTIC_SSIM_ALL: Property<f64> = property!("SSIMALL");

/// `AMF_VIDEO_ENCODER_STATISTIC_FRAME_QP`. Output: read it from the encoded buffer.
///
/// Header note: amf_int64; Rate control base frame/initial QP
pub const STATISTIC_FRAME_QP: Property<i64> = property!("StatisticsFeedbackFrameQP");

/// `AMF_VIDEO_ENCODER_STATISTIC_AVERAGE_QP`. Output: read it from the encoded buffer.
///
/// Header note: amf_int64; Average calculated QP of all encoded MBs in a
/// picture. Value may be different from the one reported by bitstream analyzer
/// when there are skipped MBs.
pub const STATISTIC_AVERAGE_QP: Property<i64> = property!("StatisticsFeedbackAvgQP");

/// `AMF_VIDEO_ENCODER_STATISTIC_MAX_QP`. Output: read it from the encoded buffer.
///
/// Header note: amf_int64; Max calculated QP among all encoded MBs in a
/// picture. Value may be different from the one reported by bitstream analyzer
/// when there are skipped MBs.
pub const STATISTIC_MAX_QP: Property<i64> = property!("StatisticsFeedbackMaxQP");

/// `AMF_VIDEO_ENCODER_STATISTIC_MIN_QP`. Output: read it from the encoded buffer.
///
/// Header note: amf_int64; Min calculated QP among all encoded MBs in a
/// picture. Value may be different from the one reported by bitstream analyzer
/// when there are skipped MBs.
pub const STATISTIC_MIN_QP: Property<i64> = property!("StatisticsFeedbackMinQP");

/// `AMF_VIDEO_ENCODER_STATISTIC_PIX_NUM_INTRA`. Output: read it from the encoded buffer.
///
/// Header note: amf_int64; Number of the intra encoded pixels
pub const STATISTIC_PIX_NUM_INTRA: Property<i64> = property!("StatisticsFeedbackPixNumIntra");

/// `AMF_VIDEO_ENCODER_STATISTIC_PIX_NUM_INTER`. Output: read it from the encoded buffer.
///
/// Header note: amf_int64; Number of the inter encoded pixels
pub const STATISTIC_PIX_NUM_INTER: Property<i64> = property!("StatisticsFeedbackPixNumInter");

/// `AMF_VIDEO_ENCODER_STATISTIC_PIX_NUM_SKIP`. Output: read it from the encoded buffer.
///
/// Header note: amf_int64; Number of the skip mode pixels
pub const STATISTIC_PIX_NUM_SKIP: Property<i64> = property!("StatisticsFeedbackPixNumSkip");

/// `AMF_VIDEO_ENCODER_STATISTIC_BITCOUNT_RESIDUAL`. Output: read it from the encoded buffer.
///
/// Header note: amf_int64; The bit count that corresponds to residual data
pub const STATISTIC_BITCOUNT_RESIDUAL: Property<i64> =
    property!("StatisticsFeedbackBitcountResidual");

/// `AMF_VIDEO_ENCODER_STATISTIC_BITCOUNT_MOTION`. Output: read it from the encoded buffer.
///
/// Header note: amf_int64; The bit count that corresponds to motion vectors
pub const STATISTIC_BITCOUNT_MOTION: Property<i64> = property!("StatisticsFeedbackBitcountMotion");

/// `AMF_VIDEO_ENCODER_STATISTIC_BITCOUNT_INTER`. Output: read it from the encoded buffer.
///
/// Header note: amf_int64; The bit count that are assigned to inter MBs
pub const STATISTIC_BITCOUNT_INTER: Property<i64> = property!("StatisticsFeedbackBitcountInter");

/// `AMF_VIDEO_ENCODER_STATISTIC_BITCOUNT_INTRA`. Output: read it from the encoded buffer.
///
/// Header note: amf_int64; The bit count that are assigned to intra MBs
pub const STATISTIC_BITCOUNT_INTRA: Property<i64> = property!("StatisticsFeedbackBitcountIntra");

/// `AMF_VIDEO_ENCODER_STATISTIC_BITCOUNT_ALL_MINUS_HEADER`. Output: read it from the encoded buffer.
///
/// Header note: amf_int64; The bit count of the bitstream excluding header
pub const STATISTIC_BITCOUNT_ALL_MINUS_HEADER: Property<i64> =
    property!("StatisticsFeedbackBitcountAllMinusHeader");

/// `AMF_VIDEO_ENCODER_STATISTIC_MV_X`. Output: read it from the encoded buffer.
///
/// Header note: amf_int64; Accumulated absolute values of horizontal MV's
pub const STATISTIC_MV_X: Property<i64> = property!("StatisticsFeedbackMvX");

/// `AMF_VIDEO_ENCODER_STATISTIC_MV_Y`. Output: read it from the encoded buffer.
///
/// Header note: amf_int64; Accumulated absolute values of vertical MV's
pub const STATISTIC_MV_Y: Property<i64> = property!("StatisticsFeedbackMvY");

/// `AMF_VIDEO_ENCODER_STATISTIC_RD_COST_FINAL`. Output: read it from the encoded buffer.
///
/// Header note: amf_int64; Frame level final RD cost for full encoding
pub const STATISTIC_RD_COST_FINAL: Property<i64> = property!("StatisticsFeedbackRdCostFinal");

/// `AMF_VIDEO_ENCODER_STATISTIC_RD_COST_INTRA`. Output: read it from the encoded buffer.
///
/// Header note: amf_int64; Frame level intra RD cost for full encoding
pub const STATISTIC_RD_COST_INTRA: Property<i64> = property!("StatisticsFeedbackRdCostIntra");

/// `AMF_VIDEO_ENCODER_STATISTIC_RD_COST_INTER`. Output: read it from the encoded buffer.
///
/// Header note: amf_int64; Frame level inter RD cost for full encoding
pub const STATISTIC_RD_COST_INTER: Property<i64> = property!("StatisticsFeedbackRdCostInter");

/// `AMF_VIDEO_ENCODER_STATISTIC_SATD_FINAL`. Output: read it from the encoded buffer.
///
/// Header note: amf_int64; Frame level final SATD for full encoding
pub const STATISTIC_SATD_FINAL: Property<i64> = property!("StatisticsFeedbackSatdFinal");

/// `AMF_VIDEO_ENCODER_STATISTIC_SATD_INTRA`. Output: read it from the encoded buffer.
///
/// Header note: amf_int64; Frame level intra SATD for full encoding
pub const STATISTIC_SATD_INTRA: Property<i64> = property!("StatisticsFeedbackSatdIntra");

/// `AMF_VIDEO_ENCODER_STATISTIC_SATD_INTER`. Output: read it from the encoded buffer.
///
/// Header note: amf_int64; Frame level inter SATD for full encoding
pub const STATISTIC_SATD_INTER: Property<i64> = property!("StatisticsFeedbackSatdInter");

/// `AMF_VIDEO_ENCODER_STATISTIC_VARIANCE`. Output: read it from the encoded buffer.
///
/// Header note: amf_int64; Frame level variance for full encoding
pub const STATISTIC_VARIANCE: Property<i64> = property!("StatisticsFeedbackVariance");

/// `AMF_VIDEO_ENCODER_BLOCK_QP_MAP`. Output: read it from the encoded buffer.
///
/// Header note: AMFInterface(AMFSurface); AMFSurface of format
/// AMF_SURFACE_GRAY32 containing block level QP values
pub const BLOCK_QP_MAP: Property<Surface> = property!("BlockQpMap");

/// `AMF_VIDEO_ENCODER_CAP_MAX_BITRATE`. Capability: read it from `Caps`.
///
/// Header note: amf_int64; Maximum bit rate in bits
pub const CAP_MAX_BITRATE: Property<i64> = property!("MaxBitrate");

/// `AMF_VIDEO_ENCODER_CAP_NUM_OF_STREAMS`. Capability: read it from `Caps`.
///
/// Header note: amf_int64; maximum number of encode streams supported
pub const CAP_NUM_OF_STREAMS: Property<i64> = property!("NumOfStreams");

/// `AMF_VIDEO_ENCODER_CAP_MAX_PROFILE`. Capability: read it from `Caps`.
///
/// Header note: AMF_VIDEO_ENCODER_PROFILE_ENUM
pub const CAP_MAX_PROFILE: Property<Profile> = property!("MaxProfile");

/// `AMF_VIDEO_ENCODER_CAP_MAX_LEVEL`. Capability: read it from `Caps`.
///
/// Header note: amf_int64 maximum profile level
pub const CAP_MAX_LEVEL: Property<i64> = property!("MaxLevel");

/// `AMF_VIDEO_ENCODER_CAP_BFRAMES`. Capability: read it from `Caps`.
///
/// Header note: bool  is B-Frames supported
pub const CAP_BFRAMES: Property<bool> = property!("BFrames");

/// `AMF_VIDEO_ENCODER_CAP_MIN_REFERENCE_FRAMES`. Capability: read it from `Caps`.
///
/// Header note: amf_int64 minimum number of reference frames
pub const CAP_MIN_REFERENCE_FRAMES: Property<i64> = property!("MinReferenceFrames");

/// `AMF_VIDEO_ENCODER_CAP_MAX_REFERENCE_FRAMES`. Capability: read it from `Caps`.
///
/// Header note: amf_int64 maximum number of reference frames
pub const CAP_MAX_REFERENCE_FRAMES: Property<i64> = property!("MaxReferenceFrames");

/// `AMF_VIDEO_ENCODER_CAP_MAX_TEMPORAL_LAYERS`. Capability: read it from `Caps`.
///
/// Header note: amf_int64 maximum number of temporal layers
pub const CAP_MAX_TEMPORAL_LAYERS: Property<i64> = property!("MaxTemporalLayers");

/// `AMF_VIDEO_ENCODER_CAP_FIXED_SLICE_MODE`. Capability: read it from `Caps`.
///
/// Header note: bool  is fixed slice mode supported
pub const CAP_FIXED_SLICE_MODE: Property<bool> = property!("FixedSliceMode");

/// `AMF_VIDEO_ENCODER_CAP_NUM_OF_HW_INSTANCES`. Capability: read it from `Caps`.
///
/// Header note: amf_int64 number of HW encoder instances
pub const CAP_NUM_OF_HW_INSTANCES: Property<i64> = property!("NumOfHwInstances");

/// `AMF_VIDEO_ENCODER_CAP_COLOR_CONVERSION`. Capability: read it from `Caps`.
///
/// Header note: amf_int64(AMF_ACCELERATION_TYPE) - type of supported color
/// conversion. default AMF_ACCEL_GPU
pub const CAP_COLOR_CONVERSION: Property<AccelerationType> = property!("ColorConversion");

/// `AMF_VIDEO_ENCODER_CAP_PRE_ANALYSIS`. Capability: read it from `Caps`.
///
/// Header note: amf_bool - pre analysis module is available.
pub const CAP_PRE_ANALYSIS: Property<bool> = property!("PreAnalysis");

/// `AMF_VIDEO_ENCODER_CAP_ROI`. Capability: read it from `Caps`.
///
/// Header note: amf_bool - ROI map support is available.
pub const CAP_ROI: Property<bool> = property!("ROIMap");

/// `AMF_VIDEO_ENCODER_CAP_MAX_THROUGHPUT`. Capability: read it from `Caps`.
///
/// Header note: amf_int64 - MAX throughput for H264 encoder in MB (16 x 16
/// pixel)
pub const CAP_MAX_THROUGHPUT: Property<i64> = property!("MaxThroughput");

/// `AMF_VIDEO_ENCODER_CAP_REQUESTED_THROUGHPUT`. Capability: read it from `Caps`.
///
/// Header note: amf_int64 - Currently total requested throughput for H264
/// encoder in MB (16 x 16 pixel)
pub const CAP_REQUESTED_THROUGHPUT: Property<i64> = property!("RequestedThroughput");

/// `AMF_VIDEO_ENCODER_CAP_QUERY_TIMEOUT_SUPPORT`. Capability: read it from `Caps`.
///
/// Header note: amf_bool - Timeout supported for QueryOutput call
pub const CAP_QUERY_TIMEOUT_SUPPORT: Property<bool> = property!("QueryTimeoutSupport");

/// `AMF_VIDEO_ENCODER_CAP_SUPPORT_SLICE_OUTPUT`. Capability: read it from `Caps`.
///
/// Header note: amf_bool - if slice output is supported
pub const CAP_SUPPORT_SLICE_OUTPUT: Property<bool> = property!("SupportSliceOutput");

/// `AMF_VIDEO_ENCODER_CAP_SUPPORT_SMART_ACCESS_VIDEO`. Capability: read it from `Caps`.
///
/// Header note: amf_bool; returns true if system supports SmartAccess Video
pub const CAP_SUPPORT_SMART_ACCESS_VIDEO: Property<bool> =
    property!("EncoderSupportSmartAccessVideo");
