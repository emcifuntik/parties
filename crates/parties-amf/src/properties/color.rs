//! Colour description shared by the encoders and decoders
//! (`components/ColorSpace.h`).
//
// The names, values and notes in this file are taken from `components/ColorSpace.h` of AMF
// SDK 1.5.0, which is under the MIT licence, copyright (c) Advanced Micro
// Devices, Inc.; the full notice is in `src/ffi.rs`.

use crate::data::Buffer;
use crate::property::Property;

amf_enum! {
    /// `AMF_VIDEO_CONVERTER_COLOR_PROFILE_ENUM`.
    pub enum ColorProfile {
        /// `AMF_VIDEO_CONVERTER_COLOR_PROFILE_UNKNOWN`.
        Unknown = -1,
        /// `AMF_VIDEO_CONVERTER_COLOR_PROFILE_601`: studio range.
        L601 = 0,
        /// `AMF_VIDEO_CONVERTER_COLOR_PROFILE_709`: studio range.
        L709 = 1,
        /// `AMF_VIDEO_CONVERTER_COLOR_PROFILE_2020`: studio range.
        L2020 = 2,
        /// `AMF_VIDEO_CONVERTER_COLOR_PROFILE_JPEG`: full range 601.
        Jpeg = 3,
        /// `AMF_VIDEO_CONVERTER_COLOR_PROFILE_FULL_709`: full range.
        Full709 = 7,
        /// `AMF_VIDEO_CONVERTER_COLOR_PROFILE_FULL_2020`: full range.
        Full2020 = 8,
    }
}

amf_enum! {
    /// `AMF_COLOR_PRIMARIES_ENUM`.
    pub enum ColorPrimaries {
        /// `AMF_COLOR_PRIMARIES_UNDEFINED`.
        Undefined = 0,
        /// `AMF_COLOR_PRIMARIES_BT709`.
        Bt709 = 1,
        /// `AMF_COLOR_PRIMARIES_UNSPECIFIED`.
        Unspecified = 2,
        /// `AMF_COLOR_PRIMARIES_RESERVED`.
        Reserved = 3,
        /// `AMF_COLOR_PRIMARIES_BT470M`.
        Bt470m = 4,
        /// `AMF_COLOR_PRIMARIES_BT470BG`.
        Bt470bg = 5,
        /// `AMF_COLOR_PRIMARIES_SMPTE170M`: BT601.
        Smpte170m = 6,
        /// `AMF_COLOR_PRIMARIES_SMPTE240M`.
        Smpte240m = 7,
        /// `AMF_COLOR_PRIMARIES_FILM`.
        Film = 8,
        /// `AMF_COLOR_PRIMARIES_BT2020`.
        Bt2020 = 9,
        /// `AMF_COLOR_PRIMARIES_SMPTE428`.
        Smpte428 = 10,
        /// `AMF_COLOR_PRIMARIES_SMPTE431`.
        Smpte431 = 11,
        /// `AMF_COLOR_PRIMARIES_SMPTE432`.
        Smpte432 = 12,
        /// `AMF_COLOR_PRIMARIES_JEDEC_P22`.
        JedecP22 = 22,
        /// `AMF_COLOR_PRIMARIES_CCCS`: Common Composition Color Space or scRGB.
        Cccs = 1000,
    }
}

amf_enum! {
    /// `AMF_COLOR_TRANSFER_CHARACTERISTIC_ENUM`.
    pub enum TransferCharacteristic {
        /// `AMF_COLOR_TRANSFER_CHARACTERISTIC_UNDEFINED`.
        Undefined = 0,
        /// `AMF_COLOR_TRANSFER_CHARACTERISTIC_BT709`: BT709.
        Bt709 = 1,
        /// `AMF_COLOR_TRANSFER_CHARACTERISTIC_UNSPECIFIED`.
        Unspecified = 2,
        /// `AMF_COLOR_TRANSFER_CHARACTERISTIC_RESERVED`.
        Reserved = 3,
        /// `AMF_COLOR_TRANSFER_CHARACTERISTIC_GAMMA22`: BT470_M.
        Gamma22 = 4,
        /// `AMF_COLOR_TRANSFER_CHARACTERISTIC_GAMMA28`: BT470.
        Gamma28 = 5,
        /// `AMF_COLOR_TRANSFER_CHARACTERISTIC_SMPTE170M`: BT601.
        Smpte170m = 6,
        /// `AMF_COLOR_TRANSFER_CHARACTERISTIC_SMPTE240M`: SMPTE 240M.
        Smpte240m = 7,
        /// `AMF_COLOR_TRANSFER_CHARACTERISTIC_LINEAR`.
        Linear = 8,
        /// `AMF_COLOR_TRANSFER_CHARACTERISTIC_LOG`: LOG10.
        Log = 9,
        /// `AMF_COLOR_TRANSFER_CHARACTERISTIC_LOG_SQRT`: LOG10 SQRT.
        LogSqrt = 10,
        /// `AMF_COLOR_TRANSFER_CHARACTERISTIC_IEC61966_2_4`.
        Iec6196624 = 11,
        /// `AMF_COLOR_TRANSFER_CHARACTERISTIC_BT1361_ECG`.
        Bt1361Ecg = 12,
        /// `AMF_COLOR_TRANSFER_CHARACTERISTIC_IEC61966_2_1`.
        Iec6196621 = 13,
        /// `AMF_COLOR_TRANSFER_CHARACTERISTIC_BT2020_10`: BT709.
        Bt202010 = 14,
        /// `AMF_COLOR_TRANSFER_CHARACTERISTIC_BT2020_12`: BT709.
        Bt202012 = 15,
        /// `AMF_COLOR_TRANSFER_CHARACTERISTIC_SMPTE2084`: PQ.
        Smpte2084 = 16,
        /// `AMF_COLOR_TRANSFER_CHARACTERISTIC_SMPTE428`.
        Smpte428 = 17,
        /// `AMF_COLOR_TRANSFER_CHARACTERISTIC_ARIB_STD_B67`: HLG.
        AribStdB67 = 18,
    }
}

amf_enum! {
    /// `AMF_COLOR_MATRIX_COEFF_ENUM`.
    pub enum MatrixCoefficients {
        /// `AMF_COLOR_MATRIX_COEFF_UNKNOWN`.
        Unknown = -1,
        /// `AMF_COLOR_MATRIX_COEFF_GBR`: RGB.
        Gbr = 0,
        /// `AMF_COLOR_MATRIX_COEFF_BT_709`: BT.709.
        Bt709 = 1,
        /// `AMF_COLOR_MATRIX_COEFF_UNSPECIFIED`: Unspecified.
        Unspecified = 2,
        /// `AMF_COLOR_MATRIX_COEFF_RESERVED`: For future use.
        Reserved = 3,
        /// `AMF_COLOR_MATRIX_COEFF_FCC`: US FCC 73.628.
        Fcc = 4,
        /// `AMF_COLOR_MATRIX_COEFF_BT_470_B_G`: BT.470 System B, G (historical).
        Bt470BG = 5,
        /// `AMF_COLOR_MATRIX_COEFF_BT_601`: BT.601.
        Bt601 = 6,
        /// `AMF_COLOR_MATRIX_COEFF_SMPTE_240`: SMPTE 240 M.
        Smpte240 = 7,
        /// `AMF_COLOR_MATRIX_COEFF_SMPTE_YCGCO`: YCgCo.
        SmpteYcgco = 8,
        /// `AMF_COLOR_MATRIX_COEFF_BT_2020_NCL`: BT.2020 non-constant luminance, BT.2100 YCbCr.
        Bt2020Ncl = 9,
        /// `AMF_COLOR_MATRIX_COEFF_BT_2020_CL`: BT.2020 constant luminance.
        Bt2020Cl = 10,
        /// `AMF_COLOR_MATRIX_COEFF_SMPTE_2085`: SMPTE ST 2085 YDzDx.
        Smpte2085 = 11,
        /// `AMF_COLOR_MATRIX_COEFF_CHROMAT_NCL`: (only used in AV1) Chromaticity-derived non-constant luminance.
        ChromatNcl = 12,
        /// `AMF_COLOR_MATRIX_COEFF_CHROMAT_CL`: (only used in AV1) Chromaticity-derived constant luminance.
        ChromatCl = 13,
        /// `AMF_COLOR_MATRIX_COEFF_ICTCP`: (only used in AV1) BT.2100 ICtCp.
        Ictcp = 14,
    }
}

amf_enum! {
    /// `AMF_COLOR_BIT_DEPTH_ENUM`.
    pub enum ColorBitDepth {
        /// `AMF_COLOR_BIT_DEPTH_UNDEFINED`.
        Undefined = 0,
        /// `AMF_COLOR_BIT_DEPTH_8`.
        Bits8 = 8,
        /// `AMF_COLOR_BIT_DEPTH_10`.
        Bits10 = 10,
    }
}

amf_enum! {
    /// `AMF_COLOR_RANGE_ENUM`.
    pub enum ColorRange {
        /// `AMF_COLOR_RANGE_UNDEFINED`.
        Undefined = 0,
        /// `AMF_COLOR_RANGE_STUDIO`.
        Studio = 1,
        /// `AMF_COLOR_RANGE_FULL`.
        Full = 2,
    }
}

/// `AMF_VIDEO_COLOR_TRANSFER_CHARACTERISTIC`.
///
/// Header note: amf_int64(AMF_COLOR_TRANSFER_CHARACTERISTIC_ENUM); default =
/// AMF_COLOR_TRANSFER_CHARACTERISTIC_UNDEFINED, ISO/IEC 23001-8_2013 Section
/// 7.2 See ColorSpace.h for enum
pub const TRANSFER_CHARACTERISTIC: Property<TransferCharacteristic> =
    property!("ColorTransferChar");

/// `AMF_VIDEO_COLOR_PRIMARIES`.
///
/// Header note: amf_int64(AMF_COLOR_PRIMARIES_ENUM); default =
/// AMF_COLOR_PRIMARIES_UNDEFINED, ISO/IEC 23001-8_2013 Section 7.1 See
/// ColorSpace.h for enum
pub const PRIMARIES: Property<ColorPrimaries> = property!("ColorPrimaries");

/// `AMF_VIDEO_COLOR_RANGE`.
///
/// Header note: amf_int64(AMF_COLOR_RANGE_ENUM) default =
/// AMF_COLOR_RANGE_UNDEFINED
pub const RANGE: Property<ColorRange> = property!("ColorRange");

/// `AMF_VIDEO_COLOR_HDR_METADATA`.
///
/// Header note: AMFBuffer containing AMFHDRMetadata; default NULL
pub const HDR_METADATA: Property<Buffer> = property!("HdrMetadata");

impl ColorProfile {
    /// `AMF_VIDEO_CONVERTER_COLOR_PROFILE_FULL_601`: full range BT.601, the
    /// same number as [`ColorProfile::Jpeg`].
    pub const FULL_601: Self = Self::Jpeg;
}
