//! H.264 and H.265 byte streams: start codes, NAL units, filler removal and
//! the conversions to and from length-prefixed NAL units.
//!
//! | Here | C++ | Used by |
//! |---|---|---|
//! | [`start_code_length`], [`is_filler_nal`], [`strip_filler_nal_units`] | The helpers of the same names in `encdec/src/mft/mft_encoder.cpp` | The Media Foundation encoder: some hardware transforms pad constant-bitrate output with filler |
//! | [`nal_units`] | The scanning loop of `find_nal_units` and `annexb_to_avcc` in `encdec/src/apple/VideoDecoderIOS.mm` | Everything below |
//! | [`parameter_sets`] | `find_nal_units` as `setup_h264` and `setup_h265` call it | The VideoToolbox decoder: a format description is made from the parameter sets of a keyframe |
//! | [`annexb_to_length_prefixed`] | `VideoDecoderIOS::annexb_to_avcc` | The VideoToolbox decoder: its samples are AVCC/HVCC |
//! | [`length_prefixed_to_annexb`], [`append_annexb_nal`] | The NAL loop and the parameter-set loop of `sample_to_wire` in `encdec/src/apple/video_encoder_macos.mm` | The VideoToolbox encoder: the wire carries Annex B |
//!
//! The C++ has no keyframe detection on the bitstream: every encoder
//! reports the frame type itself, and the wire carries it as a flag. So
//! there is none here.
//!
//! All functions take whatever bytes they are given: a truncated or
//! malformed stream yields fewer NAL units, never a panic.

use crate::codec::Codec;

/// The four-byte Annex B start code the encoders write.
pub const START_CODE: [u8; 4] = [0, 0, 0, 1];

/// The length of the length field in front of each NAL unit in AVCC and
/// HVCC samples as VideoToolbox is configured (`NALUnitHeaderLength`): 4
/// bytes, big-endian.
pub const NAL_LENGTH_FIELD_BYTES: usize = 4;

/// The length of the Annex B start code at `data[i]`: 3 for `00 00 01`, 4
/// for `00 00 00 01`, 0 when there is none (`start_code_length`).
#[must_use]
pub fn start_code_length(data: &[u8], i: usize) -> usize {
    match data.get(i..) {
        Some([0, 0, 1, ..]) => 3,
        Some([0, 0, 0, 1, ..]) => 4,
        _ => 0,
    }
}

/// The NAL unit type in the first byte of an H.264 NAL unit.
#[must_use]
pub const fn h264_nal_type(first_byte: u8) -> u8 {
    first_byte & 0x1f
}

/// The NAL unit type in the first byte of an H.265 NAL unit.
#[must_use]
pub const fn h265_nal_type(first_byte: u8) -> u8 {
    (first_byte >> 1) & 0x3f
}

/// H.264 NAL unit types this module names.
pub mod h264 {
    /// Supplemental enhancement information.
    pub const SEI: u8 = 6;
    /// Sequence parameter set.
    pub const SPS: u8 = 7;
    /// Picture parameter set.
    pub const PPS: u8 = 8;
    /// Access unit delimiter.
    pub const AUD: u8 = 9;
    /// Filler data.
    pub const FILLER: u8 = 12;
}

/// H.265 NAL unit types this module names.
pub mod h265 {
    /// Video parameter set.
    pub const VPS: u8 = 32;
    /// Sequence parameter set.
    pub const SPS: u8 = 33;
    /// Picture parameter set.
    pub const PPS: u8 = 34;
    /// Access unit delimiter.
    pub const AUD: u8 = 35;
    /// Filler data (`FD_NUT`).
    pub const FILLER: u8 = 38;
}

/// Whether a NAL unit whose first byte is `header` is filler data
/// (`is_filler_nal`). Always `false` for AV1, which has no NAL units.
#[must_use]
pub const fn is_filler_nal(codec: Codec, header: u8) -> bool {
    match codec {
        Codec::H264 => h264_nal_type(header) == h264::FILLER,
        Codec::H265 => h265_nal_type(header) == h265::FILLER,
        Codec::Av1 => false,
    }
}

/// Copies the Annex B access unit `data` without its filler NAL units into
/// `out` (`strip_filler_nal_units`).
///
/// Returns `false`, and leaves `out` untouched, when the unit has no
/// filler: the caller then sends `data` as it is. Returns `true` when
/// `out` was replaced by the filtered unit. Bytes in front of the first
/// start code (normally none) are kept.
///
/// There is no switch for filler in the Media Foundation encoder
/// interface, and some hardware transforms (AMD's H.264 and H.265
/// encoders) pad constant-bitrate output with filler NAL units up to the
/// exact target rate. Filler exists for HRD conformance on constant-rate
/// channels; on a link shared with voice it is overhead that keeps the
/// path saturated.
pub fn strip_filler_nal_units(codec: Codec, data: &[u8], out: &mut Vec<u8>) -> bool {
    if !matches!(codec, Codec::H264 | Codec::H265) {
        return false;
    }
    let len = data.len();
    let filler_at = |nal: usize| {
        data.get(nal)
            .is_some_and(|byte| is_filler_nal(codec, *byte))
    };

    // First pass: locate the first NAL unit and look for any filler.
    let mut has_filler = false;
    let mut first = len;
    let mut i = 0;
    while i < len {
        let start_code = start_code_length(data, i);
        if start_code == 0 {
            i += 1;
            continue;
        }
        if first == len {
            first = i;
        }
        if filler_at(i + start_code) {
            has_filler = true;
            break;
        }
        i += start_code;
    }
    if !has_filler {
        return false;
    }

    out.clear();
    out.reserve(len);
    out.extend_from_slice(&data[..first]);
    let mut nal_start = first;
    let mut keep = true;
    let mut i = first;
    // `i == len` stands for the start code that would follow the last NAL.
    while i <= len {
        let start_code = if i < len {
            start_code_length(data, i)
        } else {
            1
        };
        if start_code == 0 {
            i += 1;
            continue;
        }
        if i > nal_start && keep {
            out.extend_from_slice(&data[nal_start..i]);
        }
        if i == len {
            break;
        }
        nal_start = i;
        keep = !filler_at(i + start_code);
        i += start_code;
    }
    true
}

/// The NAL units of an Annex B stream, without their start codes. See
/// [`nal_units`].
#[derive(Clone, Debug)]
pub struct NalUnits<'a> {
    data: &'a [u8],
    position: usize,
}

/// Iterates over the NAL units of the Annex B stream `data`: for each
/// start code (`00 00 01` or `00 00 00 01`), the bytes after it up to the
/// next start code or the end.
///
/// This is the scan of `find_nal_units` and `annexb_to_avcc`, with their
/// behaviour at the edges: a NAL unit has at least one byte (the search
/// for the next start code begins one byte into the unit), a zero byte in
/// front of a four-byte start code stays with the unit before it, and a
/// start code with nothing after it yields nothing.
#[must_use]
pub const fn nal_units(data: &[u8]) -> NalUnits<'_> {
    NalUnits { data, position: 0 }
}

impl<'a> Iterator for NalUnits<'a> {
    type Item = &'a [u8];

    fn next(&mut self) -> Option<Self::Item> {
        let data = self.data;
        let len = data.len();
        let mut i = self.position;
        let start = loop {
            if i >= len {
                self.position = len;
                return None;
            }
            match start_code_length(data, i) {
                0 => i += 1,
                start_code => break i + start_code,
            }
        };
        if start >= len {
            self.position = len;
            return None;
        }
        let end = (start + 1..len)
            .find(|j| start_code_length(data, *j) != 0)
            .unwrap_or(len);
        self.position = end;
        Some(&data[start..end])
    }
}

/// The parameter sets of a keyframe, each without its start code.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ParameterSets<'a> {
    /// The video parameter set: H.265 only, `None` for H.264.
    pub vps: Option<&'a [u8]>,
    /// The sequence parameter set.
    pub sps: &'a [u8],
    /// The picture parameter set.
    pub pps: &'a [u8],
}

/// The first parameter set of each kind in the Annex B access unit `data`
/// (`find_nal_units` as `setup_h264` and `setup_h265` use it).
///
/// `None` when one that the codec needs is missing (SPS and PPS for H.264;
/// VPS, SPS and PPS for H.265): the access unit is not a keyframe a
/// decoder can start from. Always `None` for AV1.
///
/// The C++ compares the whole first byte of each NAL unit with one value
/// (`0x67` and `0x68` for H.264; `0x40`, `0x42` and `0x44` for H.265).
/// This compares the NAL unit type only, so it also finds an H.264
/// parameter set whose `nal_ref_idc` is not 3, which the C++ misses.
#[must_use]
pub fn parameter_sets(codec: Codec, data: &[u8]) -> Option<ParameterSets<'_>> {
    let first_of = |wanted: u8| {
        nal_units(data).find(|nal| match codec {
            Codec::H264 => h264_nal_type(nal[0]) == wanted,
            Codec::H265 => h265_nal_type(nal[0]) == wanted,
            Codec::Av1 => false,
        })
    };
    match codec {
        Codec::H264 => Some(ParameterSets {
            vps: None,
            sps: first_of(h264::SPS)?,
            pps: first_of(h264::PPS)?,
        }),
        Codec::H265 => Some(ParameterSets {
            vps: Some(first_of(h265::VPS)?),
            sps: first_of(h265::SPS)?,
            pps: first_of(h265::PPS)?,
        }),
        Codec::Av1 => None,
    }
}

/// Whether a NAL unit is left out of a length-prefixed sample: the
/// parameter sets, which live in the format description instead, and the
/// units a decoder does not need (the `is_param_nal` of `annexb_to_avcc`).
///
/// H.264: SPS, PPS, SEI and access unit delimiters. H.265: VPS, SPS, PPS
/// and access unit delimiters.
#[must_use]
pub const fn is_left_out_of_sample(codec: Codec, first_byte: u8) -> bool {
    match codec {
        Codec::H264 => {
            matches!(
                h264_nal_type(first_byte),
                h264::SPS | h264::PPS | h264::SEI | h264::AUD
            )
        }
        Codec::H265 => {
            matches!(
                h265_nal_type(first_byte),
                h265::VPS | h265::SPS | h265::PPS | h265::AUD
            )
        }
        Codec::Av1 => false,
    }
}

/// Appends the NAL units of the Annex B access unit `data` to `out` as
/// length-prefixed units (AVCC for H.264, HVCC for H.265): a four-byte
/// big-endian length, then the unit. Parameter sets and the other units of
/// [`is_left_out_of_sample`] are left out (`annexb_to_avcc`).
///
/// Appends nothing for AV1.
pub fn annexb_to_length_prefixed(codec: Codec, data: &[u8], out: &mut Vec<u8>) {
    if !matches!(codec, Codec::H264 | Codec::H265) {
        return;
    }
    for nal in nal_units(data) {
        if is_left_out_of_sample(codec, nal[0]) {
            continue;
        }
        // A slice of a frame is far shorter than 4 GiB; a unit that is not
        // cannot be expressed and is left out.
        let Ok(length) = u32::try_from(nal.len()) else {
            continue;
        };
        out.extend_from_slice(&length.to_be_bytes());
        out.extend_from_slice(nal);
    }
}

/// Appends one NAL unit to `out` in Annex B: the four-byte start code,
/// then the unit. `sample_to_wire` writes the parameter sets of a keyframe
/// this way, in front of the frame.
pub fn append_annexb_nal(out: &mut Vec<u8>, nal: &[u8]) {
    out.extend_from_slice(&START_CODE);
    out.extend_from_slice(nal);
}

/// Appends the NAL units of the length-prefixed sample `data` (four-byte
/// big-endian lengths) to `out` in Annex B (the NAL loop of
/// `sample_to_wire`).
///
/// Stops at the first unit that claims more bytes than are left: what was
/// converted up to there stays in `out`.
pub fn length_prefixed_to_annexb(data: &[u8], out: &mut Vec<u8>) {
    let mut rest = data;
    while let Some((length, after)) = rest.split_first_chunk::<NAL_LENGTH_FIELD_BYTES>() {
        let length = u32::from_be_bytes(*length) as usize;
        let Some((nal, after)) = after.split_at_checked(length) else {
            break;
        };
        append_annexb_nal(out, nal);
        rest = after;
    }
}
