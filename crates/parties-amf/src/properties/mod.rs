//! The property keys of the encoder and decoder components, one module per
//! header.
//!
//! Every key carries the name it has in the AMF headers without the common
//! prefix, so `AMF_VIDEO_ENCODER_HEVC_TARGET_BITRATE` is
//! [`hevc::TARGET_BITRATE`], and says in its documentation where it applies:
//!
//! | Kind | Set or read on | When |
//! |---|---|---|
//! | Component property, static | the [`Component`](crate::Component) | before `init` |
//! | Component property, dynamic | the [`Component`](crate::Component) | any time |
//! | Per frame | the input [`Surface`](crate::Surface) | before it is submitted |
//! | Output | the [`Buffer`](crate::Buffer) an encoder returns | after `query_output` |
//! | Capability | [`Caps`](crate::Caps) | any time |
//!
//! The "header note" under each key is the comment the AMF header gives it:
//! type, default and meaning, in AMD's words.
//!
//! The tables were transcribed from the headers of AMF SDK 1.5.0 with a
//! script and then checked by hand; properties the headers mark as deprecated
//! are left out. A property a newer runtime adds can be declared with
//! [`property!`](macro@crate::property).

pub mod av1;
pub mod color;
pub mod decoder;
pub mod h264;
pub mod hevc;

#[cfg(test)]
mod tests {
    use crate::property::Property;

    /// The names of one table, for the checks below.
    fn names<const N: usize>(keys: [&'static str; N]) -> Vec<&'static str> {
        keys.to_vec()
    }

    fn name<T>(key: Property<T>) -> &'static str {
        key.name()
    }

    #[test]
    fn the_keys_the_low_latency_encoder_uses_have_the_names_of_the_headers() {
        use super::{av1, h264, hevc};
        assert_eq!(
            names([
                name(h264::USAGE),
                name(h264::QUALITY_PRESET),
                name(h264::LOWLATENCY_MODE),
                name(h264::RATE_CONTROL_METHOD),
                name(h264::TARGET_BITRATE),
                name(h264::PEAK_BITRATE),
                name(h264::VBV_BUFFER_SIZE),
                name(h264::MAX_AU_SIZE),
                name(h264::IDR_PERIOD),
                name(h264::QUERY_TIMEOUT),
                name(h264::FORCE_PICTURE_TYPE),
                name(h264::OUTPUT_DATA_TYPE),
            ]),
            [
                "Usage",
                "QualityPreset",
                "LowLatencyInternal",
                "RateControlMethod",
                "TargetBitrate",
                "PeakBitrate",
                "VBVBufferSize",
                "MaxAUSize",
                "IDRPeriod",
                "QueryTimeout",
                "ForcePictureType",
                "OutputDataType",
            ]
        );
        assert_eq!(
            names([
                name(hevc::USAGE),
                name(hevc::TARGET_BITRATE),
                name(hevc::VBV_BUFFER_SIZE),
                name(hevc::GOP_SIZE),
                name(hevc::INSERT_HEADER),
                name(hevc::OUTPUT_DATA_TYPE),
            ]),
            [
                "HevcUsage",
                "HevcTargetBitrate",
                "HevcVBVBufferSize",
                "HevcGOPSize",
                "HevcInsertHeader",
                "HevcOutputDataType",
            ]
        );
        assert_eq!(
            names([
                name(av1::USAGE),
                name(av1::ENCODING_LATENCY_MODE),
                name(av1::TARGET_BITRATE),
                name(av1::MAX_COMPRESSED_FRAME_SIZE),
                name(av1::FORCE_FRAME_TYPE),
                name(av1::OUTPUT_FRAME_TYPE),
            ]),
            [
                "Av1Usage",
                "Av1EncodingLatencyMode",
                "Av1TargetBitrate",
                "Av1MaxCompressedFrameSize",
                "Av1ForceFrameType",
                "Av1OutputFrameType",
            ]
        );
    }

    #[test]
    fn enumerations_keep_the_numbers_of_the_headers() {
        use super::{av1, color, decoder, h264, hevc};
        // VideoEncoderVCE.h
        assert_eq!(h264::Usage::LowLatency.raw(), 2);
        assert_eq!(h264::RateControlMethod::Cbr.raw(), 1);
        assert_eq!(h264::QualityPreset::Speed.raw(), 1);
        assert_eq!(h264::PictureType::Idr.raw(), 2);
        assert_eq!(h264::OutputDataType::Idr.raw(), 0);
        assert_eq!(h264::Profile::ConstrainedHigh.raw(), 257);
        assert_eq!(h264::Level::L4_2.raw(), 42);
        // VideoEncoderHEVC.h: the same names, other numbers.
        assert_eq!(hevc::Usage::LowLatency.raw(), 2);
        assert_eq!(hevc::RateControlMethod::Cbr.raw(), 3);
        assert_eq!(hevc::QualityPreset::Speed.raw(), 10);
        assert_eq!(hevc::PictureType::Idr.raw(), 2);
        assert_eq!(hevc::HeaderInsertionMode::IdrAligned.raw(), 2);
        // VideoEncoderAV1.h
        assert_eq!(av1::Usage::LowLatency.raw(), 1);
        assert_eq!(av1::Usage::UltraLowLatency.raw(), 2);
        assert_eq!(av1::RateControlMethod::Cbr.raw(), 3);
        assert_eq!(av1::QualityPreset::Speed.raw(), 100);
        assert_eq!(av1::EncodingLatencyMode::RealTime.raw(), 2);
        assert_eq!(av1::ForceFrameType::Key.raw(), 1);
        assert_eq!(av1::OutputFrameType::Key.raw(), 0);
        assert_eq!(av1::HeaderInsertionMode::KeyFrameAligned.raw(), 2);
        // VideoDecoderUVD.h, ColorSpace.h
        assert_eq!(decoder::ReorderMode::LowLatency.raw(), 2);
        assert_eq!(color::ColorProfile::FULL_601, color::ColorProfile::Jpeg);
        assert_eq!(color::ColorProfile::Full709.raw(), 7);
        assert_eq!(color::ColorBitDepth::Bits10.raw(), 10);
    }

    #[test]
    fn every_enumeration_value_reads_back() {
        use super::{av1, h264, hevc};
        for &value in h264::RateControlMethod::ALL {
            assert_eq!(h264::RateControlMethod::from_raw(value.raw()), Some(value));
        }
        for &value in hevc::Level::ALL {
            assert_eq!(hevc::Level::from_raw(value.raw()), Some(value));
        }
        for &value in av1::Level::ALL {
            assert_eq!(av1::Level::from_raw(value.raw()), Some(value));
        }
        assert_eq!(h264::RateControlMethod::from_raw(99), None);
    }
}
