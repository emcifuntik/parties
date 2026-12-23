//! Codecs and the names of the components that implement them
//! (`components/VideoEncoderVCE.h`, `VideoEncoderHEVC.h`, `VideoEncoderAV1.h`,
//! `VideoDecoderUVD.h`).

use crate::wide::WideName;

/// The name of a component, as `AMFFactory::CreateComponent` takes it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ComponentId(WideName);

impl ComponentId {
    /// `AMFVideoEncoderVCE_AVC`: the H.264 encoder.
    pub const ENCODER_H264: Self = Self(crate::wide_name!("AMFVideoEncoderVCE_AVC"));
    /// `AMFVideoEncoderVCE_SVC`: the H.264 scalable encoder.
    pub const ENCODER_H264_SVC: Self = Self(crate::wide_name!("AMFVideoEncoderVCE_SVC"));
    /// `AMFVideoEncoder_HEVC`: the HEVC encoder.
    pub const ENCODER_HEVC: Self = Self(crate::wide_name!("AMFVideoEncoderHW_HEVC"));
    /// `AMFVideoEncoder_AV1`: the AV1 encoder.
    pub const ENCODER_AV1: Self = Self(crate::wide_name!("AMFVideoEncoderHW_AV1"));

    /// `AMFVideoDecoderUVD_MPEG2`.
    pub const DECODER_MPEG2: Self = Self(crate::wide_name!("AMFVideoDecoderUVD_MPEG2"));
    /// `AMFVideoDecoderUVD_MPEG4`.
    pub const DECODER_MPEG4: Self = Self(crate::wide_name!("AMFVideoDecoderUVD_MPEG4"));
    /// `AMFVideoDecoderUVD_WMV3`.
    pub const DECODER_WMV3: Self = Self(crate::wide_name!("AMFVideoDecoderUVD_WMV3"));
    /// `AMFVideoDecoderUVD_VC1`.
    pub const DECODER_VC1: Self = Self(crate::wide_name!("AMFVideoDecoderUVD_VC1"));
    /// `AMFVideoDecoderUVD_H264_AVC`: the H.264 decoder.
    pub const DECODER_H264: Self = Self(crate::wide_name!("AMFVideoDecoderUVD_H264_AVC"));
    /// `AMFVideoDecoderUVD_H264_MVC`.
    pub const DECODER_H264_MVC: Self = Self(crate::wide_name!("AMFVideoDecoderUVD_H264_MVC"));
    /// `AMFVideoDecoderUVD_H264_SVC`.
    pub const DECODER_H264_SVC: Self = Self(crate::wide_name!("AMFVideoDecoderUVD_H264_SVC"));
    /// `AMFVideoDecoderUVD_MJPEG`.
    pub const DECODER_MJPEG: Self = Self(crate::wide_name!("AMFVideoDecoderUVD_MJPEG"));
    /// `AMFVideoDecoderHW_H265_HEVC`: the HEVC decoder, 8 and 10 bit.
    pub const DECODER_HEVC: Self = Self(crate::wide_name!("AMFVideoDecoderHW_H265_HEVC"));
    /// `AMFVideoDecoderHW_VP9`.
    pub const DECODER_VP9: Self = Self(crate::wide_name!("AMFVideoDecoderHW_VP9"));
    /// `AMFVideoDecoderHW_AV1`: the AV1 decoder.
    pub const DECODER_AV1: Self = Self(crate::wide_name!("AMFVideoDecoderHW_AV1"));

    /// A component this crate has no constant for. Build the name with
    /// [`wide_name!`](macro@crate::wide_name).
    #[must_use]
    pub const fn new(name: WideName) -> Self {
        Self(name)
    }

    /// The name of the component.
    #[must_use]
    pub const fn name(self) -> WideName {
        self.0
    }
}

impl core::fmt::Display for ComponentId {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str(self.0.as_str())
    }
}

/// A video codec AMF can encode and decode in hardware.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Codec {
    /// H.264 (AVC).
    H264,
    /// H.265 (HEVC).
    Hevc,
    /// AV1.
    Av1,
}

impl Codec {
    /// The three codecs.
    pub const ALL: [Self; 3] = [Self::H264, Self::Hevc, Self::Av1];

    /// The component that encodes this codec.
    #[must_use]
    pub const fn encoder(self) -> ComponentId {
        match self {
            Self::H264 => ComponentId::ENCODER_H264,
            Self::Hevc => ComponentId::ENCODER_HEVC,
            Self::Av1 => ComponentId::ENCODER_AV1,
        }
    }

    /// The component that decodes this codec.
    #[must_use]
    pub const fn decoder(self) -> ComponentId {
        match self {
            Self::H264 => ComponentId::DECODER_H264,
            Self::Hevc => ComponentId::DECODER_HEVC,
            Self::Av1 => ComponentId::DECODER_AV1,
        }
    }

    /// A short name for messages.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::H264 => "H.264",
            Self::Hevc => "HEVC",
            Self::Av1 => "AV1",
        }
    }
}

impl core::fmt::Display for Codec {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str(self.name())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn component_names_are_those_of_the_headers() {
        assert_eq!(Codec::H264.encoder().to_string(), "AMFVideoEncoderVCE_AVC");
        assert_eq!(Codec::Hevc.encoder().to_string(), "AMFVideoEncoderHW_HEVC");
        assert_eq!(Codec::Av1.encoder().to_string(), "AMFVideoEncoderHW_AV1");
        assert_eq!(
            Codec::H264.decoder().to_string(),
            "AMFVideoDecoderUVD_H264_AVC"
        );
        assert_eq!(
            Codec::Hevc.decoder().to_string(),
            "AMFVideoDecoderHW_H265_HEVC"
        );
        assert_eq!(Codec::Av1.decoder().to_string(), "AMFVideoDecoderHW_AV1");
    }
}
