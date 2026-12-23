//! Properties of the AV1 encoder, component `AMFVideoEncoderHW_AV1`
//! (`components/VideoEncoderAV1.h`).
//
// The names, values and notes in this file are taken from `components/VideoEncoderAV1.h` of AMF
// SDK 1.5.0, which is under the MIT licence, copyright (c) Advanced Micro
// Devices, Inc.; the full notice is in `src/ffi.rs`.

use crate::data::{Buffer, Surface};
use crate::properties::color::{
    ColorBitDepth, ColorPrimaries, ColorProfile, MatrixCoefficients, TransferCharacteristic,
};
use crate::property::Property;
use crate::types::{AccelerationType, Rate, Size};

amf_enum! {
    /// `AMF_VIDEO_ENCODER_AV1_ENCODING_LATENCY_MODE_ENUM`.
    pub enum EncodingLatencyMode {
        /// `AMF_VIDEO_ENCODER_AV1_ENCODING_LATENCY_MODE_NONE`: No encoding latency requirement. Encoder will balance encoding time and power consumption.
        None = 0,
        /// `AMF_VIDEO_ENCODER_AV1_ENCODING_LATENCY_MODE_POWER_SAVING_REAL_TIME`: Try the best to finish encoding a frame within 1/framerate sec. This mode may cause more power consumption.
        PowerSavingRealTime = 1,
        /// `AMF_VIDEO_ENCODER_AV1_ENCODING_LATENCY_MODE_REAL_TIME`: Try the best to finish encoding a frame within 1/(2 x framerate) sec. This mode will cause more power consumption than POWER_SAVING_REAL_TIME.
        RealTime = 2,
        /// `AMF_VIDEO_ENCODER_AV1_ENCODING_LATENCY_MODE_LOWEST_LATENCY`: Encoding as fast as possible. This mode causes highest power consumption.
        LowestLatency = 3,
    }
}

amf_enum! {
    /// `AMF_VIDEO_ENCODER_AV1_USAGE_ENUM`.
    pub enum Usage {
        /// `AMF_VIDEO_ENCODER_AV1_USAGE_TRANSCODING`.
        Transcoding = 0,
        /// `AMF_VIDEO_ENCODER_AV1_USAGE_ULTRA_LOW_LATENCY`.
        UltraLowLatency = 2,
        /// `AMF_VIDEO_ENCODER_AV1_USAGE_LOW_LATENCY`.
        LowLatency = 1,
        /// `AMF_VIDEO_ENCODER_AV1_USAGE_WEBCAM`.
        Webcam = 3,
        /// `AMF_VIDEO_ENCODER_AV1_USAGE_HIGH_QUALITY`.
        HighQuality = 4,
        /// `AMF_VIDEO_ENCODER_AV1_USAGE_LOW_LATENCY_HIGH_QUALITY`.
        LowLatencyHighQuality = 5,
    }
}

amf_enum! {
    /// `AMF_VIDEO_ENCODER_AV1_PROFILE_ENUM`.
    pub enum Profile {
        /// `AMF_VIDEO_ENCODER_AV1_PROFILE_MAIN`.
        Main = 1,
    }
}

amf_enum! {
    /// `AMF_VIDEO_ENCODER_AV1_LEVEL_ENUM`.
    pub enum Level {
        /// `AMF_VIDEO_ENCODER_AV1_LEVEL_2_0`.
        L2_0 = 0,
        /// `AMF_VIDEO_ENCODER_AV1_LEVEL_2_1`.
        L2_1 = 1,
        /// `AMF_VIDEO_ENCODER_AV1_LEVEL_2_2`.
        L2_2 = 2,
        /// `AMF_VIDEO_ENCODER_AV1_LEVEL_2_3`.
        L2_3 = 3,
        /// `AMF_VIDEO_ENCODER_AV1_LEVEL_3_0`.
        L3_0 = 4,
        /// `AMF_VIDEO_ENCODER_AV1_LEVEL_3_1`.
        L3_1 = 5,
        /// `AMF_VIDEO_ENCODER_AV1_LEVEL_3_2`.
        L3_2 = 6,
        /// `AMF_VIDEO_ENCODER_AV1_LEVEL_3_3`.
        L3_3 = 7,
        /// `AMF_VIDEO_ENCODER_AV1_LEVEL_4_0`.
        L4_0 = 8,
        /// `AMF_VIDEO_ENCODER_AV1_LEVEL_4_1`.
        L4_1 = 9,
        /// `AMF_VIDEO_ENCODER_AV1_LEVEL_4_2`.
        L4_2 = 10,
        /// `AMF_VIDEO_ENCODER_AV1_LEVEL_4_3`.
        L4_3 = 11,
        /// `AMF_VIDEO_ENCODER_AV1_LEVEL_5_0`.
        L5_0 = 12,
        /// `AMF_VIDEO_ENCODER_AV1_LEVEL_5_1`.
        L5_1 = 13,
        /// `AMF_VIDEO_ENCODER_AV1_LEVEL_5_2`.
        L5_2 = 14,
        /// `AMF_VIDEO_ENCODER_AV1_LEVEL_5_3`.
        L5_3 = 15,
        /// `AMF_VIDEO_ENCODER_AV1_LEVEL_6_0`.
        L6_0 = 16,
        /// `AMF_VIDEO_ENCODER_AV1_LEVEL_6_1`.
        L6_1 = 17,
        /// `AMF_VIDEO_ENCODER_AV1_LEVEL_6_2`.
        L6_2 = 18,
        /// `AMF_VIDEO_ENCODER_AV1_LEVEL_6_3`.
        L6_3 = 19,
        /// `AMF_VIDEO_ENCODER_AV1_LEVEL_7_0`.
        L7_0 = 20,
        /// `AMF_VIDEO_ENCODER_AV1_LEVEL_7_1`.
        L7_1 = 21,
        /// `AMF_VIDEO_ENCODER_AV1_LEVEL_7_2`.
        L7_2 = 22,
        /// `AMF_VIDEO_ENCODER_AV1_LEVEL_7_3`.
        L7_3 = 23,
    }
}

amf_enum! {
    /// `AMF_VIDEO_ENCODER_AV1_RATE_CONTROL_METHOD_ENUM`.
    pub enum RateControlMethod {
        /// `AMF_VIDEO_ENCODER_AV1_RATE_CONTROL_METHOD_UNKNOWN`.
        Unknown = -1,
        /// `AMF_VIDEO_ENCODER_AV1_RATE_CONTROL_METHOD_CONSTANT_QP`.
        ConstantQp = 0,
        /// `AMF_VIDEO_ENCODER_AV1_RATE_CONTROL_METHOD_LATENCY_CONSTRAINED_VBR`.
        LatencyConstrainedVbr = 1,
        /// `AMF_VIDEO_ENCODER_AV1_RATE_CONTROL_METHOD_PEAK_CONSTRAINED_VBR`.
        PeakConstrainedVbr = 2,
        /// `AMF_VIDEO_ENCODER_AV1_RATE_CONTROL_METHOD_CBR`.
        Cbr = 3,
        /// `AMF_VIDEO_ENCODER_AV1_RATE_CONTROL_METHOD_QUALITY_VBR`.
        QualityVbr = 4,
        /// `AMF_VIDEO_ENCODER_AV1_RATE_CONTROL_METHOD_HIGH_QUALITY_VBR`.
        HighQualityVbr = 5,
        /// `AMF_VIDEO_ENCODER_AV1_RATE_CONTROL_METHOD_HIGH_QUALITY_CBR`.
        HighQualityCbr = 6,
    }
}

amf_enum! {
    /// `AMF_VIDEO_ENCODER_AV1_ALIGNMENT_MODE_ENUM`.
    pub enum AlignmentMode {
        /// `AMF_VIDEO_ENCODER_AV1_ALIGNMENT_MODE_64X16_ONLY`.
        Only64x16 = 1,
        /// `AMF_VIDEO_ENCODER_AV1_ALIGNMENT_MODE_64X16_1080P_CODED_1082`.
        Coded1082For1080p = 2,
        /// `AMF_VIDEO_ENCODER_AV1_ALIGNMENT_MODE_NO_RESTRICTIONS`.
        NoRestrictions = 3,
        /// `AMF_VIDEO_ENCODER_AV1_ALIGNMENT_MODE_8X2_ONLY`.
        Only8x2 = 4,
    }
}

amf_enum! {
    /// `AMF_VIDEO_ENCODER_AV1_FORCE_FRAME_TYPE_ENUM`.
    pub enum ForceFrameType {
        /// `AMF_VIDEO_ENCODER_AV1_FORCE_FRAME_TYPE_NONE`.
        None = 0,
        /// `AMF_VIDEO_ENCODER_AV1_FORCE_FRAME_TYPE_KEY`.
        Key = 1,
        /// `AMF_VIDEO_ENCODER_AV1_FORCE_FRAME_TYPE_INTRA_ONLY`.
        IntraOnly = 2,
        /// `AMF_VIDEO_ENCODER_AV1_FORCE_FRAME_TYPE_SWITCH`.
        Switch = 3,
        /// `AMF_VIDEO_ENCODER_AV1_FORCE_FRAME_TYPE_SHOW_EXISTING`.
        ShowExisting = 4,
    }
}

amf_enum! {
    /// `AMF_VIDEO_ENCODER_AV1_OUTPUT_FRAME_TYPE_ENUM`.
    pub enum OutputFrameType {
        /// `AMF_VIDEO_ENCODER_AV1_OUTPUT_FRAME_TYPE_KEY`.
        Key = 0,
        /// `AMF_VIDEO_ENCODER_AV1_OUTPUT_FRAME_TYPE_INTRA_ONLY`.
        IntraOnly = 1,
        /// `AMF_VIDEO_ENCODER_AV1_OUTPUT_FRAME_TYPE_INTER`.
        Inter = 2,
        /// `AMF_VIDEO_ENCODER_AV1_OUTPUT_FRAME_TYPE_SWITCH`.
        Switch = 3,
        /// `AMF_VIDEO_ENCODER_AV1_OUTPUT_FRAME_TYPE_SHOW_EXISTING`.
        ShowExisting = 4,
    }
}

amf_enum! {
    /// `AMF_VIDEO_ENCODER_AV1_QUALITY_PRESET_ENUM`.
    pub enum QualityPreset {
        /// `AMF_VIDEO_ENCODER_AV1_QUALITY_PRESET_HIGH_QUALITY`.
        HighQuality = 0,
        /// `AMF_VIDEO_ENCODER_AV1_QUALITY_PRESET_QUALITY`.
        Quality = 30,
        /// `AMF_VIDEO_ENCODER_AV1_QUALITY_PRESET_BALANCED`.
        Balanced = 70,
        /// `AMF_VIDEO_ENCODER_AV1_QUALITY_PRESET_SPEED`.
        Speed = 100,
    }
}

amf_enum! {
    /// `AMF_VIDEO_ENCODER_AV1_HEADER_INSERTION_MODE_ENUM`.
    pub enum HeaderInsertionMode {
        /// `AMF_VIDEO_ENCODER_AV1_HEADER_INSERTION_MODE_NONE`.
        None = 0,
        /// `AMF_VIDEO_ENCODER_AV1_HEADER_INSERTION_MODE_GOP_ALIGNED`.
        GopAligned = 1,
        /// `AMF_VIDEO_ENCODER_AV1_HEADER_INSERTION_MODE_KEY_FRAME_ALIGNED`.
        KeyFrameAligned = 2,
        /// `AMF_VIDEO_ENCODER_AV1_HEADER_INSERTION_MODE_SUPPRESSED`.
        Suppressed = 3,
    }
}

amf_enum! {
    /// `AMF_VIDEO_ENCODER_AV1_SWITCH_FRAME_INSERTION_MODE_ENUM`.
    pub enum SwitchFrameInsertionMode {
        /// `AMF_VIDEO_ENCODER_AV1_SWITCH_FRAME_INSERTION_MODE_NONE`.
        None = 0,
        /// `AMF_VIDEO_ENCODER_AV1_SWITCH_FRAME_INSERTION_MODE_FIXED_INTERVAL`.
        FixedInterval = 1,
    }
}

amf_enum! {
    /// `AMF_VIDEO_ENCODER_AV1_CDEF_MODE_ENUM`.
    pub enum CdefMode {
        /// `AMF_VIDEO_ENCODER_AV1_CDEF_DISABLE`.
        Disable = 0,
        /// `AMF_VIDEO_ENCODER_AV1_CDEF_ENABLE_DEFAULT`.
        EnableDefault = 1,
    }
}

amf_enum! {
    /// `AMF_VIDEO_ENCODER_AV1_CDF_FRAME_END_UPDATE_MODE_ENUM`.
    pub enum CdfFrameEndUpdateMode {
        /// `AMF_VIDEO_ENCODER_AV1_CDF_FRAME_END_UPDATE_MODE_DISABLE`.
        Disable = 0,
        /// `AMF_VIDEO_ENCODER_AV1_CDF_FRAME_END_UPDATE_MODE_ENABLE_DEFAULT`.
        EnableDefault = 1,
    }
}

amf_enum! {
    /// `AMF_VIDEO_ENCODER_AV1_AQ_MODE_ENUM`.
    pub enum AqMode {
        /// `AMF_VIDEO_ENCODER_AV1_AQ_MODE_NONE`.
        None = 0,
        /// `AMF_VIDEO_ENCODER_AV1_AQ_MODE_CAQ`: Content adaptive quantization mode.
        Caq = 1,
    }
}

amf_enum! {
    /// `AMF_VIDEO_ENCODER_AV1_INTRA_REFRESH_MODE_ENUM`.
    pub enum IntraRefreshMode {
        /// `AMF_VIDEO_ENCODER_AV1_INTRA_REFRESH_MODE__DISABLED`.
        Disabled = 0,
        /// `AMF_VIDEO_ENCODER_AV1_INTRA_REFRESH_MODE__GOP_ALIGNED`.
        GopAligned = 1,
        /// `AMF_VIDEO_ENCODER_AV1_INTRA_REFRESH_MODE__CONTINUOUS`.
        Continuous = 2,
    }
}

amf_enum! {
    /// `AMF_VIDEO_ENCODER_AV1_LTR_MODE_ENUM`.
    pub enum LtrMode {
        /// `AMF_VIDEO_ENCODER_AV1_LTR_MODE_RESET_UNUSED`.
        ResetUnused = 0,
        /// `AMF_VIDEO_ENCODER_AV1_LTR_MODE_KEEP_UNUSED`.
        KeepUnused = 1,
    }
}

amf_enum! {
    /// `AMF_VIDEO_ENCODER_AV1_OUTPUT_MODE_ENUM`.
    pub enum OutputMode {
        /// `AMF_VIDEO_ENCODER_AV1_OUTPUT_MODE_FRAME`.
        Frame = 0,
        /// `AMF_VIDEO_ENCODER_AV1_OUTPUT_MODE_TILE`.
        Tile = 1,
    }
}

amf_enum! {
    /// `AMF_VIDEO_ENCODER_AV1_OUTPUT_BUFFER_TYPE_ENUM`.
    pub enum OutputBufferType {
        /// `AMF_VIDEO_ENCODER_AV1_OUTPUT_BUFFER_TYPE_FRAME`.
        Frame = 0,
        /// `AMF_VIDEO_ENCODER_AV1_OUTPUT_BUFFER_TYPE_TILE`.
        Tile = 1,
        /// `AMF_VIDEO_ENCODER_AV1_OUTPUT_BUFFER_TYPE_TILE_LAST`.
        TileLast = 2,
    }
}

/// `AMF_VIDEO_ENCODER_AV1_ENCODER_INSTANCE_INDEX`. Component property, static: set it before `init`.
///
/// Header note: amf_int64; default = 0; selected HW instance idx. The number of
/// instances is queried by using AMF_VIDEO_ENCODER_AV1_CAP_NUM_OF_HW_INSTANCES
pub const ENCODER_INSTANCE_INDEX: Property<i64> = property!("Av1EncoderInstanceIndex");

/// `AMF_VIDEO_ENCODER_AV1_ENCODING_LATENCY_MODE`. Component property, static: set it before `init`.
///
/// Header note: amf_int64(AMF_VIDEO_ENCODER_AV1_ENCODING_LATENCY_MODE_ENUM);
/// default = depends on USAGE; The encoding latency mode.
pub const ENCODING_LATENCY_MODE: Property<EncodingLatencyMode> =
    property!("Av1EncodingLatencyMode");

/// `AMF_VIDEO_ENCODER_AV1_QUERY_TIMEOUT`. Component property, static: set it before `init`.
///
/// Header note: amf_int64; default = 0 (no wait); timeout for QueryOutput call
/// in ms.
pub const QUERY_TIMEOUT: Property<i64> = property!("Av1QueryTimeout");

/// `AMF_VIDEO_ENCODER_AV1_USAGE`. Component property, static: set it before `init`.
///
/// Header note: amf_int64(AMF_VIDEO_ENCODER_AV1_USAGE_ENUM); default = N/A;
/// Encoder usage. fully configures parameter set.
pub const USAGE: Property<Usage> = property!("Av1Usage");

/// `AMF_VIDEO_ENCODER_AV1_FRAMESIZE`. Component property, static: set it before `init`.
///
/// Header note: AMFSize; default = 0,0; Frame size
pub const FRAMESIZE: Property<Size> = property!("Av1FrameSize");

/// `AMF_VIDEO_ENCODER_AV1_COLOR_BIT_DEPTH`. Component property, static: set it before `init`.
///
/// Header note: amf_int64(AMF_COLOR_BIT_DEPTH_ENUM); default =
/// AMF_COLOR_BIT_DEPTH_8
pub const COLOR_BIT_DEPTH: Property<ColorBitDepth> = property!("Av1ColorBitDepth");

/// `AMF_VIDEO_ENCODER_AV1_PROFILE`. Component property, static: set it before `init`.
///
/// Header note: amf_int64(AMF_VIDEO_ENCODER_AV1_PROFILE_ENUM) ; default =
/// depends on USAGE; the codec profile of the coded bitstream
pub const PROFILE: Property<Profile> = property!("Av1Profile");

/// `AMF_VIDEO_ENCODER_AV1_LEVEL`. Component property, static: set it before `init`.
///
/// Header note: amf_int64 (AMF_VIDEO_ENCODER_AV1_LEVEL_ENUM); default = depends
/// on USAGE; the codec level of the coded bitstream
pub const LEVEL: Property<Level> = property!("Av1Level");

/// `AMF_VIDEO_ENCODER_AV1_TILES_PER_FRAME`. Component property, static: set it before `init`.
///
/// Header note: amf_int64; default = 1; Number of tiles Per Frame. This is
/// treated as suggestion. The actual number of tiles might be different due to
/// compliance or encoder limitation.
pub const TILES_PER_FRAME: Property<i64> = property!("Av1NumTilesPerFrame");

/// `AMF_VIDEO_ENCODER_AV1_QUALITY_PRESET`. Component property, static: set it before `init`.
///
/// Header note: amf_int64(AMF_VIDEO_ENCODER_AV1_QUALITY_PRESET_ENUM); default =
/// depends on USAGE; Quality Preset
pub const QUALITY_PRESET: Property<QualityPreset> = property!("Av1QualityPreset");

/// `AMF_VIDEO_ENCODER_AV1_SCREEN_CONTENT_TOOLS`. Component property, static: set it before `init`.
///
/// Header note: bool; default = true; If true, allow enabling screen content
/// tools by AMF_VIDEO_ENCODER_AV1_PALETTE_MODE and
/// AMF_VIDEO_ENCODER_AV1_FORCE_INTEGER_MV; if false, all screen content tools
/// are disabled.
pub const SCREEN_CONTENT_TOOLS: Property<bool> = property!("Av1ScreenContentTools");

/// `AMF_VIDEO_ENCODER_AV1_ORDER_HINT`. Component property, static: set it before `init`.
///
/// Header note: bool; default = depends on USAGE; If true, code order hint; if
/// false, don't code order hint
pub const ORDER_HINT: Property<bool> = property!("Av1OrderHint");

/// `AMF_VIDEO_ENCODER_AV1_FRAME_ID`. Component property, static: set it before `init`.
///
/// Header note: bool; default = depends on USAGE; If true, code frame id; if
/// false, don't code frame id
pub const FRAME_ID: Property<bool> = property!("Av1FrameId");

/// `AMF_VIDEO_ENCODER_AV1_TILE_GROUP_OBU`. Component property, static: set it before `init`.
///
/// Header note: bool; default = depends on USAGE; If true, code FrameHeaderObu
/// \+ TileGroupObu and each TileGroupObu contains one tile; if false, code
/// FrameObu.
pub const TILE_GROUP_OBU: Property<bool> = property!("Av1TileGroupObu");

/// `AMF_VIDEO_ENCODER_AV1_CDEF_MODE`. Component property, static: set it before `init`.
///
/// Header note: amd_int64(AMF_VIDEO_ENCODER_AV1_CDEF_MODE_ENUM); default =
/// depends on USAGE; Cdef mode
pub const CDEF_MODE: Property<CdefMode> = property!("Av1CdefMode");

/// `AMF_VIDEO_ENCODER_AV1_ERROR_RESILIENT_MODE`. Component property, static: set it before `init`.
///
/// Header note: bool; default = depends on USAGE; If true, enable error
/// resilient mode; if false, disable error resilient mode
pub const ERROR_RESILIENT_MODE: Property<bool> = property!("Av1ErrorResilientMode");

/// `AMF_VIDEO_ENCODER_AV1_RATE_CONTROL_METHOD`. Component property, static: set it before `init`.
///
/// Header note: amf_int64(AMF_VIDEO_ENCODER_AV1_RATE_CONTROL_METHOD_ENUM);
/// default = depends on USAGE; Rate Control Method
pub const RATE_CONTROL_METHOD: Property<RateControlMethod> = property!("Av1RateControlMethod");

/// `AMF_VIDEO_ENCODER_AV1_QVBR_QUALITY_LEVEL`. Component property, static: set it before `init`.
///
/// Header note: amf_int64; default = 23; QVBR quality level; range = 1-51
pub const QVBR_QUALITY_LEVEL: Property<i64> = property!("Av1QvbrQualityLevel");

/// `AMF_VIDEO_ENCODER_AV1_INITIAL_VBV_BUFFER_FULLNESS`. Component property, static: set it before `init`.
///
/// Header note: amf_int64; default = depends on USAGE; Initial VBV Buffer
/// Fullness 0=0% 64=100%
pub const INITIAL_VBV_BUFFER_FULLNESS: Property<i64> = property!("Av1InitialVBVBufferFullness");

/// `AMF_VIDEO_ENCODER_AV1_ALIGNMENT_MODE`. Component property, static: set it before `init`.
///
/// Header note: amf_int64(AMF_VIDEO_ENCODER_AV1_ALIGNMENT_MODE_ENUM); default =
/// AMF_VIDEO_ENCODER_AV1_ALIGNMENT_MODE_64X16_ONLY; Alignment Mode.
pub const ALIGNMENT_MODE: Property<AlignmentMode> = property!("Av1AlignmentMode");

/// `AMF_VIDEO_ENCODER_AV1_PRE_ANALYSIS_ENABLE`. Component property, static: set it before `init`.
///
/// Header note: bool; default = depends on USAGE; If true, enables the pre-
/// analysis module. Refer to AMF Video PreAnalysis API reference for more
/// details. If false, disable the pre-analysis module.
pub const PRE_ANALYSIS_ENABLE: Property<bool> = property!("Av1EnablePreAnalysis");

/// `AMF_VIDEO_ENCODER_AV1_RATE_CONTROL_PREENCODE`. Component property, static: set it before `init`.
///
/// Header note: bool; default = depends on USAGE; If true, enables pre-encode
/// assist in rate control; if false, disables pre-encode assist in rate
/// control.
pub const RATE_CONTROL_PREENCODE: Property<bool> = property!("Av1RateControlPreEncode");

/// `AMF_VIDEO_ENCODER_AV1_HIGH_MOTION_QUALITY_BOOST`. Component property, static: set it before `init`.
///
/// Header note: bool; default = depends on USAGE; If true, enable high motion
/// quality boost mode; if false, disable high motion quality boost mode.
pub const HIGH_MOTION_QUALITY_BOOST: Property<bool> = property!("Av1HighMotionQualityBoost");

/// `AMF_VIDEO_ENCODER_AV1_AQ_MODE`. Component property, static: set it before `init`.
///
/// Header note: amd_int64(AMF_VIDEO_ENCODER_AV1_AQ_MODE_ENUM); default =
/// depends on USAGE; AQ mode
pub const AQ_MODE: Property<AqMode> = property!("Av1AQMode");

/// `AMF_VIDEO_ENCODER_AV1_MAX_NUM_TEMPORAL_LAYERS`. Component property, static: set it before `init`.
///
/// Header note: amf_int64; default = depends on USAGE; Max number of temporal
/// layers might be enabled. The maximum value can be queried from
/// AMF_VIDEO_ENCODER_AV1_CAP_MAX_NUM_TEMPORAL_LAYERS
pub const MAX_NUM_TEMPORAL_LAYERS: Property<i64> = property!("Av1MaxNumOfTemporalLayers");

/// `AMF_VIDEO_ENCODER_AV1_MAX_LTR_FRAMES`. Component property, static: set it before `init`.
///
/// Header note: amf_int64; default = depends on USAGE; Max number of LTR
/// frames. The maximum value can be queried from
/// AMF_VIDEO_ENCODER_AV1_CAP_MAX_NUM_LTR_FRAMES
pub const MAX_LTR_FRAMES: Property<i64> = property!("Av1MaxNumLTRFrames");

/// `AMF_VIDEO_ENCODER_AV1_LTR_MODE`. Component property, static: set it before `init`.
///
/// Header note: amf_int64(AMF_VIDEO_ENCODER_AV1_LTR_MODE_ENUM); default =
/// AMF_VIDEO_ENCODER_AV1_LTR_MODE_RESET_UNUSED; remove/keep unused LTRs (not
/// specified in property AMF_VIDEO_ENCODER_AV1_FORCE_LTR_REFERENCE_BITFIELD)
pub const LTR_MODE: Property<LtrMode> = property!("Av1LTRMode");

/// `AMF_VIDEO_ENCODER_AV1_MAX_NUM_REFRAMES`. Component property, static: set it before `init`.
///
/// Header note: amf_int64; default = 1; Maximum number of reference frames
pub const MAX_NUM_REFRAMES: Property<i64> = property!("Av1MaxNumRefFrames");

/// `AMF_VIDEO_ENCODER_AV1_INPUT_HDR_METADATA`. Component property, static: set it before `init`.
///
/// Header note: AMFBuffer containing AMFHDRMetadata; default NULL
pub const INPUT_HDR_METADATA: Property<Buffer> = property!("Av1InHDRMetadata");

/// `AMF_VIDEO_ENCODER_AV1_EXTRA_DATA`. Component property, static: set it before `init`.
///
/// Header note: AMFInterface* - \> AMFBuffer*; buffer to retrieve coded
/// sequence header
pub const EXTRA_DATA: Property<Buffer> = property!("Av1ExtraData");

/// `AMF_VIDEO_ENCODER_AV1_ENABLE_SMART_ACCESS_VIDEO`. Component property, static: set it before `init`.
///
/// Header note: amf_bool; default = false; true = enables smart access video
/// feature
pub const ENABLE_SMART_ACCESS_VIDEO: Property<bool> = property!("Av1EnableEncoderSmartAccessVideo");

/// `AMF_VIDEO_ENCODER_AV1_INPUT_QUEUE_SIZE`. Component property, static: set it before `init`.
///
/// Header note: amf_int64; default 16; Set amf input queue size
pub const INPUT_QUEUE_SIZE: Property<i64> = property!("Av1InputQueueSize");

/// `AMF_VIDEO_ENCODER_AV1_OUTPUT_MODE`. Component property, static: set it before `init`.
///
/// Header note: amf_int64(AMF_VIDEO_ENCODER_AV1_OUTPUT_MODE_ENUM); default =
/// AMF_VIDEO_ENCODER_AV1_OUTPUT_MODE_FRAME - defines encoder output mode
pub const OUTPUT_MODE: Property<OutputMode> = property!("AV1OutputMode");

/// `AMF_VIDEO_ENCODER_AV1_PALETTE_MODE`. Component property, dynamic: it can change after `init`.
///
/// Header note: bool; default = true; If true, enable palette mode; if false,
/// disable palette mode. Valid only when
/// AMF_VIDEO_ENCODER_AV1_SCREEN_CONTENT_TOOLS is true.
pub const PALETTE_MODE: Property<bool> = property!("Av1PaletteMode");

/// `AMF_VIDEO_ENCODER_AV1_FORCE_INTEGER_MV`. Component property, dynamic: it can change after `init`.
///
/// Header note: bool; default = false; If true, enable force integer MV; if
/// false, disable force integer MV. Valid only when
/// AMF_VIDEO_ENCODER_AV1_SCREEN_CONTENT_TOOLS is true.
pub const FORCE_INTEGER_MV: Property<bool> = property!("Av1ForceIntegerMv");

/// `AMF_VIDEO_ENCODER_AV1_CDF_UPDATE`. Component property, dynamic: it can change after `init`.
///
/// Header note: bool; default = depends on USAGE; If true, enable CDF update;
/// if false, disable CDF update.
pub const CDF_UPDATE: Property<bool> = property!("Av1CdfUpdate");

/// `AMF_VIDEO_ENCODER_AV1_CDF_FRAME_END_UPDATE_MODE`. Component property, dynamic: it can change after `init`.
///
/// Header note:
/// amd_int64(AMF_VIDEO_ENCODER_AV1_CDF_FRAME_END_UPDATE_MODE_ENUM); default =
/// depends on USAGE; CDF frame end update mode
pub const CDF_FRAME_END_UPDATE_MODE: Property<CdfFrameEndUpdateMode> =
    property!("Av1CdfFrameEndUpdateMode");

/// `AMF_VIDEO_ENCODER_AV1_VBV_BUFFER_SIZE`. Component property, dynamic: it can change after `init`.
///
/// Header note: amf_int64; default = depends on USAGE; VBV Buffer Size in bits
pub const VBV_BUFFER_SIZE: Property<i64> = property!("Av1VBVBufferSize");

/// `AMF_VIDEO_ENCODER_AV1_FRAMERATE`. Component property, dynamic: it can change after `init`.
///
/// Header note: AMFRate; default = depends on usage; Frame Rate
pub const FRAMERATE: Property<Rate> = property!("Av1FrameRate");

/// `AMF_VIDEO_ENCODER_AV1_ENFORCE_HRD`. Component property, dynamic: it can change after `init`.
///
/// Header note: bool; default = depends on USAGE; If true, enforce HRD; if
/// false, HRD is not enforced.
pub const ENFORCE_HRD: Property<bool> = property!("Av1EnforceHRD");

/// `AMF_VIDEO_ENCODER_AV1_FILLER_DATA`. Component property, dynamic: it can change after `init`.
///
/// Header note: bool; default = depends on USAGE; If true, code filler data
/// when needed; if false, don't code filler data.
pub const FILLER_DATA: Property<bool> = property!("Av1FillerData");

/// `AMF_VIDEO_ENCODER_AV1_TARGET_BITRATE`. Component property, dynamic: it can change after `init`.
///
/// Header note: amf_int64; default = depends on USAGE; Target bit rate in bits
pub const TARGET_BITRATE: Property<i64> = property!("Av1TargetBitrate");

/// `AMF_VIDEO_ENCODER_AV1_PEAK_BITRATE`. Component property, dynamic: it can change after `init`.
///
/// Header note: amf_int64; default = depends on USAGE; Peak bit rate in bits
pub const PEAK_BITRATE: Property<i64> = property!("Av1PeakBitrate");

/// `AMF_VIDEO_ENCODER_AV1_MAX_COMPRESSED_FRAME_SIZE`. Component property, dynamic: it can change after `init`.
///
/// Header note: amf_int64; default = 0; Max compressed frame Size in bits. 0 -
/// no limit
pub const MAX_COMPRESSED_FRAME_SIZE: Property<i64> = property!("Av1MaxCompressedFrameSize");

/// `AMF_VIDEO_ENCODER_AV1_MIN_Q_INDEX_INTRA`. Component property, dynamic: it can change after `init`.
///
/// Header note: amf_int64; default = depends on USAGE; Min QIndex for intra
/// frames; range = 1-255
pub const MIN_Q_INDEX_INTRA: Property<i64> = property!("Av1MinQIndex_Intra");

/// `AMF_VIDEO_ENCODER_AV1_MAX_Q_INDEX_INTRA`. Component property, dynamic: it can change after `init`.
///
/// Header note: amf_int64; default = depends on USAGE; Max QIndex for intra
/// frames; range = 1-255
pub const MAX_Q_INDEX_INTRA: Property<i64> = property!("Av1MaxQIndex_Intra");

/// `AMF_VIDEO_ENCODER_AV1_MIN_Q_INDEX_INTER`. Component property, dynamic: it can change after `init`.
///
/// Header note: amf_int64; default = depends on USAGE; Min QIndex for inter
/// frames; range = 1-255
pub const MIN_Q_INDEX_INTER: Property<i64> = property!("Av1MinQIndex_Inter");

/// `AMF_VIDEO_ENCODER_AV1_MAX_Q_INDEX_INTER`. Component property, dynamic: it can change after `init`.
///
/// Header note: amf_int64; default = depends on USAGE; Max QIndex for inter
/// frames; range = 1-255
pub const MAX_Q_INDEX_INTER: Property<i64> = property!("Av1MaxQIndex_Inter");

/// `AMF_VIDEO_ENCODER_AV1_MIN_Q_INDEX_INTER_B`. Component property, dynamic: it can change after `init`.
///
/// Header note: amf_int64; default = depends on USAGE; Min QIndex for inter
/// frames (bi-directional); range = 1-255
pub const MIN_Q_INDEX_INTER_B: Property<i64> = property!("Av1MinQIndex_Inter_B");

/// `AMF_VIDEO_ENCODER_AV1_MAX_Q_INDEX_INTER_B`. Component property, dynamic: it can change after `init`.
///
/// Header note: amf_int64; default = depends on USAGE; Max QIndex for inter
/// frames (bi-directional); range = 1-255
pub const MAX_Q_INDEX_INTER_B: Property<i64> = property!("Av1MaxQIndex_Inter_B");

/// `AMF_VIDEO_ENCODER_AV1_Q_INDEX_INTRA`. Component property, dynamic: it can change after `init`.
///
/// Header note: amf_int64; default = depends on USAGE; intra-frame QIndex;
/// range = 1-255
pub const Q_INDEX_INTRA: Property<i64> = property!("Av1QIndex_Intra");

/// `AMF_VIDEO_ENCODER_AV1_Q_INDEX_INTER`. Component property, dynamic: it can change after `init`.
///
/// Header note: amf_int64; default = depends on USAGE; inter-frame QIndex;
/// range = 1-255
pub const Q_INDEX_INTER: Property<i64> = property!("Av1QIndex_Inter");

/// `AMF_VIDEO_ENCODER_AV1_Q_INDEX_INTER_B`. Component property, dynamic: it can change after `init`.
///
/// Header note: amf_int64; default = depends on USAGE; inter-frame QIndex (bi-
/// directional); range = 1-255
pub const Q_INDEX_INTER_B: Property<i64> = property!("Av1QIndex_Inter_B");

/// `AMF_VIDEO_ENCODER_AV1_RATE_CONTROL_SKIP_FRAME`. Component property, dynamic: it can change after `init`.
///
/// Header note: bool; default = depends on USAGE; If true, rate control may
/// code skip frame when needed; if false, rate control will not code skip
/// frame.
pub const RATE_CONTROL_SKIP_FRAME: Property<bool> = property!("Av1RateControlSkipFrameEnable");

/// `AMF_VIDEO_ENCODER_AV1_GOP_SIZE`. Component property, dynamic: it can change after `init`.
///
/// Header note: amf_int64; default = depends on USAGE; GOP Size (distance
/// between automatically inserted key frames). If 0, key frame will be inserted
/// at first frame only. Note that GOP may be interrupted by
/// AMF_VIDEO_ENCODER_AV1_FORCE_FRAME_TYPE.
pub const GOP_SIZE: Property<i64> = property!("Av1GOPSize");

/// `AMF_VIDEO_ENCODER_AV1_INTRA_PERIOD`. Component property, dynamic: it can change after `init`.
///
/// Header note: amf_int64; default = 0; Intra period in frames.
pub const INTRA_PERIOD: Property<i64> = property!("Av1IntraPeriod");

/// `AMF_VIDEO_ENCODER_AV1_HEADER_INSERTION_MODE`. Component property, dynamic: it can change after `init`.
///
/// Header note: amf_int64(AMF_VIDEO_ENCODER_AV1_HEADER_INSERTION_MODE_ENUM);
/// default = depends on USAGE; sequence header insertion mode
pub const HEADER_INSERTION_MODE: Property<HeaderInsertionMode> =
    property!("Av1HeaderInsertionMode");

/// `AMF_VIDEO_ENCODER_AV1_SWITCH_FRAME_INSERTION_MODE`. Component property, dynamic: it can change after `init`.
///
/// Header note:
/// amf_int64(AMF_VIDEO_ENCODER_AV1_SWITCH_FRAME_INSERTION_MODE_ENUM); default =
/// depends on USAGE; switch frame insertin mode
pub const SWITCH_FRAME_INSERTION_MODE: Property<SwitchFrameInsertionMode> =
    property!("Av1SwitchFrameInsertionMode");

/// `AMF_VIDEO_ENCODER_AV1_SWITCH_FRAME_INTERVAL`. Component property, dynamic: it can change after `init`.
///
/// Header note: amf_int64; default = depends on USAGE; the interval between two
/// inserted switch frames. Valid only when
/// AMF_VIDEO_ENCODER_AV1_SWITCH_FRAME_INSERTION_MODE is
/// AMF_VIDEO_ENCODER_AV1_SWITCH_FRAME_INSERTION_MODE_FIXED_INTERVAL.
pub const SWITCH_FRAME_INTERVAL: Property<i64> = property!("Av1SwitchFrameInterval");

/// `AMF_VIDEO_ENCODER_AV1_NUM_TEMPORAL_LAYERS`. Component property, dynamic: it can change after `init`.
///
/// Header note: amf_int64; default = depends on USAGE; Number of temporal
/// layers. Can be changed at any time but the change is only applied when
/// encoding next base layer frame.
pub const NUM_TEMPORAL_LAYERS: Property<i64> = property!("Av1NumTemporalLayers");

/// `AMF_VIDEO_ENCODER_AV1_INTRA_REFRESH_MODE`. Component property, dynamic: it can change after `init`.
///
/// Header note: amf_int64(AMF_VIDEO_ENCODER_AV1_INTRA_REFRESH_MODE_ENUM);
/// default AMF_VIDEO_ENCODER_AV1_INTRA_REFRESH_MODE__DISABLED
pub const INTRA_REFRESH_MODE: Property<IntraRefreshMode> = property!("Av1IntraRefreshMode");

/// `AMF_VIDEO_ENCODER_AV1_INTRAREFRESH_STRIPES`. Component property, dynamic: it can change after `init`.
///
/// Header note: amf_int64; default = N/A; Valid only when intra refresh is
/// enabled.
pub const INTRAREFRESH_STRIPES: Property<i64> = property!("Av1IntraRefreshNumOfStripes");

/// `AMF_VIDEO_ENCODER_AV1_INPUT_COLOR_PROFILE`. Component property, dynamic: it can change after `init`.
///
/// Header note: amf_int64(AMF_VIDEO_CONVERTER_COLOR_PROFILE_ENUM); default =
/// AMF_VIDEO_CONVERTER_COLOR_PROFILE_UNKNOWN - mean AUTO by size
pub const INPUT_COLOR_PROFILE: Property<ColorProfile> = property!("Av1InputColorProfile");

/// `AMF_VIDEO_ENCODER_AV1_INPUT_TRANSFER_CHARACTERISTIC`. Component property, dynamic: it can change after `init`.
///
/// Header note: amf_int64(AMF_COLOR_TRANSFER_CHARACTERISTIC_ENUM); default =
/// AMF_COLOR_TRANSFER_CHARACTERISTIC_UNDEFINED, ISO/IEC 23001-8_2013 section
/// 7.2 See VideoDecoderUVD.h for enum
pub const INPUT_TRANSFER_CHARACTERISTIC: Property<TransferCharacteristic> =
    property!("Av1InputColorTransferChar");

/// `AMF_VIDEO_ENCODER_AV1_INPUT_COLOR_PRIMARIES`. Component property, dynamic: it can change after `init`.
///
/// Header note: amf_int64(AMF_COLOR_PRIMARIES_ENUM); default =
/// AMF_COLOR_PRIMARIES_UNDEFINED, ISO/IEC 23001-8_2013 section 7.1 See
/// ColorSpace.h for enum
pub const INPUT_COLOR_PRIMARIES: Property<ColorPrimaries> = property!("Av1InputColorPrimaries");

/// `AMF_VIDEO_ENCODER_AV1_INPUT_MATRIX_COEFF`. Component property, dynamic: it can change after `init`.
///
/// Header note: amf_int64(AMF_COLOR_MATRIX_COEFF_ENUM); default =
/// AMF_COLOR_MATRIX_COEFF_UNKNOWN - mean AUTO by size
pub const INPUT_MATRIX_COEFF: Property<MatrixCoefficients> = property!("Av1InMatrixCoeff");

/// `AMF_VIDEO_ENCODER_AV1_OUTPUT_COLOR_PROFILE`. Component property, dynamic: it can change after `init`.
///
/// Header note: amf_int64(AMF_VIDEO_CONVERTER_COLOR_PROFILE_ENUM); default =
/// AMF_VIDEO_CONVERTER_COLOR_PROFILE_UNKNOWN - mean AUTO by size
pub const OUTPUT_COLOR_PROFILE: Property<ColorProfile> = property!("Av1OutputColorProfile");

/// `AMF_VIDEO_ENCODER_AV1_OUTPUT_TRANSFER_CHARACTERISTIC`. Component property, dynamic: it can change after `init`.
///
/// Header note: amf_int64(AMF_COLOR_TRANSFER_CHARACTERISTIC_ENUM); default =
/// AMF_COLOR_TRANSFER_CHARACTERISTIC_UNDEFINED, ISO/IEC 23001-8_2013 ?7.2 See
/// VideoDecoderUVD.h for enum
pub const OUTPUT_TRANSFER_CHARACTERISTIC: Property<TransferCharacteristic> =
    property!("Av1OutputColorTransferChar");

/// `AMF_VIDEO_ENCODER_AV1_OUTPUT_COLOR_PRIMARIES`. Component property, dynamic: it can change after `init`.
///
/// Header note: amf_int64(AMF_COLOR_PRIMARIES_ENUM); default =
/// AMF_COLOR_PRIMARIES_UNDEFINED, ISO/IEC 23001-8_2013 section 7.1 See
/// ColorSpace.h for enum
pub const OUTPUT_COLOR_PRIMARIES: Property<ColorPrimaries> = property!("Av1OutputColorPrimaries");

/// `AMF_VIDEO_ENCODER_AV1_OUTPUT_MATRIX_COEFF`. Component property, dynamic: it can change after `init`.
///
/// Header note: amf_int64(AMF_COLOR_MATRIX_COEFF_ENUM); default =
/// AMF_COLOR_MATRIX_COEFF_UNKNOWN - mean AUTO by size
pub const OUTPUT_MATRIX_COEFF: Property<MatrixCoefficients> = property!("Av1OutMatrixCoeff");

/// `AMF_VIDEO_ENCODER_AV1_FORCE_FRAME_TYPE`. Per frame: set it on the input surface.
///
/// Header note: amf_int64(AMF_VIDEO_ENCODER_AV1_FORCE_FRAME_TYPE_ENUM); default
/// = AMF_VIDEO_ENCODER_AV1_FORCE_FRAME_TYPE_NONE; generate particular frame
/// type
pub const FORCE_FRAME_TYPE: Property<ForceFrameType> = property!("Av1ForceFrameType");

/// `AMF_VIDEO_ENCODER_AV1_FORCE_INSERT_SEQUENCE_HEADER`. Per frame: set it on the input surface.
///
/// Header note: bool; default = false; If true, force insert sequence header
/// with current frame;
pub const FORCE_INSERT_SEQUENCE_HEADER: Property<bool> = property!("Av1ForceInsertSequenceHeader");

/// `AMF_VIDEO_ENCODER_AV1_MARK_CURRENT_WITH_LTR_INDEX`. Per frame: set it on the input surface.
///
/// Header note: amf_int64; default = N/A; Mark current frame with LTR index
pub const MARK_CURRENT_WITH_LTR_INDEX: Property<i64> = property!("Av1MarkCurrentWithLTRIndex");

/// `AMF_VIDEO_ENCODER_AV1_FORCE_LTR_REFERENCE_BITFIELD`. Per frame: set it on the input surface.
///
/// Header note: amf_int64; default = 0; force LTR bit-field
pub const FORCE_LTR_REFERENCE_BITFIELD: Property<i64> = property!("Av1ForceLTRReferenceBitfield");

/// `AMF_VIDEO_ENCODER_AV1_ROI_DATA`. Per frame: set it on the input surface.
///
/// Header note: 2D AMFSurface, surface format: AMF_SURFACE_GRAY32; Importance
/// value for each 64x64 block ranges from '0' (least important) to '10' (most
/// important), stored in 32bit unsigned format
pub const ROI_DATA: Property<Surface> = property!("Av1ROIData");

/// `AMF_VIDEO_ENCODER_AV1_PSNR_FEEDBACK`. Per frame: set it on the input surface.
///
/// Header note: amf_bool; default = false; Signal encoder to calculate PSNR
/// score
pub const PSNR_FEEDBACK: Property<bool> = property!("Av1PSNRFeedback");

/// `AMF_VIDEO_ENCODER_AV1_SSIM_FEEDBACK`. Per frame: set it on the input surface.
///
/// Header note: amf_bool; default = false; Signal encoder to calculate SSIM
/// score
pub const SSIM_FEEDBACK: Property<bool> = property!("Av1SSIMFeedback");

/// `AMF_VIDEO_ENCODER_AV1_STATISTICS_FEEDBACK`. Per frame: set it on the input surface.
///
/// Header note: amf_bool; default = false; Signal encoder to collect and
/// feedback encoder statistics
pub const STATISTICS_FEEDBACK: Property<bool> = property!("Av1StatisticsFeedback");

/// `AMF_VIDEO_ENCODER_AV1_BLOCK_Q_INDEX_FEEDBACK`. Per frame: set it on the input surface.
///
/// Header note: amf_bool; default = false; Signal encoder to collect and
/// feedback block level QIndex values
pub const BLOCK_Q_INDEX_FEEDBACK: Property<bool> = property!("Av1BlockQIndexFeedback");

/// `AMF_VIDEO_ENCODER_AV1_OUTPUT_FRAME_TYPE`. Output: read it from the encoded buffer.
///
/// Header note: amf_int64(AMF_VIDEO_ENCODER_AV1_OUTPUT_FRAME_TYPE_ENUM);
/// default = N/A
pub const OUTPUT_FRAME_TYPE: Property<OutputFrameType> = property!("Av1OutputFrameType");

/// `AMF_VIDEO_ENCODER_AV1_OUTPUT_MARKED_LTR_INDEX`. Output: read it from the encoded buffer.
///
/// Header note: amf_int64; default = N/A; Marked LTR index
pub const OUTPUT_MARKED_LTR_INDEX: Property<i64> = property!("Av1MarkedLTRIndex");

/// `AMF_VIDEO_ENCODER_AV1_OUTPUT_REFERENCED_LTR_INDEX_BITFIELD`. Output: read it from the encoded buffer.
///
/// Header note: amf_int64; default = N/A; referenced LTR bit-field
pub const OUTPUT_REFERENCED_LTR_INDEX_BITFIELD: Property<i64> =
    property!("Av1ReferencedLTRIndexBitfield");

/// `AMF_VIDEO_ENCODER_AV1_OUTPUT_BUFFER_TYPE`. Output: read it from the encoded buffer.
///
/// Header note: amf_int64(AMF_VIDEO_ENCODER_AV1_OUTPUT_BUFFER_TYPE_ENUM);
/// encoder output buffer type
pub const OUTPUT_BUFFER_TYPE: Property<OutputBufferType> = property!("AV1OutputBufferType");

/// `AMF_VIDEO_ENCODER_AV1_RECONSTRUCTED_PICTURE`. Output: read it from the encoded buffer.
///
/// Header note: AMFInterface(AMFSurface); returns reconstructed picture as an
/// AMFSurface attached to the output buffer as property
/// AMF_VIDEO_ENCODER_RECONSTRUCTED_PICTURE of AMFInterface type
pub const RECONSTRUCTED_PICTURE: Property<Surface> = property!("Av1ReconstructedPicture");

/// `AMF_VIDEO_ENCODER_AV1_STATISTIC_PSNR_Y`. Output: read it from the encoded buffer.
///
/// Header note: double; PSNR Y
pub const STATISTIC_PSNR_Y: Property<f64> = property!("Av1PSNRY");

/// `AMF_VIDEO_ENCODER_AV1_STATISTIC_PSNR_U`. Output: read it from the encoded buffer.
///
/// Header note: double; PSNR U
pub const STATISTIC_PSNR_U: Property<f64> = property!("Av1PSNRU");

/// `AMF_VIDEO_ENCODER_AV1_STATISTIC_PSNR_V`. Output: read it from the encoded buffer.
///
/// Header note: double; PSNR V
pub const STATISTIC_PSNR_V: Property<f64> = property!("Av1PSNRV");

/// `AMF_VIDEO_ENCODER_AV1_STATISTIC_PSNR_ALL`. Output: read it from the encoded buffer.
///
/// Header note: double; PSNR All
pub const STATISTIC_PSNR_ALL: Property<f64> = property!("Av1PSNRALL");

/// `AMF_VIDEO_ENCODER_AV1_STATISTIC_SSIM_Y`. Output: read it from the encoded buffer.
///
/// Header note: double; SSIM Y
pub const STATISTIC_SSIM_Y: Property<f64> = property!("Av1SSIMY");

/// `AMF_VIDEO_ENCODER_AV1_STATISTIC_SSIM_U`. Output: read it from the encoded buffer.
///
/// Header note: double; SSIM U
pub const STATISTIC_SSIM_U: Property<f64> = property!("Av1SSIMU");

/// `AMF_VIDEO_ENCODER_AV1_STATISTIC_SSIM_V`. Output: read it from the encoded buffer.
///
/// Header note: double; SSIM V
pub const STATISTIC_SSIM_V: Property<f64> = property!("Av1SSIMV");

/// `AMF_VIDEO_ENCODER_AV1_STATISTIC_SSIM_ALL`. Output: read it from the encoded buffer.
///
/// Header note: double; SSIM ALL
pub const STATISTIC_SSIM_ALL: Property<f64> = property!("Av1SSIMALL");

/// `AMF_VIDEO_ENCODER_AV1_STATISTIC_FRAME_Q_INDEX`. Output: read it from the encoded buffer.
///
/// Header note: amf_int64; Rate control base frame/initial QIndex
pub const STATISTIC_FRAME_Q_INDEX: Property<i64> = property!("Av1StatisticsFeedbackFrameQIndex");

/// `AMF_VIDEO_ENCODER_AV1_STATISTIC_AVERAGE_Q_INDEX`. Output: read it from the encoded buffer.
///
/// Header note: amf_int64; Average QIndex of all encoded SBs in a picture.
/// Value may be different from the one reported by bitstream analyzer when
/// there are skipped SBs.
pub const STATISTIC_AVERAGE_Q_INDEX: Property<i64> = property!("Av1StatisticsFeedbackAvgQIndex");

/// `AMF_VIDEO_ENCODER_AV1_STATISTIC_MAX_Q_INDEX`. Output: read it from the encoded buffer.
///
/// Header note: amf_int64; Max QIndex among all encoded SBs in a picture. Value
/// may be different from the one reported by bitstream analyzer when there are
/// skipped SBs.
pub const STATISTIC_MAX_Q_INDEX: Property<i64> = property!("Av1StatisticsFeedbackMaxQIndex");

/// `AMF_VIDEO_ENCODER_AV1_STATISTIC_MIN_Q_INDEX`. Output: read it from the encoded buffer.
///
/// Header note: amf_int64; Min QIndex among all encoded SBs in a picture. Value
/// may be different from the one reported by bitstream analyzer when there are
/// skipped SBs.
pub const STATISTIC_MIN_Q_INDEX: Property<i64> = property!("Av1StatisticsFeedbackMinQIndex");

/// `AMF_VIDEO_ENCODER_AV1_STATISTIC_PIX_NUM_INTRA`. Output: read it from the encoded buffer.
///
/// Header note: amf_int64; Number of the intra encoded pixels
pub const STATISTIC_PIX_NUM_INTRA: Property<i64> = property!("Av1StatisticsFeedbackPixNumIntra");

/// `AMF_VIDEO_ENCODER_AV1_STATISTIC_PIX_NUM_INTER`. Output: read it from the encoded buffer.
///
/// Header note: amf_int64; Number of the inter encoded pixels
pub const STATISTIC_PIX_NUM_INTER: Property<i64> = property!("Av1StatisticsFeedbackPixNumInter");

/// `AMF_VIDEO_ENCODER_AV1_STATISTIC_PIX_NUM_SKIP`. Output: read it from the encoded buffer.
///
/// Header note: amf_int64; Number of the skip mode pixels
pub const STATISTIC_PIX_NUM_SKIP: Property<i64> = property!("Av1StatisticsFeedbackPixNumSkip");

/// `AMF_VIDEO_ENCODER_AV1_STATISTIC_BITCOUNT_RESIDUAL`. Output: read it from the encoded buffer.
///
/// Header note: amf_int64; The bit count that corresponds to residual data
pub const STATISTIC_BITCOUNT_RESIDUAL: Property<i64> =
    property!("Av1StatisticsFeedbackBitcountResidual");

/// `AMF_VIDEO_ENCODER_AV1_STATISTIC_BITCOUNT_MOTION`. Output: read it from the encoded buffer.
///
/// Header note: amf_int64; The bit count that corresponds to motion vectors
pub const STATISTIC_BITCOUNT_MOTION: Property<i64> =
    property!("Av1StatisticsFeedbackBitcountMotion");

/// `AMF_VIDEO_ENCODER_AV1_STATISTIC_BITCOUNT_INTER`. Output: read it from the encoded buffer.
///
/// Header note: amf_int64; The bit count that are assigned to inter SBs
pub const STATISTIC_BITCOUNT_INTER: Property<i64> = property!("Av1StatisticsFeedbackBitcountInter");

/// `AMF_VIDEO_ENCODER_AV1_STATISTIC_BITCOUNT_INTRA`. Output: read it from the encoded buffer.
///
/// Header note: amf_int64; The bit count that are assigned to intra SBs
pub const STATISTIC_BITCOUNT_INTRA: Property<i64> = property!("Av1StatisticsFeedbackBitcountIntra");

/// `AMF_VIDEO_ENCODER_AV1_STATISTIC_BITCOUNT_ALL_MINUS_HEADER`. Output: read it from the encoded buffer.
///
/// Header note: amf_int64; The bit count of the bitstream excluding header
pub const STATISTIC_BITCOUNT_ALL_MINUS_HEADER: Property<i64> =
    property!("Av1StatisticsFeedbackBitcountAllMinusHeader");

/// `AMF_VIDEO_ENCODER_AV1_STATISTIC_MV_X`. Output: read it from the encoded buffer.
///
/// Header note: amf_int64; Accumulated absolute values of horizontal MV's
pub const STATISTIC_MV_X: Property<i64> = property!("Av1StatisticsFeedbackMvX");

/// `AMF_VIDEO_ENCODER_AV1_STATISTIC_MV_Y`. Output: read it from the encoded buffer.
///
/// Header note: amf_int64; Accumulated absolute values of vertical MV's
pub const STATISTIC_MV_Y: Property<i64> = property!("Av1StatisticsFeedbackMvY");

/// `AMF_VIDEO_ENCODER_AV1_STATISTIC_RD_COST_FINAL`. Output: read it from the encoded buffer.
///
/// Header note: amf_int64; Frame level final RD cost for full encoding
pub const STATISTIC_RD_COST_FINAL: Property<i64> = property!("Av1StatisticsFeedbackRdCostFinal");

/// `AMF_VIDEO_ENCODER_AV1_STATISTIC_RD_COST_INTRA`. Output: read it from the encoded buffer.
///
/// Header note: amf_int64; Frame level intra RD cost for full encoding
pub const STATISTIC_RD_COST_INTRA: Property<i64> = property!("Av1StatisticsFeedbackRdCostIntra");

/// `AMF_VIDEO_ENCODER_AV1_STATISTIC_RD_COST_INTER`. Output: read it from the encoded buffer.
///
/// Header note: amf_int64; Frame level inter RD cost for full encoding
pub const STATISTIC_RD_COST_INTER: Property<i64> = property!("Av1StatisticsFeedbackRdCostInter");

/// `AMF_VIDEO_ENCODER_AV1_STATISTIC_SAD_FINAL`. Output: read it from the encoded buffer.
///
/// Header note: amf_int64; Frame level final SAD for full encoding
pub const STATISTIC_SAD_FINAL: Property<i64> = property!("Av1StatisticsFeedbackSadFinal");

/// `AMF_VIDEO_ENCODER_AV1_STATISTIC_SAD_INTRA`. Output: read it from the encoded buffer.
///
/// Header note: amf_int64; Frame level intra SAD for full encoding
pub const STATISTIC_SAD_INTRA: Property<i64> = property!("Av1StatisticsFeedbackSadIntra");

/// `AMF_VIDEO_ENCODER_AV1_STATISTIC_SAD_INTER`. Output: read it from the encoded buffer.
///
/// Header note: amf_int64; Frame level inter SAD for full encoding
pub const STATISTIC_SAD_INTER: Property<i64> = property!("Av1StatisticsFeedbackSadInter");

/// `AMF_VIDEO_ENCODER_AV1_STATISTIC_SSE`. Output: read it from the encoded buffer.
///
/// Header note: amf_int64; Frame level SSE (only calculated for AV1)
pub const STATISTIC_SSE: Property<i64> = property!("Av1StatisticsFeedbackSSE");

/// `AMF_VIDEO_ENCODER_AV1_STATISTIC_VARIANCE`. Output: read it from the encoded buffer.
///
/// Header note: amf_int64; Frame level variance for full encoding
pub const STATISTIC_VARIANCE: Property<i64> = property!("Av1StatisticsFeedbackVariance");

/// `AMF_VIDEO_ENCODER_AV1_BLOCK_Q_INDEX_MAP`. Output: read it from the encoded buffer.
///
/// Header note: AMFInterface(AMFSurface); AMFSurface of format
/// AMF_SURFACE_GRAY32 containing block level QIndex values
pub const BLOCK_Q_INDEX_MAP: Property<Surface> = property!("Av1BlockQIndexMap");

/// `AMF_VIDEO_ENCODER_AV1_CAP_NUM_OF_HW_INSTANCES`. Capability: read it from `Caps`.
///
/// Header note: amf_int64; default = N/A; number of HW encoder instances
pub const CAP_NUM_OF_HW_INSTANCES: Property<i64> = property!("Av1CapNumOfHwInstances");

/// `AMF_VIDEO_ENCODER_AV1_CAP_MAX_THROUGHPUT`. Capability: read it from `Caps`.
///
/// Header note: amf_int64; default = N/A; MAX throughput for AV1 encoder in MB
/// (16 x 16 pixel)
pub const CAP_MAX_THROUGHPUT: Property<i64> = property!("Av1CapMaxThroughput");

/// `AMF_VIDEO_ENCODER_AV1_CAP_REQUESTED_THROUGHPUT`. Capability: read it from `Caps`.
///
/// Header note: amf_int64; default = N/A; Currently total requested throughput
/// for AV1 encode in MB (16 x 16 pixel)
pub const CAP_REQUESTED_THROUGHPUT: Property<i64> = property!("Av1CapRequestedThroughput");

/// `AMF_VIDEO_ENCODER_AV1_CAP_COLOR_CONVERSION`. Capability: read it from `Caps`.
///
/// Header note: amf_int64(AMF_ACCELERATION_TYPE); default = N/A; type of
/// supported color conversion.
pub const CAP_COLOR_CONVERSION: Property<AccelerationType> = property!("Av1CapColorConversion");

/// `AMF_VIDEO_ENCODER_AV1_CAP_PRE_ANALYSIS`. Capability: read it from `Caps`.
///
/// Header note: amf_bool - pre analysis module is available.
pub const CAP_PRE_ANALYSIS: Property<bool> = property!("Av1PreAnalysis");

/// `AMF_VIDEO_ENCODER_AV1_CAP_MAX_BITRATE`. Capability: read it from `Caps`.
///
/// Header note: amf_int64; default = N/A; Maximum bit rate in bits
pub const CAP_MAX_BITRATE: Property<i64> = property!("Av1MaxBitrate");

/// `AMF_VIDEO_ENCODER_AV1_CAP_MAX_PROFILE`. Capability: read it from `Caps`.
///
/// Header note: amf_int64(AMF_VIDEO_ENCODER_AV1_PROFILE_ENUM); default = N/A;
/// max value of code profile
pub const CAP_MAX_PROFILE: Property<Profile> = property!("Av1MaxProfile");

/// `AMF_VIDEO_ENCODER_AV1_CAP_MAX_LEVEL`. Capability: read it from `Caps`.
///
/// Header note: amf_int64(AMF_VIDEO_ENCODER_AV1_LEVEL_ENUM); default = N/A; max
/// value of codec level
pub const CAP_MAX_LEVEL: Property<Level> = property!("Av1MaxLevel");

/// `AMF_VIDEO_ENCODER_AV1_CAP_MAX_NUM_TEMPORAL_LAYERS`. Capability: read it from `Caps`.
///
/// Header note: amf_int64; default = N/A; The cap of maximum number of temporal
/// layers
pub const CAP_MAX_NUM_TEMPORAL_LAYERS: Property<i64> = property!("Av1CapMaxNumTemporalLayers");

/// `AMF_VIDEO_ENCODER_AV1_CAP_MAX_NUM_LTR_FRAMES`. Capability: read it from `Caps`.
///
/// Header note: amf_int64; default = N/A; The cap of maximum number of LTR
/// frames. This value is calculated based on current value of
/// AMF_VIDEO_ENCODER_AV1_MAX_NUM_TEMPORAL_LAYERS.
pub const CAP_MAX_NUM_LTR_FRAMES: Property<i64> = property!("Av1CapMaxNumLTRFrames");

/// `AMF_VIDEO_ENCODER_AV1_CAP_SUPPORT_TILE_OUTPUT`. Capability: read it from `Caps`.
///
/// Header note: amf_bool; if tile output is supported
pub const CAP_SUPPORT_TILE_OUTPUT: Property<bool> = property!("AV1SupportTileOutput");

/// `AMF_VIDEO_ENCODER_AV1_CAP_BFRAMES`. Capability: read it from `Caps`.
///
/// Header note: amf_bool; if b frames are supported for AV1
pub const CAP_BFRAMES: Property<bool> = property!("AV1BFrames");

/// `AMF_VIDEO_ENCODER_AV1_CAP_SUPPORT_SMART_ACCESS_VIDEO`. Capability: read it from `Caps`.
///
/// Header note: amf_bool; returns true if system supports SmartAccess Video
pub const CAP_SUPPORT_SMART_ACCESS_VIDEO: Property<bool> =
    property!("Av1EncoderSupportSmartAccessVideo");

/// `AMF_VIDEO_ENCODER_AV1_CAP_WIDTH_ALIGNMENT_FACTOR`. Capability: read it from `Caps`.
///
/// Header note: amf_int64; default = 1; The encoder capability for width
/// alignment
pub const CAP_WIDTH_ALIGNMENT_FACTOR: Property<i64> = property!("Av1WidthAlignmentFactor");

/// `AMF_VIDEO_ENCODER_AV1_CAP_HEIGHT_ALIGNMENT_FACTOR`. Capability: read it from `Caps`.
///
/// Header note: amf_int64; default = 1; The encoder capability for height
/// alignment
pub const CAP_HEIGHT_ALIGNMENT_FACTOR: Property<i64> = property!("Av1HeightAlignmentFactor");

/// `AMF_VIDEO_ENCODER_AV1_MULTI_HW_INSTANCE_ENCODE`. Capability: read it from `Caps`.
///
/// Header note: amf_bool; flag to enable AV1 multi VCN encode.
pub const MULTI_HW_INSTANCE_ENCODE: Property<bool> = property!("Av1MultiHwInstanceEncode");

/// `AMF_VIDEO_ENCODER_AV1_INPUT_FULL_RANGE_COLOR`. Capability: read it from `Caps`.
///
/// Header note: amf_bool; default = false; indicates color range of RGB/YUV
/// input is FULL. e.g. for 8bit (0,255)
pub const INPUT_FULL_RANGE_COLOR: Property<bool> = property!("Av1InputFullRangeColor");

/// `AMF_VIDEO_ENCODER_AV1_OUTPUT_FULL_RANGE_COLOR`. Capability: read it from `Caps`.
///
/// Header note: amf_bool; default = false; indicates color range of YUV output
/// is FULL. e.g. for 8bit (0,255)
pub const OUTPUT_FULL_RANGE_COLOR: Property<bool> = property!("Av1NominalRange");

/// `AMF_VIDEO_ENCODER_AV1_MAX_CONSECUTIVE_BPICTURES`. Component property, static: set it before `init`.
///
/// Header note: amf_int64; default 0. Maximum number of consecutive B frames
/// for B frame encoding
pub const MAX_CONSECUTIVE_BPICTURES: Property<i64> = property!("Av1MaxConsecutiveBPictures");

/// `AMF_VIDEO_ENCODER_AV1_B_PIC_PATTERN`. Component property, static: set it before `init`.
///
/// Header note: amf_int64; default 0. Number of B frames for B frame encoding
pub const B_PIC_PATTERN: Property<i64> = property!("Av1BPicturesPattern");

/// `AMF_VIDEO_ENCODER_AV1_ADAPTIVE_MINIGOP`. Component property, static: set it before `init`.
///
/// Header note: amf_bool; default false. Adaptive miniGOP size for B frame
/// encoding
pub const ADAPTIVE_MINIGOP: Property<bool> = property!("Av1AdaptiveMiniGop");
