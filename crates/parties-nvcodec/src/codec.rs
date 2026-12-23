//! The codecs both halves of the SDK are driven with, and the identifier
//! type the encoder names things by.

use core::fmt;

use crate::sys::{cuvid, nvenc};

/// A 128-bit identifier, laid out as the SDK passes it.
///
/// The encoder names codecs, profiles and presets by GUID. The ones the
/// header defines are constants of [`sys::nvenc`](crate::sys::nvenc); a
/// driver may report others, which is why they are shown as they are and
/// not mapped to an enum and dropped.
#[repr(C)]
#[derive(Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct Guid {
    /// The first eight hexadecimal digits.
    pub data1: u32,
    /// The next four.
    pub data2: u16,
    /// The next four.
    pub data3: u16,
    /// The last sixteen, as bytes.
    pub data4: [u8; 8],
}

impl Guid {
    /// A GUID from its four fields.
    #[must_use]
    pub const fn new(data1: u32, data2: u16, data3: u16, data4: [u8; 8]) -> Self {
        Self {
            data1,
            data2,
            data3,
            data4,
        }
    }
}

impl fmt::Display for Guid {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let d = &self.data4;
        write!(
            f,
            "{:08x}-{:04x}-{:04x}-{:02x}{:02x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
            self.data1, self.data2, self.data3, d[0], d[1], d[2], d[3], d[4], d[5], d[6], d[7]
        )
    }
}

impl fmt::Debug for Guid {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Guid({self})")
    }
}

/// A video codec the crate encodes and decodes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Codec {
    /// H.264 / AVC.
    H264,
    /// H.265 / HEVC.
    Hevc,
    /// AV1.
    Av1,
}

impl Codec {
    /// Every codec, in a fixed order.
    pub const ALL: [Codec; 3] = [Codec::H264, Codec::Hevc, Codec::Av1];

    /// The usual name of the codec.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Codec::H264 => "H.264",
            Codec::Hevc => "HEVC",
            Codec::Av1 => "AV1",
        }
    }

    /// The GUID the encoder knows the codec by.
    #[must_use]
    pub const fn encode_guid(self) -> Guid {
        match self {
            Codec::H264 => nvenc::NV_ENC_CODEC_H264_GUID,
            Codec::Hevc => nvenc::NV_ENC_CODEC_HEVC_GUID,
            Codec::Av1 => nvenc::NV_ENC_CODEC_AV1_GUID,
        }
    }

    /// The codec an encoder GUID names, if it is one of these three.
    #[must_use]
    pub fn from_encode_guid(guid: Guid) -> Option<Self> {
        Codec::ALL
            .into_iter()
            .find(|codec| codec.encode_guid() == guid)
    }

    /// The value the decoder knows the codec by.
    pub(crate) const fn cuvid(self) -> cuvid::cudaVideoCodec {
        match self {
            Codec::H264 => cuvid::cudaVideoCodec_H264,
            Codec::Hevc => cuvid::cudaVideoCodec_HEVC,
            Codec::Av1 => cuvid::cudaVideoCodec_AV1,
        }
    }
}

impl fmt::Display for Codec {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_guid_prints_in_the_usual_form() {
        assert_eq!(
            nvenc::NV_ENC_CODEC_H264_GUID.to_string(),
            "6bc82762-4e63-4ca4-aa85-1e50f321f6bf"
        );
        // Short fields are padded: this one starts with a zero digit.
        assert_eq!(
            nvenc::NV_ENC_H264_PROFILE_BASELINE_GUID.to_string(),
            "0727bcaa-78c4-4c83-8c2f-ef3dff267c6a"
        );
    }

    #[test]
    fn codecs_map_to_their_guids_and_back() {
        for codec in Codec::ALL {
            assert_eq!(Codec::from_encode_guid(codec.encode_guid()), Some(codec));
        }
        assert_eq!(Codec::from_encode_guid(nvenc::NV_ENC_PRESET_P4_GUID), None);
        assert_eq!(size_of::<Guid>(), 16);
    }
}
