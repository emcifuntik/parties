//! What the GPU behind a session can encode.

use core::fmt;

use super::{BufferFormat, Session};
use crate::Guid;
use crate::codec::Codec;
use crate::error::Result;
use crate::sys::nvenc as sys;

/// The most entries a list query (codecs, profiles, input formats) is read
/// for. The header defines far fewer of each; the bound keeps a driver that
/// answers nonsense from sizing an allocation.
const MAX_LIST_ENTRIES: u32 = 256;

/// An encoding profile, as the driver names it.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct Profile(pub Guid);

impl Profile {
    /// The name of the profile, for the ones the header defines.
    #[must_use]
    pub fn name(self) -> Option<&'static str> {
        const NAMES: [(Guid, &str); 14] = [
            (sys::NV_ENC_CODEC_PROFILE_AUTOSELECT_GUID, "auto"),
            (sys::NV_ENC_H264_PROFILE_BASELINE_GUID, "H.264 Baseline"),
            (sys::NV_ENC_H264_PROFILE_MAIN_GUID, "H.264 Main"),
            (sys::NV_ENC_H264_PROFILE_HIGH_GUID, "H.264 High"),
            (sys::NV_ENC_H264_PROFILE_HIGH_10_GUID, "H.264 High 10"),
            (sys::NV_ENC_H264_PROFILE_HIGH_422_GUID, "H.264 High 4:2:2"),
            (sys::NV_ENC_H264_PROFILE_HIGH_444_GUID, "H.264 High 4:4:4"),
            (sys::NV_ENC_H264_PROFILE_STEREO_GUID, "H.264 Stereo High"),
            (
                sys::NV_ENC_H264_PROFILE_PROGRESSIVE_HIGH_GUID,
                "H.264 Progressive High",
            ),
            (
                sys::NV_ENC_H264_PROFILE_CONSTRAINED_HIGH_GUID,
                "H.264 Constrained High",
            ),
            (sys::NV_ENC_HEVC_PROFILE_MAIN_GUID, "HEVC Main"),
            (sys::NV_ENC_HEVC_PROFILE_MAIN10_GUID, "HEVC Main 10"),
            (sys::NV_ENC_HEVC_PROFILE_FREXT_GUID, "HEVC Range Extensions"),
            (sys::NV_ENC_AV1_PROFILE_MAIN_GUID, "AV1 Main"),
        ];
        NAMES
            .iter()
            .find(|(guid, _)| *guid == self.0)
            .map(|(_, name)| *name)
    }
}

impl fmt::Display for Profile {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.name() {
            Some(name) => f.write_str(name),
            None => write!(f, "{}", self.0),
        }
    }
}

impl fmt::Debug for Profile {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Profile({self})")
    }
}

/// What the GPU encodes for one codec.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EncodeCapabilities {
    /// The codec.
    pub codec: Codec,
    /// The profiles the encoder produces.
    pub profiles: Vec<Profile>,
    /// The input formats the encoder takes.
    pub input_formats: Vec<BufferFormat>,
    /// The smallest coded width.
    pub min_width: u32,
    /// The smallest coded height.
    pub min_height: u32,
    /// The largest coded width.
    pub max_width: u32,
    /// The largest coded height.
    pub max_height: u32,
    /// The largest picture, in macroblocks of 16 x 16 pixels.
    pub max_macroblocks_per_frame: u32,
    /// The highest throughput, in macroblocks a second.
    pub max_macroblocks_per_second: u32,
    /// The most consecutive B-frames.
    pub max_b_frames: u32,
    /// Whether 10-bit encoding is available.
    pub ten_bit: bool,
    /// Whether 4:4:4 encoding is available.
    pub yuv444: bool,
    /// Whether 4:2:2 encoding is available.
    pub yuv422: bool,
    /// Whether lossless encoding is available.
    pub lossless: bool,
    /// Whether intra refresh is available.
    pub intra_refresh: bool,
    /// Whether the bitrate can change without a new session.
    pub dynamic_bitrate: bool,
    /// Whether the resolution can change without a new session.
    pub dynamic_resolution: bool,
    /// Whether the size of the rate control buffer can be set.
    pub custom_vbv_buffer: bool,
    /// Whether lookahead is available.
    pub lookahead: bool,
    /// How many encoder engines the GPU has.
    pub encoder_engines: u32,
}

impl Session {
    /// The GUID of every codec the GPU encodes, including ones this crate
    /// has no name for.
    pub fn codec_guids(&self) -> Result<Vec<Guid>> {
        let session = self.shared.lock()?;
        let mut count = 0u32;
        // SAFETY: the session is live and locked; `count` is a valid
        // out-pointer.
        let status = unsafe { (session.fns().get_encode_guid_count)(session.raw(), &mut count) };
        session.check("NvEncGetEncodeGUIDCount", status)?;
        let capacity = count.min(MAX_LIST_ENTRIES);
        let mut guids = vec![Guid::default(); capacity as usize];
        let mut written = 0u32;
        // SAFETY: `guids` has room for `capacity` entries, which is the size
        // passed; `written` is a valid out-pointer.
        let status = unsafe {
            (session.fns().get_encode_guids)(
                session.raw(),
                guids.as_mut_ptr(),
                capacity,
                &mut written,
            )
        };
        session.check("NvEncGetEncodeGUIDs", status)?;
        guids.truncate(written.min(capacity) as usize);
        Ok(guids)
    }

    /// The codecs the GPU encodes, of the three this crate drives.
    pub fn codecs(&self) -> Result<Vec<Codec>> {
        Ok(self
            .codec_guids()?
            .into_iter()
            .filter_map(Codec::from_encode_guid)
            .collect())
    }

    /// The profiles the GPU encodes `codec` in.
    pub fn profiles(&self, codec: Codec) -> Result<Vec<Profile>> {
        let session = self.shared.lock()?;
        let guid = codec.encode_guid();
        let mut count = 0u32;
        // SAFETY: the session is live and locked; `count` is a valid
        // out-pointer.
        let status = unsafe {
            (session.fns().get_encode_profile_guid_count)(session.raw(), guid, &mut count)
        };
        session.check("NvEncGetEncodeProfileGUIDCount", status)?;
        let capacity = count.min(MAX_LIST_ENTRIES);
        let mut guids = vec![Guid::default(); capacity as usize];
        let mut written = 0u32;
        // SAFETY: `guids` has room for `capacity` entries, which is the size
        // passed; `written` is a valid out-pointer.
        let status = unsafe {
            (session.fns().get_encode_profile_guids)(
                session.raw(),
                guid,
                guids.as_mut_ptr(),
                capacity,
                &mut written,
            )
        };
        session.check("NvEncGetEncodeProfileGUIDs", status)?;
        guids.truncate(written.min(capacity) as usize);
        Ok(guids.into_iter().map(Profile).collect())
    }

    /// The input formats the encoder takes for `codec`, of the ones the
    /// header defines.
    pub fn input_formats(&self, codec: Codec) -> Result<Vec<BufferFormat>> {
        let session = self.shared.lock()?;
        let guid = codec.encode_guid();
        let mut count = 0u32;
        // SAFETY: the session is live and locked; `count` is a valid
        // out-pointer.
        let status =
            unsafe { (session.fns().get_input_format_count)(session.raw(), guid, &mut count) };
        session.check("NvEncGetInputFormatCount", status)?;
        let capacity = count.min(MAX_LIST_ENTRIES);
        let mut formats = vec![sys::NV_ENC_BUFFER_FORMAT_UNDEFINED; capacity as usize];
        let mut written = 0u32;
        // SAFETY: `formats` has room for `capacity` entries, which is the
        // size passed; `written` is a valid out-pointer.
        let status = unsafe {
            (session.fns().get_input_formats)(
                session.raw(),
                guid,
                formats.as_mut_ptr(),
                capacity,
                &mut written,
            )
        };
        session.check("NvEncGetInputFormats", status)?;
        formats.truncate(written.min(capacity) as usize);
        Ok(formats
            .into_iter()
            .filter_map(BufferFormat::from_raw)
            .collect())
    }

    /// One capability of the encoder for `codec`, by its SDK constant
    /// (`sys::nvenc::NV_ENC_CAPS_*`), as the driver answers it.
    pub fn capability(&self, codec: Codec, capability: sys::NV_ENC_CAPS) -> Result<i32> {
        let session = self.shared.lock()?;
        let mut param = sys::NV_ENC_CAPS_PARAM {
            version: sys::NVCODEC_NV_ENC_CAPS_PARAM_VER,
            capsToQuery: capability,
            ..Default::default()
        };
        let mut value = 0i32;
        // SAFETY: the session is live and locked; `param` is initialised
        // for its version and `value` is a valid out-pointer.
        let status = unsafe {
            (session.fns().get_encode_caps)(
                session.raw(),
                codec.encode_guid(),
                &mut param,
                &mut value,
            )
        };
        session.check("NvEncGetEncodeCaps", status)?;
        Ok(value)
    }

    /// What the GPU encodes for `codec`.
    ///
    /// # Errors
    ///
    /// The driver's error when the GPU does not encode the codec at all;
    /// ask [`Session::codecs`] first.
    pub fn capabilities(&self, codec: Codec) -> Result<EncodeCapabilities> {
        let number = |capability| -> Result<u32> {
            Ok(u32::try_from(self.capability(codec, capability)?).unwrap_or(0))
        };
        let flag = |capability| -> Result<bool> { Ok(self.capability(codec, capability)? != 0) };
        Ok(EncodeCapabilities {
            codec,
            profiles: self.profiles(codec)?,
            input_formats: self.input_formats(codec)?,
            min_width: number(sys::NV_ENC_CAPS_WIDTH_MIN)?,
            min_height: number(sys::NV_ENC_CAPS_HEIGHT_MIN)?,
            max_width: number(sys::NV_ENC_CAPS_WIDTH_MAX)?,
            max_height: number(sys::NV_ENC_CAPS_HEIGHT_MAX)?,
            max_macroblocks_per_frame: number(sys::NV_ENC_CAPS_MB_NUM_MAX)?,
            max_macroblocks_per_second: number(sys::NV_ENC_CAPS_MB_PER_SEC_MAX)?,
            max_b_frames: number(sys::NV_ENC_CAPS_NUM_MAX_BFRAMES)?,
            ten_bit: flag(sys::NV_ENC_CAPS_SUPPORT_10BIT_ENCODE)?,
            yuv444: flag(sys::NV_ENC_CAPS_SUPPORT_YUV444_ENCODE)?,
            yuv422: flag(sys::NV_ENC_CAPS_SUPPORT_YUV422_ENCODE)?,
            lossless: flag(sys::NV_ENC_CAPS_SUPPORT_LOSSLESS_ENCODE)?,
            intra_refresh: flag(sys::NV_ENC_CAPS_SUPPORT_INTRA_REFRESH)?,
            dynamic_bitrate: flag(sys::NV_ENC_CAPS_SUPPORT_DYN_BITRATE_CHANGE)?,
            dynamic_resolution: flag(sys::NV_ENC_CAPS_SUPPORT_DYN_RES_CHANGE)?,
            custom_vbv_buffer: flag(sys::NV_ENC_CAPS_SUPPORT_CUSTOM_VBV_BUF_SIZE)?,
            lookahead: flag(sys::NV_ENC_CAPS_SUPPORT_LOOKAHEAD)?,
            encoder_engines: number(sys::NV_ENC_CAPS_NUM_ENCODER_ENGINES)?,
        })
    }

    /// What the GPU encodes, for each of the codecs it has.
    pub fn all_capabilities(&self) -> Result<Vec<EncodeCapabilities>> {
        self.codecs()?
            .into_iter()
            .map(|codec| self.capabilities(codec))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn profiles_have_names_and_unknown_ones_show_their_guid() {
        assert_eq!(
            Profile(sys::NV_ENC_HEVC_PROFILE_MAIN10_GUID).to_string(),
            "HEVC Main 10"
        );
        assert_eq!(
            Profile(sys::NV_ENC_AV1_PROFILE_MAIN_GUID).name(),
            Some("AV1 Main")
        );
        let unknown = Profile(Guid::new(1, 2, 3, [4; 8]));
        assert_eq!(unknown.name(), None);
        assert_eq!(unknown.to_string(), "00000001-0002-0003-0404-040404040404");
    }
}
