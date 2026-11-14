//! AV1 bitstreams: finding an OBU in a temporal unit and building the
//! `av1C` configuration record from the sequence header.
//!
//! Port of `find_obu` and of the bitstream half of
//! `VideoDecoderIOS::setup_av1` in `encdec/src/apple/VideoDecoderIOS.mm`:
//! VideoToolbox needs an `av1C` record to make an AV1 format description,
//! and the record is built from the sequence header OBU that every
//! keyframe carries.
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

/// The `seq_profile` of a sequence header OBU as [`find_obu`] returns it:
/// the top three bits of the first payload byte. 0 when the OBU ends
/// before its payload.
#[must_use]
pub fn sequence_profile(sequence_header_obu: &[u8]) -> u8 {
    let Some((&first, mut rest)) = sequence_header_obu.split_first() else {
        return 0;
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
    rest.first().map_or(0, |byte| (byte >> 5) & 0x07)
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
