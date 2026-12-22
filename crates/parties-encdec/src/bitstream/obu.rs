//! AV1 bitstreams: finding an OBU in a temporal unit and building the
//! `av1C` configuration record from the sequence header.
//!
//! Port of `find_obu` and of the bitstream half of
//! `VideoDecoderIOS::setup_av1` in `encdec/src/apple/VideoDecoderIOS.mm`:
//! VideoToolbox needs an `av1C` record to make an AV1 format description,
//! and the record is built from the sequence header OBU that every
//! keyframe carries. [`sequence_size`] is new: the C++ describes the stream
//! by the size its sender announced.
//!
//! All functions take whatever bytes they are given: a truncated or
//! malformed stream yields `None`, never a panic.

/// OBU types (`obu_type`, AV1 specification section 6.2.2) this module
/// names.
pub mod obu_type {
    /// Sequence header.
    pub const SEQUENCE_HEADER: u8 = 1;
    /// Temporal delimiter.
    pub const TEMPORAL_DELIMITER: u8 = 2;
    /// Frame header.
    pub const FRAME_HEADER: u8 = 3;
    /// Tile group.
    pub const TILE_GROUP: u8 = 4;
    /// Metadata.
    pub const METADATA: u8 = 5;
    /// Frame: a frame header and a tile group in one OBU.
    pub const FRAME: u8 = 6;
    /// Padding.
    pub const PADDING: u8 = 15;
}

/// How many bytes of a LEB128 size field are read: 8, as the C++ does and
/// as the specification allows at most.
pub const MAX_LEB128_BYTES: usize = 8;

/// The length of the fixed part of an `av1C` record, in front of the
/// configuration OBUs.
pub const AV1C_HEADER_BYTES: usize = 4;

/// The fields of an OBU header byte.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct ObuHeader {
    forbidden: bool,
    obu_type: u8,
    has_extension: bool,
    has_size: bool,
}

impl ObuHeader {
    const fn parse(byte: u8) -> Self {
        Self {
            forbidden: byte >> 7 != 0,
            obu_type: (byte >> 3) & 0x0f,
            has_extension: (byte >> 2) & 1 != 0,
            has_size: (byte >> 1) & 1 != 0,
        }
    }
}

/// The first OBU of type `target_type` in `data`: its header, its
/// extension byte and size field when it has them, and its payload
/// (`find_obu`).
///
/// The scan is the C++ one:
///
/// - A header byte with the forbidden bit set is skipped, and the scan
///   resumes at the next byte.
/// - An OBU without a size field extends to the end of `data`.
/// - A size field is read for at most [`MAX_LEB128_BYTES`] bytes.
/// - When the OBU that is found claims more bytes than are left, what is
///   left is returned.
/// - The scan stops, with `None`, at an OBU of another type that claims
///   more bytes than are left.
#[must_use]
pub fn find_obu(data: &[u8], target_type: u8) -> Option<&[u8]> {
    let len = data.len();
    let mut i = 0;
    while i < len {
        let obu_start = i;
        let header = ObuHeader::parse(data[i]);
        i += 1;
        if header.forbidden {
            continue;
        }
        if header.has_extension {
            if i >= len {
                break;
            }
            i += 1;
        }
        let payload_size = if header.has_size {
            let (size, consumed) = read_leb128(&data[i..]);
            i += consumed;
            size
        } else {
            (len - i) as u64
        };
        // Everything left, when the claimed size does not fit what is left
        // (or does not fit `usize` at all).
        let available = len - i;
        let payload = usize::try_from(payload_size)
            .ok()
            .filter(|size| *size <= available);
        if header.obu_type == target_type {
            let end = i + payload.unwrap_or(available);
            return Some(&data[obu_start..end]);
        }
        i += payload?;
    }
    None
}

/// Reads a LEB128 number from the start of `data`: the value and how many
/// bytes it took. Reads at most [`MAX_LEB128_BYTES`] bytes and stops at
/// the end of `data`, as the loop in `find_obu` does.
fn read_leb128(data: &[u8]) -> (u64, usize) {
    let mut value = 0_u64;
    let mut consumed = 0;
    for (index, byte) in data.iter().take(MAX_LEB128_BYTES).enumerate() {
        consumed = index + 1;
        value |= u64::from(byte & 0x7f) << (index * 7);
        if byte & 0x80 == 0 {
            break;
        }
    }
    (value, consumed)
}

/// The payload of the OBU `obu` as [`find_obu`] returns it: without its
/// header, extension byte and size field. Empty when it ends before.
fn payload_of(obu: &[u8]) -> &[u8] {
    let Some((&first, mut rest)) = obu.split_first() else {
        return &[];
    };
    let header = ObuHeader::parse(first);
    if header.has_extension {
        rest = rest.get(1..).unwrap_or_default();
    }
    if header.has_size {
        // Skip the size field: the bytes with the continuation bit, then
        // the one without.
        let continued = rest.iter().take_while(|byte| *byte & 0x80 != 0).count();
        rest = rest.get(continued + 1..).unwrap_or_default();
    }
    rest
}

/// The `seq_profile` of a sequence header OBU as [`find_obu`] returns it:
/// the top three bits of the first payload byte. 0 when the OBU ends
/// before its payload.
#[must_use]
pub fn sequence_profile(sequence_header_obu: &[u8]) -> u8 {
    payload_of(sequence_header_obu)
        .first()
        .map_or(0, |byte| (byte >> 5) & 0x07)
}

/// Reads bits, the highest of each byte first (`f(n)` of the AV1
/// specification).
struct Bits<'a> {
    data: &'a [u8],
    at: usize,
}

impl Bits<'_> {
    /// The next `count` bits, at most 32 of them; `None` past the end.
    fn take(&mut self, count: usize) -> Option<u32> {
        let mut value = 0_u32;
        for _ in 0..count {
            let byte = self.data.get(self.at / 8)?;
            value = (value << 1) | u32::from((byte >> (7 - self.at % 8)) & 1);
            self.at += 1;
        }
        Some(value)
    }

    fn flag(&mut self) -> Option<bool> {
        self.take(1).map(|bit| bit != 0)
    }

    /// Skips a number of variable length (`uvlc()`).
    fn skip_uvlc(&mut self) -> Option<()> {
        let mut zeros = 0;
        while !self.flag()? {
            zeros += 1;
        }
        if zeros < 32 {
            self.take(zeros)?;
        }
        Some(())
    }
}

/// The largest picture of the stream, in pixels, as its sequence header OBU
/// `sequence_header_obu` says (`max_frame_width_minus_1` and
/// `max_frame_height_minus_1`, AV1 specification section 5.5.1). The
/// encoders of Parties make every picture of a sequence that large.
///
/// `None` when the header ends before it says so.
#[must_use]
pub fn sequence_size(sequence_header_obu: &[u8]) -> Option<(u32, u32)> {
    let mut bits = Bits {
        data: payload_of(sequence_header_obu),
        at: 0,
    };
    // seq_profile, still_picture
    bits.take(3 + 1)?;
    let reduced = bits.flag()?;
    if reduced {
        // seq_level_idx[0]
        bits.take(5)?;
    } else {
        // The length of the delays of the decoder model, when there is one.
        let mut delay_bits = None;
        // timing_info_present_flag
        if bits.flag()? {
            // num_units_in_display_tick, time_scale
            bits.take(32)?;
            bits.take(32)?;
            // equal_picture_interval
            if bits.flag()? {
                bits.skip_uvlc()?;
            }
            // decoder_model_info_present_flag
            if bits.flag()? {
                delay_bits = Some(bits.take(5)? as usize + 1);
                // num_units_in_decoding_tick, the lengths of two times
                bits.take(32)?;
                bits.take(5 + 5)?;
            }
        }
        let initial_display_delay = bits.flag()?;
        let operating_points = bits.take(5)? + 1;
        for _ in 0..operating_points {
            // operating_point_idc
            bits.take(12)?;
            // seq_level_idx, and the tier the higher levels have
            if bits.take(5)? > 7 {
                bits.take(1)?;
            }
            if let Some(length) = delay_bits
                && bits.flag()?
            {
                // decoder_buffer_delay, encoder_buffer_delay,
                // low_delay_mode_flag
                bits.take(length)?;
                bits.take(length)?;
                bits.take(1)?;
            }
            if initial_display_delay && bits.flag()? {
                bits.take(4)?;
            }
        }
    }
    let width_bits = bits.take(4)? as usize + 1;
    let height_bits = bits.take(4)? as usize + 1;
    let width = bits.take(width_bits)? + 1;
    let height = bits.take(height_bits)? + 1;
    Some((width, height))
}

/// The `av1C` record (AV1CodecConfigurationRecord) for the sequence header
/// OBU `sequence_header_obu`: the four fixed bytes, then the OBU itself as
/// the configuration OBUs.
///
/// The fixed bytes are the ones the C++ writes:
///
/// | Byte | Value | Meaning |
/// |---|---|---|
/// | 0 | `0x81` | marker 1, version 1 |
/// | 1 | `seq_profile << 5 \| 0x1f` | the profile of the stream; level 31 ("maximum") so that VideoToolbox does not refuse a session for a high-resolution stream |
/// | 2 | `0x0c` | 4:2:0 chroma subsampling |
/// | 3 | `0x00` | no initial presentation delay |
#[must_use]
pub fn av1_configuration_record(sequence_header_obu: &[u8]) -> Vec<u8> {
    let profile = sequence_profile(sequence_header_obu);
    let mut record = Vec::with_capacity(AV1C_HEADER_BYTES + sequence_header_obu.len());
    record.extend_from_slice(&[0x81, (profile << 5) | 0x1f, 0x0c, 0x00]);
    record.extend_from_slice(sequence_header_obu);
    record
}

/// The `av1C` record for the keyframe `access_unit`, from its sequence
/// header OBU. `None` when the access unit has no sequence header: it is
/// not a keyframe a decoder can start from ("AV1 keyframe missing Sequence
/// Header OBU" in C++).
#[must_use]
pub fn av1_configuration_record_of(access_unit: &[u8]) -> Option<Vec<u8>> {
    find_obu(access_unit, obu_type::SEQUENCE_HEADER)
        .filter(|obu| !obu.is_empty())
        .map(av1_configuration_record)
}
