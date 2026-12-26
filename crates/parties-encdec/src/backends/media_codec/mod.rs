//! Android's MediaCodec: decoding of H.264, H.265 and AV1 with the decoders
//! of the phone.
//!
//! # What is here
//!
//! - `decoder` (Android): `MediaCodecDecoder` and its factory. Its pictures
//!   stay in the hardware buffers the codec wrote them in when the window
//!   draws them there ([`DecoderConfig::card`]), and are copied into memory
//!   otherwise.
//! - `codec` (Android): one codec of the system that runs, and what it tells
//!   from its own thread.
//! - `image_reader` (Android): the hardware buffers a codec renders into.
//! - [`image_rules`]: how many of them are out, and where the picture is in
//!   one.
//! - [`flight`]: how long a call waits for a picture, and which picture
//!   belongs to which access unit.
//! - [`picture_layout`]: where the samples of a picture are in the buffer of
//!   a codec.
//! - [`HardwareDecoder`] and [`color_format_to_ask_for`]: which decoder is
//!   made, and what it is asked for.
//!
//! Which decoders of a phone are hardware is known to Java alone
//! (`MediaCodecInfo.isHardwareAccelerated`), so the application asks there
//! and hands the list to the factory: this crate has no way to Java, and no
//! rule about the names of decoders.

#[cfg(target_os = "android")]
mod codec;
#[cfg(target_os = "android")]
mod decoder;
pub mod flight;
#[cfg(target_os = "android")]
mod image_reader;
pub mod image_rules;
pub mod picture_layout;

#[cfg(target_os = "android")]
pub use self::decoder::{MediaCodecDecoder, MediaCodecDecoderFactory};
#[cfg(target_os = "android")]
pub use self::image_reader::DecodedImage;
use self::picture_layout::color;
use crate::bitstream::annexb::{append_annexb_nal, parameter_sets};
use crate::bitstream::obu::{find_obu, obu_type, sequence_size};
use crate::codec::Codec;
use crate::config::DecoderConfig;
use crate::limits::MAX_ENCODED_FRAME_BYTES;

/// A decoder the phone has in hardware, as `MediaCodecList` describes it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HardwareDecoder {
    /// What it decodes.
    pub codec: Codec,
    /// The name it is made by.
    pub name: String,
    /// The layouts it gives pictures in, by the numbers `COLOR_*` of
    /// `MediaCodecInfo.CodecCapabilities`.
    pub color_formats: Vec<i32>,
    /// Whether it has the feature `low-latency`: it can be told to hold back
    /// no more pictures than the stream needs.
    pub low_latency: bool,
}

/// The first decoder of each codec in `decoders`, so at most one for each of
/// [`Codec::ALL`]. The system lists them best first. One whose name cannot
/// be handed to the system is none.
#[must_use]
pub fn first_of_each_codec(decoders: Vec<HardwareDecoder>) -> Vec<HardwareDecoder> {
    let mut first: Vec<HardwareDecoder> = Vec::with_capacity(Codec::ALL.len());
    for decoder in decoders {
        let named = !decoder.name.is_empty() && !decoder.name.contains('\0');
        if named && !first.iter().any(|kept| kept.codec == decoder.codec) {
            first.push(decoder);
        }
    }
    first
}

/// The layout to ask a decoder for that lists `offered`: NV12, which is
/// copied as it is, or I420. One that lists neither is asked for any 4:2:0
/// layout of 8 bits, and may say with its pictures which one it chose. The
/// decoders of the emulator (Android 16) do not say it: their pictures are in
/// the flexible layout, which is not read.
#[must_use]
pub fn color_format_to_ask_for(offered: &[i32]) -> i32 {
    [color::SEMI_PLANAR, color::PLANAR]
        .into_iter()
        .find(|wanted| offered.contains(wanted))
        .unwrap_or(color::FLEXIBLE)
}

/// The least room asked for an access unit, in bytes.
const SMALLEST_LARGEST_UNIT: usize = 1 << 20;

/// The largest access unit a decoder for pictures of this size is to take
/// (`max-input-size`), in bytes: half of what the samples of a picture take,
/// so that a keyframe of a stream with a high bitrate fits, and within what
/// this crate decodes at all. Without it a decoder has room for what its
/// maker found enough.
#[must_use]
pub fn largest_unit(width: u32, height: u32) -> i32 {
    let half_a_picture = u64::from(width) * u64::from(height) / 4 * 3;
    let bytes = usize::try_from(half_a_picture)
        .unwrap_or(usize::MAX)
        .clamp(SMALLEST_LARGEST_UNIT, MAX_ENCODED_FRAME_BYTES);
    i32::try_from(bytes).unwrap_or(i32::MAX)
}

/// The size to make a decoder for, for the stream `header` describes
/// ([`stream_header`]): what an AV1 stream says itself, or `announced`.
/// `None` when AV1 pictures are larger than this crate has them: the header
/// comes from a peer, and may say 65536 x 65536.
#[must_use]
pub fn stream_size(codec: Codec, header: &[u8], announced: (u32, u32)) -> Option<(u32, u32)> {
    let said = (codec == Codec::Av1)
        .then(|| sequence_size(header))
        .flatten();
    let Some((width, height)) = said else {
        return Some(announced);
    };
    let config = DecoderConfig {
        width,
        height,
        ..DecoderConfig::new(codec)
    };
    config.validate().is_ok().then_some((width, height))
}

/// The name Android has for `codec` (`MediaFormat.MIMETYPE_VIDEO_*`).
#[must_use]
pub const fn mime_type(codec: Codec) -> &'static str {
    match codec {
        Codec::H264 => "video/avc",
        Codec::H265 => "video/hevc",
        Codec::Av1 => "video/av01",
    }
}

/// What describes the stream in the keyframe `data`: the parameter sets of
/// H.264 and H.265, the sequence header of AV1. A keyframe with other ones
/// begins another stream. `None` when the unit has none, so that no decoder
/// can start with it.
#[must_use]
pub fn stream_header(codec: Codec, data: &[u8]) -> Option<Vec<u8>> {
    if codec == Codec::Av1 {
        return find_obu(data, obu_type::SEQUENCE_HEADER)
            .filter(|header| !header.is_empty())
            .map(<[u8]>::to_vec);
    }
    let sets = parameter_sets(codec, data)?;
    let mut header = Vec::new();
    for set in sets.vps.into_iter().chain([sets.sps, sets.pps]) {
        append_annexb_nal(&mut header, set);
    }
    Some(header)
}
