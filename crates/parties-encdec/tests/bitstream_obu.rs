//! The AV1 bitstream helpers.
//!
//! In C++ these are `find_obu` and the start of
//! `VideoDecoderIOS::setup_av1`, file-local and without tests. These tests
//! are written from their behaviour, on OBUs made here by hand.

use parties_encdec::bitstream::obu::{
    AV1C_HEADER_BYTES, av1_configuration_record, av1_configuration_record_of, find_obu, obu_type,
    sequence_profile, sequence_size,
};

/// An OBU header byte.
const fn header(obu_type: u8, extension: bool, has_size: bool) -> u8 {
    obu_type << 3 | (extension as u8) << 2 | (has_size as u8) << 1
}

/// An OBU with a one-byte size field.
fn obu(obu_type: u8, payload: &[u8]) -> Vec<u8> {
    assert!(payload.len() < 128, "one size byte");
    let mut out = vec![header(obu_type, false, true), payload.len() as u8];
    out.extend_from_slice(payload);
    out
}

/// A keyframe as an encoder writes it: temporal delimiter, sequence
/// header, frame.
fn keyframe(sequence_payload: &[u8]) -> Vec<u8> {
    let mut out = obu(obu_type::TEMPORAL_DELIMITER, &[]);
    out.extend(obu(obu_type::SEQUENCE_HEADER, sequence_payload));
    out.extend(obu(obu_type::FRAME, &[0x10, 0x20, 0x30, 0x40]));
    out
}

#[test]
fn find_obu_finds_each_obu_of_a_keyframe() {
    let sequence_payload = [0x00, 0x00, 0x00, 0x24, 0xf8];
    let unit = keyframe(&sequence_payload);

    assert_eq!(
        find_obu(&unit, obu_type::TEMPORAL_DELIMITER),
        Some(&[0x12, 0x00][..])
    );
    let sequence = find_obu(&unit, obu_type::SEQUENCE_HEADER).expect("a keyframe has one");
    assert_eq!(sequence, obu(obu_type::SEQUENCE_HEADER, &sequence_payload));
    assert_eq!(
        find_obu(&unit, obu_type::FRAME),
        Some(&obu(obu_type::FRAME, &[0x10, 0x20, 0x30, 0x40])[..])
    );
    assert_eq!(find_obu(&unit, obu_type::METADATA), None);
    assert_eq!(find_obu(&unit, obu_type::PADDING), None);
}

#[test]
fn find_obu_returns_the_first_of_a_type() {
    let mut unit = obu(obu_type::FRAME, &[1]);
    unit.extend(obu(obu_type::FRAME, &[2]));
    assert_eq!(
        find_obu(&unit, obu_type::FRAME),
        Some(&obu(obu_type::FRAME, &[1])[..])
    );
}

#[test]
fn find_obu_on_empty_or_foreign_input() {
    assert_eq!(find_obu(&[], obu_type::SEQUENCE_HEADER), None);
    // A delta frame has no sequence header.
    let mut delta = obu(obu_type::TEMPORAL_DELIMITER, &[]);
    delta.extend(obu(obu_type::FRAME, &[9, 9]));
    assert_eq!(find_obu(&delta, obu_type::SEQUENCE_HEADER), None);
}

#[test]
fn find_obu_includes_the_extension_byte() {
    // Temporal delimiter, then a frame with an extension byte.
    let mut unit = obu(obu_type::TEMPORAL_DELIMITER, &[]);
    unit.extend([header(obu_type::FRAME, true, true), 0x08, 2, 0xaa, 0xbb]);
    assert_eq!(
        find_obu(&unit, obu_type::FRAME),
        Some(&[header(obu_type::FRAME, true, true), 0x08, 2, 0xaa, 0xbb][..])
    );
    // An extension flag on the last byte: nothing follows, nothing found.
    assert_eq!(
        find_obu(&[header(obu_type::FRAME, true, true)], obu_type::FRAME),
        None
    );
}

#[test]
fn find_obu_without_a_size_field_extends_to_the_end() {
    let mut unit = obu(obu_type::TEMPORAL_DELIMITER, &[]);
    unit.extend([header(obu_type::FRAME, false, false), 1, 2, 3, 4, 5]);
    assert_eq!(
        find_obu(&unit, obu_type::FRAME),
        Some(&[header(obu_type::FRAME, false, false), 1, 2, 3, 4, 5][..])
    );
    // An OBU without a size field hides whatever follows it.
    let mut unit = vec![header(obu_type::FRAME, false, false), 1, 2];
    unit.extend(obu(obu_type::SEQUENCE_HEADER, &[7]));
    assert_eq!(find_obu(&unit, obu_type::SEQUENCE_HEADER), None);
}

#[test]
fn find_obu_reads_multi_byte_sizes() {
    // 200 = 0xc8 0x01 in LEB128.
    let payload = vec![0x5a; 200];
    let mut unit = vec![header(obu_type::SEQUENCE_HEADER, false, true), 0xc8, 0x01];
    unit.extend_from_slice(&payload);
    unit.extend(obu(obu_type::FRAME, &[1, 2, 3]));

    assert_eq!(
        find_obu(&unit, obu_type::SEQUENCE_HEADER).map(<[u8]>::len),
        Some(3 + 200)
    );
    // The size is used to step over the OBU, too.
    assert_eq!(
        find_obu(&unit, obu_type::FRAME),
        Some(&obu(obu_type::FRAME, &[1, 2, 3])[..])
    );
}

/// The C++ returns what is left when the OBU it looks for claims more.
#[test]
fn find_obu_clamps_a_target_that_claims_too_much() {
    let unit = [header(obu_type::SEQUENCE_HEADER, false, true), 50, 1, 2, 3];
    assert_eq!(find_obu(&unit, obu_type::SEQUENCE_HEADER), Some(&unit[..]));
    // A size that does not fit any buffer: eight bytes of continuation.
    let mut unit = vec![header(obu_type::SEQUENCE_HEADER, false, true)];
    unit.extend([0xff; 8]);
    unit.extend([1, 2, 3]);
    assert_eq!(find_obu(&unit, obu_type::SEQUENCE_HEADER), Some(&unit[..]));
    // A size field cut off by the end of the data.
    let unit = [header(obu_type::SEQUENCE_HEADER, false, true), 0x80];
    assert_eq!(find_obu(&unit, obu_type::SEQUENCE_HEADER), Some(&unit[..]));
}

/// The C++ stops at another OBU that claims more than is left.
#[test]
fn find_obu_stops_at_an_obu_that_overruns() {
    let mut unit = vec![header(obu_type::FRAME, false, true), 100, 1, 2];
    unit.extend(obu(obu_type::SEQUENCE_HEADER, &[7]));
    assert_eq!(find_obu(&unit, obu_type::SEQUENCE_HEADER), None);
}

/// The C++ skips a header byte with the forbidden bit and goes on with the
/// next byte.
#[test]
fn find_obu_skips_bytes_with_the_forbidden_bit() {
    let mut unit = vec![0x80, 0xff];
    unit.extend(obu(obu_type::SEQUENCE_HEADER, &[0x20]));
    assert_eq!(
        find_obu(&unit, obu_type::SEQUENCE_HEADER),
        Some(&obu(obu_type::SEQUENCE_HEADER, &[0x20])[..])
    );
    assert_eq!(
        find_obu(&[0x80, 0x81, 0xff], obu_type::SEQUENCE_HEADER),
        None
    );
}

#[test]
fn sequence_profile_is_the_top_three_bits_of_the_payload() {
    for profile in 0..=7_u8 {
        let sequence = obu(obu_type::SEQUENCE_HEADER, &[profile << 5 | 0x1f, 0xff]);
        assert_eq!(sequence_profile(&sequence), profile);
    }
}

#[test]
fn sequence_profile_skips_extension_and_size() {
    let payload = [0x40, 0x00]; // profile 2
    // No size field.
    let mut sequence = vec![header(obu_type::SEQUENCE_HEADER, false, false)];
    sequence.extend(payload);
    assert_eq!(sequence_profile(&sequence), 2);
    // An extension byte and a size field.
    let mut sequence = vec![header(obu_type::SEQUENCE_HEADER, true, true), 0xff, 2];
    sequence.extend(payload);
    assert_eq!(sequence_profile(&sequence), 2);
    // A two-byte size field.
    let mut sequence = vec![header(obu_type::SEQUENCE_HEADER, false, true), 0x82, 0x00];
    sequence.extend(payload);
    assert_eq!(sequence_profile(&sequence), 2);
}

#[test]
fn sequence_profile_of_a_truncated_obu_is_zero() {
    assert_eq!(sequence_profile(&[]), 0);
    assert_eq!(
        sequence_profile(&[header(obu_type::SEQUENCE_HEADER, false, true)]),
        0
    );
    assert_eq!(
        sequence_profile(&[header(obu_type::SEQUENCE_HEADER, false, true), 5]),
        0
    );
    assert_eq!(
        sequence_profile(&[header(obu_type::SEQUENCE_HEADER, true, true), 0xff]),
        0
    );
    assert_eq!(
        sequence_profile(&[header(obu_type::SEQUENCE_HEADER, false, true), 0x80, 0x80]),
        0
    );
}

/// The four fixed bytes the C++ writes, then the sequence header OBU.
#[test]
fn configuration_record_layout() {
    let sequence = obu(obu_type::SEQUENCE_HEADER, &[0x00, 0x00, 0x00, 0x24, 0xf8]);
    let record = av1_configuration_record(&sequence);
    assert_eq!(record.len(), AV1C_HEADER_BYTES + sequence.len());
    // marker 1, version 1; profile 0 with level 31; 4:2:0; no delay.
    assert_eq!(record[..AV1C_HEADER_BYTES], [0x81, 0x1f, 0x0c, 0x00]);
    assert_eq!(record[AV1C_HEADER_BYTES..], sequence);

    // The profile of the stream goes into the top bits of the second byte.
    let sequence = obu(obu_type::SEQUENCE_HEADER, &[0x20, 0x00]);
    assert_eq!(av1_configuration_record(&sequence)[1], 0x3f);
}

#[test]
fn configuration_record_of_an_access_unit() {
    let sequence_payload = [0x00, 0x00, 0x00, 0x24, 0xf8];
    let record = av1_configuration_record_of(&keyframe(&sequence_payload)).expect("a keyframe");
    assert_eq!(record[..AV1C_HEADER_BYTES], [0x81, 0x1f, 0x0c, 0x00]);
    assert_eq!(
        record[AV1C_HEADER_BYTES..],
        obu(obu_type::SEQUENCE_HEADER, &sequence_payload)
    );

    // "AV1 keyframe missing Sequence Header OBU".
    let mut delta = obu(obu_type::TEMPORAL_DELIMITER, &[]);
    delta.extend(obu(obu_type::FRAME, &[9, 9]));
    assert_eq!(av1_configuration_record_of(&delta), None);
    assert_eq!(av1_configuration_record_of(&[]), None);
}

/// No input makes any helper panic: every byte string of length up to 4
/// over an alphabet of the header bytes and size bytes the parser branches
/// on.
#[test]
fn no_short_input_panics() {
    let alphabet = [
        0x00,
        0x01,
        0x7f,
        0x80,
        0xff,
        header(obu_type::SEQUENCE_HEADER, false, true),
        header(obu_type::SEQUENCE_HEADER, true, true),
        header(obu_type::SEQUENCE_HEADER, false, false),
        header(obu_type::FRAME, true, false),
    ];
    for len in 0..=4_u32 {
        for index in 0..alphabet.len().pow(len) {
            let mut rest = index;
            let data: Vec<u8> = (0..len)
                .map(|_| {
                    let byte = alphabet[rest % alphabet.len()];
                    rest /= alphabet.len();
                    byte
                })
                .collect();
            for target in [obu_type::SEQUENCE_HEADER, obu_type::FRAME, 0, 15] {
                if let Some(found) = find_obu(&data, target) {
                    assert!(!found.is_empty() && found.len() <= data.len());
                }
            }
            let _ = sequence_profile(&data);
            let _ = av1_configuration_record(&data);
            let _ = av1_configuration_record_of(&data);
        }
    }
}

/// Writes numbers as bits, the highest first, as a sequence header has them.
#[derive(Default)]
struct Bits(Vec<bool>);

impl Bits {
    fn put(mut self, count: u32, value: u64) -> Self {
        self.0
            .extend((0..count).rev().map(|bit| (value >> bit) & 1 != 0));
        self
    }

    fn bytes(self) -> Vec<u8> {
        self.0
            .chunks(8)
            .map(|bits| {
                let byte = bits
                    .iter()
                    .fold(0, |byte, bit| (byte << 1) | u8::from(*bit));
                byte << (8 - bits.len())
            })
            .collect()
    }

    /// The size, as the header ends for this test: 11 bits a side.
    fn size(self, width: u64, height: u64) -> Self {
        self.put(4, 10)
            .put(4, 10)
            .put(11, width - 1)
            .put(11, height - 1)
    }
}

/// The size is found behind everything a header may have in front of it.
#[test]
fn sequence_size_is_read_behind_the_optional_parts() {
    let header = |payload: Vec<u8>| obu(1, &payload);
    // The shortest one: a still picture's.
    let reduced = Bits::default().put(3, 0).put(1, 1).put(1, 1).put(5, 8);
    assert_eq!(
        sequence_size(&header(reduced.size(1920, 1080).bytes())),
        Some((1920, 1080))
    );
    // One operating point, no times: what the encoders write. The levels
    // above 7 have a tier.
    for (level, tier_bits) in [(5, 0), (13, 1)] {
        let plain = Bits::default()
            .put(3 + 1 + 1, 0)
            .put(1 + 1 + 5, 0)
            .put(12, 0)
            .put(5, level)
            .put(tier_bits, 0);
        assert_eq!(
            sequence_size(&header(plain.size(641, 361).bytes())),
            Some((641, 361)),
            "level {level}"
        );
    }
    // Everything: times with a number of variable length, a decoder model
    // and display delays, for two operating points.
    let mut full = Bits::default()
        .put(3 + 1 + 1, 0)
        .put(1, 1)
        .put(32, 1001)
        .put(32, 60_000)
        .put(1, 1)
        .put(5, 0b00110)
        .put(1, 1)
        .put(5, 9)
        .put(32, 7)
        .put(5 + 5, 0x155)
        .put(1, 1)
        .put(5, 1);
    for point in 0..2 {
        full = full
            .put(12, 0xabc)
            .put(5, 9)
            .put(1, 1)
            .put(1, 1)
            .put(10 + 10 + 1, 0x15_5555)
            .put(1, point)
            .put(if point == 1 { 4 } else { 0 }, 5);
    }
    let full = full.size(1366, 768).bytes();
    assert_eq!(sequence_size(&header(full.clone())), Some((1366, 768)));
    // Cut anywhere before the size is over there is no size.
    for end in 0..full.len() - 1 {
        assert_eq!(sequence_size(&header(full[..end].to_vec())), None, "{end}");
    }
}
