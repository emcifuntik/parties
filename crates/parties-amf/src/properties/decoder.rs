//! Properties of the hardware video decoders (`components/VideoDecoderUVD.h`).
//
// The names, values and notes in this file are taken from `components/VideoDecoderUVD.h` of AMF
// SDK 1.5.0, which is under the MIT licence, copyright (c) Advanced Micro
// Devices, Inc.; the full notice is in `src/ffi.rs`.

use crate::data::Buffer;
use crate::properties::color::{ColorPrimaries, ColorProfile, ColorRange, TransferCharacteristic};
use crate::property::Property;
use crate::types::{Size, SurfaceFormat};

amf_enum! {
    /// `AMF_VIDEO_DECODER_MODE_ENUM`.
    pub enum ReorderMode {
        /// `AMF_VIDEO_DECODER_MODE_REGULAR`: DPB delay is based on number of reference frames + 1 (from SPS).
        Regular = 0,
        /// `AMF_VIDEO_DECODER_MODE_COMPLIANT`: DPB delay is based on profile - up to 16.
        Compliant = 1,
        /// `AMF_VIDEO_DECODER_MODE_LOW_LATENCY`: DPB delay is 0. Expect stream with no reordering in P-Frames or B-Frames. B-frames can be present as long as they do not introduce any frame re-ordering.
        LowLatency = 2,
    }
}

amf_enum! {
    /// `AMF_TIMESTAMP_MODE_ENUM`.
    pub enum TimestampMode {
        /// `AMF_TS_PRESENTATION`: default. decoder will preserve timestamps from input to output.
        Presentation = 0,
        /// `AMF_TS_SORT`: decoder will resort PTS list.
        Sort = 1,
        /// `AMF_TS_DECODE`: timestamps reflect decode order - decoder will reuse them.
        Decode = 2,
    }
}

/// `AMF_VIDEO_DECODER_SURFACE_COPY`.
///
/// Header note: amf_bool; default = false; return output surfaces as a copy
pub const SURFACE_COPY: Property<bool> = property!("SurfaceCopy");

/// `AMF_VIDEO_DECODER_EXTRADATA`.
///
/// Header note: AMFInterface* -\> AMFBuffer* - AVCC - size length + SPS/PPS; or
/// as Annex B. Optional if stream is Annex B
pub const EXTRADATA: Property<Buffer> = property!("ExtraData");

/// `AMF_VIDEO_DECODER_FRAME_RATE`.
///
/// Header note: amf_double; default = 0.0, optional property to restore
/// duration in the output if needed
pub const FRAME_RATE: Property<f64> = property!("FrameRate");

/// `AMF_VIDEO_DECODER_ADAPTIVE_RESOLUTION_CHANGE`.
///
/// Header note: amf_bool; default = false; reuse allocated surfaces if new
/// resolution is smaller
pub const ADAPTIVE_RESOLUTION_CHANGE: Property<bool> = property!("AdaptiveResolutionChange");

/// `AMF_VIDEO_DECODER_ALLOC_SIZE`.
///
/// Header note: AMFSize; default (1920,1088); size of allocated surface if
/// AdaptiveResolutionChange is true
pub const ALLOC_SIZE: Property<Size> = property!("AllocSize");

/// `AMF_VIDEO_DECODER_CURRENT_SIZE`.
///
/// Header note: AMFSize; default = (0,0); current size of the video
pub const CURRENT_SIZE: Property<Size> = property!("CurrentSize");

/// `AMF_VIDEO_DECODER_REORDER_MODE`.
///
/// Header note: amf_int64(AMF_VIDEO_DECODER_MODE_ENUM); default =
/// AMF_VIDEO_DECODER_MODE_REGULAR;  defines number of surfaces in DPB list.
pub const REORDER_MODE: Property<ReorderMode> = property!("ReorderMode");

/// `AMF_VIDEO_DECODER_SURFACE_POOL_SIZE`.
///
/// Header note: amf_int64; number of surfaces in the decode pool = DPB list
/// size + number of surfaces for presentation
pub const SURFACE_POOL_SIZE: Property<i64> = property!("SurfacePoolSize");

/// `AMF_VIDEO_DECODER_DPB_SIZE`.
///
/// Header note: amf_int64; minimum number of surfaces for reordering
pub const DPB_SIZE: Property<i64> = property!("DPBSize");

/// `AMF_VIDEO_DECODER_CAP_NUM_OF_STREAMS`. Capability: read it from `Caps`.
///
/// Header note: amf_int64; maximum number of decode streams supported
pub const CAP_NUM_OF_STREAMS: Property<i64> = property!("NumOfStreams");

/// `AMF_VIDEO_DECODER_COLOR_TRANSFER_CHARACTERISTIC`.
///
/// Header note: amf_int64(AMF_COLOR_TRANSFER_CHARACTERISTIC_ENUM); default =
/// AMF_COLOR_TRANSFER_CHARACTERISTIC_UNDEFINED, ISO/IEC 23001-8_2013   7.2
pub const COLOR_TRANSFER_CHARACTERISTIC: Property<TransferCharacteristic> =
    property!("ColorTransferChar");

/// `AMF_VIDEO_DECODER_COLOR_PRIMARIES`.
///
/// Header note: amf_int64(AMF_COLOR_PRIMARIES_ENUM); default =
/// AMF_COLOR_PRIMARIES_UNDEFINED, ISO/IEC 23001-8_2013   7.1
pub const COLOR_PRIMARIES: Property<ColorPrimaries> = property!("ColorPrimaries");

/// `AMF_VIDEO_DECODER_HDR_METADATA`.
///
/// Header note: AMFBuffer containing AMFHDRMetadata; default NULL
pub const HDR_METADATA: Property<Buffer> = property!("HdrMetadata");

/// `AMF_VIDEO_DECODER_FULL_RANGE_COLOR`.
///
/// Header note: bool; default = false; false =  studio range, true = full range
pub const FULL_RANGE_COLOR: Property<bool> = property!("FullRangeColor");

/// `AMF_VIDEO_DECODER_COLOR_RANGE`.
///
/// Header note: amf_int64(AMF_COLOR_RANGE_ENUM) default =
/// AMF_COLOR_RANGE_UNDEFINED
pub const COLOR_RANGE: Property<ColorRange> = property!("ColorRange");

/// `AMF_VIDEO_DECODER_COLOR_PROFILE`.
///
/// Header note: amf_int64(AMF_VIDEO_CONVERTER_COLOR_PROFILE_ENUM); default =
/// AMF_VIDEO_CONVERTER_COLOR_PROFILE_UNKNOWN - mean AUTO
pub const COLOR_PROFILE: Property<ColorProfile> = property!("ColorProfile");

/// `AMF_VIDEO_DECODER_OUTPUT_TRANSFER_CHARACTERISTIC`.
///
/// Header note: amf_int64(AMF_COLOR_TRANSFER_CHARACTERISTIC_ENUM); default =
/// AMF_COLOR_TRANSFER_CHARACTERISTIC_UNDEFINED, ISO/IEC 23001-8_2013   7.2 See
/// VideoDecoderUVD.h for enum
pub const OUTPUT_TRANSFER_CHARACTERISTIC: Property<TransferCharacteristic> =
    property!("OutColorTransferChar");

/// `AMF_VIDEO_DECODER_OUTPUT_COLOR_PRIMARIES`.
///
/// Header note: amf_int64(AMF_COLOR_PRIMARIES_ENUM); default =
/// AMF_COLOR_PRIMARIES_UNDEFINED, ISO/IEC 23001-8_2013   7.1 See ColorSpace.h
/// for enum
pub const OUTPUT_COLOR_PRIMARIES: Property<ColorPrimaries> = property!("OutputColorPrimaries");

/// `AMF_VIDEO_DECODER_OUTPUT_HDR_METADATA`.
///
/// Header note: AMFBuffer containing AMFHDRMetadata; default NULL
pub const OUTPUT_HDR_METADATA: Property<Buffer> = property!("OutHDRMetadata");

/// `AMF_VIDEO_DECODER_LOW_LATENCY`.
///
/// Header note: amf_bool; default = false; true = low latency decode, false =
/// regular decode
pub const LOW_LATENCY: Property<bool> = property!("LowLatencyDecode");

/// `AMF_VIDEO_DECODER_ENABLE_SMART_ACCESS_VIDEO`.
///
/// Header note: amf_bool; default = false; true = enables smart access video
/// feature
pub const ENABLE_SMART_ACCESS_VIDEO: Property<bool> = property!("EnableDecoderSmartAccessVideo");

/// `AMF_VIDEO_DECODER_SKIP_TRANSFER_SMART_ACCESS_VIDEO`.
///
/// Header note: amf_bool; default = false; true = keeps output on GPU where it
/// ran
pub const SKIP_TRANSFER_SMART_ACCESS_VIDEO: Property<bool> =
    property!("SkipTransferSmartAccessVideo");

/// `AMF_VIDEO_DECODER_OUTPUT_FORMAT`.
///
/// Header note: amf_int64 (AMF_SURFACE_FORMAT) detected output format
pub const OUTPUT_FORMAT: Property<SurfaceFormat> = property!("OutputDecodeFormat");

/// `AMF_VIDEO_DECODER_CAP_SUPPORT_SMART_ACCESS_VIDEO`. Capability: read it from `Caps`.
///
/// Header note: amf_bool; returns true if system supports SmartAccess Video
pub const CAP_SUPPORT_SMART_ACCESS_VIDEO: Property<bool> = property!("SupportSmartAccessVideo");

/// `AMF_VIDEO_DECODER_SURFACE_CPU`.
///
/// Header note: amf_bool. default = false, true = hint to decoder that output
/// will be consumed on cpu
pub const SURFACE_CPU: Property<bool> = property!("SurfaceCpu");

/// `AMF_VIDEO_DECODER_INSTANCE_INDEX`.
///
/// Header note: amf_int64; selected HW instance idx
pub const INSTANCE_INDEX: Property<i64> = property!("DecoderInstance");

/// `AMF_VIDEO_DECODER_CAP_NUM_OF_HW_INSTANCES`. Capability: read it from `Caps`.
///
/// Header note: amf_int64 number of HW decoder instances
pub const CAP_NUM_OF_HW_INSTANCES: Property<i64> = property!("NumOfHwDecoderInstances");

/// `AMF_TIMESTAMP_MODE`.
///
/// Header note: amf_int64(AMF_TIMESTAMP_MODE_ENUM) - default
/// AMF_TS_PRESENTATION - how input timestamps are treated
pub const TIMESTAMP_MODE: Property<TimestampMode> = property!("TimestampMode");
