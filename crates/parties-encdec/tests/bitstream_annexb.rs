//! The H.264 and H.265 bitstream helpers.
//!
//! In C++ these are file-local functions of `mft_encoder.cpp`,
//! `VideoDecoderIOS.mm` and `video_encoder_macos.mm` without tests. These
//! tests are written from their behaviour, on byte strings made here.

use parties_encdec::Codec;
use parties_encdec::bitstream::annexb::{
    START_CODE, annexb_to_length_prefixed, append_annexb_nal, h264_nal_type, h265_nal_type,
    is_filler_nal, is_left_out_of_sample, length_prefixed_to_annexb, nal_units, parameter_sets,
    start_code_length, strip_filler_nal_units,
};

// First bytes of NAL units. H.264: `nal_ref_idc << 5 | type`.
const H264_SPS: u8 = 0x67;
const H264_PPS: u8 = 0x68;
const H264_IDR: u8 = 0x65;
const H264_SLICE: u8 = 0x41;
const H264_SEI: u8 = 0x06;
const H264_AUD: u8 = 0x09;
const H264_FILLER: u8 = 0x0c;
// H.265: `type << 1` in the first byte.
const H265_VPS: u8 = 0x40;
const H265_SPS: u8 = 0x42;
const H265_PPS: u8 = 0x44;
const H265_AUD: u8 = 0x46;
const H265_IDR: u8 = 0x26;
const H265_FILLER: u8 = 0x4c;

/// An Annex B stream of `nals`, each behind a start code of the given
/// length.
fn annexb(nals: &[(usize, &[u8])]) -> Vec<u8> {
    let mut out = Vec::new();
    for (start_code, nal) in nals {
        out.extend_from_slice(&START_CODE[4 - start_code..]);
        out.extend_from_slice(nal);
    }
    out
}

// ── start_code_length ────────────────────────────────────────────────────

#[test]
fn start_code_length_finds_three_and_four_byte_codes() {
    let data = [0, 0, 1, 0x65, 0, 0, 0, 1, 0x41];
    assert_eq!(start_code_length(&data, 0), 3);
    assert_eq!(start_code_length(&data, 1), 0);
    assert_eq!(start_code_length(&data, 3), 0);
    assert_eq!(start_code_length(&data, 4), 4);
    // The three-byte code inside the four-byte one.
    assert_eq!(start_code_length(&data, 5), 3);
}

#[test]
fn start_code_length_at_the_end_of_the_data() {
    // A start code that ends exactly at the end counts.
    assert_eq!(start_code_length(&[0, 0, 1], 0), 3);
    assert_eq!(start_code_length(&[0, 0, 0, 1], 0), 4);
    // A truncated one does not.
    assert_eq!(start_code_length(&[0, 0], 0), 0);
    assert_eq!(start_code_length(&[0, 0, 0], 0), 0);
    assert_eq!(start_code_length(&[], 0), 0);
    // An index at or past the end is no start code, not a panic.
    assert_eq!(start_code_length(&[0, 0, 1], 3), 0);
    assert_eq!(start_code_length(&[0, 0, 1], usize::MAX), 0);
}

// ── NAL types and filler ─────────────────────────────────────────────────

#[test]
fn nal_types() {
    assert_eq!(h264_nal_type(H264_SPS), 7);
    assert_eq!(h264_nal_type(H264_PPS), 8);
    assert_eq!(h264_nal_type(H264_IDR), 5);
    assert_eq!(h264_nal_type(0x27), 7, "the type ignores nal_ref_idc");
    assert_eq!(h265_nal_type(H265_VPS), 32);
    assert_eq!(h265_nal_type(H265_SPS), 33);
    assert_eq!(h265_nal_type(H265_PPS), 34);
    assert_eq!(h265_nal_type(H265_AUD), 35);
    assert_eq!(h265_nal_type(H265_IDR), 19);
}

#[test]
fn filler_is_type_12_in_h264_and_38_in_h265() {
    assert!(is_filler_nal(Codec::H264, H264_FILLER));
    assert!(
        is_filler_nal(Codec::H264, 0x2c),
        "the type ignores nal_ref_idc"
    );
    assert!(!is_filler_nal(Codec::H264, H264_IDR));
    assert!(is_filler_nal(Codec::H265, H265_FILLER));
    assert!(
        is_filler_nal(Codec::H265, 0x4d),
        "the type ignores the layer id bit"
    );
    assert!(!is_filler_nal(Codec::H265, H265_IDR));
    // The codec decides how the byte is read: `0x0c` is type 12 in H.264
    // and type 6 in H.265; `0x26` is type 19 in H.265 and type 6 in H.264.
    assert!(!is_filler_nal(Codec::H265, H264_FILLER));
    assert!(!is_filler_nal(Codec::H264, H265_IDR));
    // AV1 has no NAL units.
    for byte in 0..=u8::MAX {
        assert!(!is_filler_nal(Codec::Av1, byte));
    }
}

// ── strip_filler_nal_units ───────────────────────────────────────────────

#[test]
fn strip_filler_leaves_a_unit_without_filler_alone() {
    let unit = annexb(&[
        (4, &[H264_SPS, 1, 2]),
        (4, &[H264_PPS, 3]),
        (4, &[H264_IDR, 4, 5, 6]),
    ]);
    let mut out = vec![0xaa, 0xbb];
    assert!(!strip_filler_nal_units(Codec::H264, &unit, &mut out));
    assert_eq!(
        out,
        [0xaa, 0xbb],
        "`out` is untouched when there is no filler"
    );
}

#[test]
fn strip_filler_removes_filler_at_the_end() {
    let unit = annexb(&[
        (4, &[H264_IDR, 4, 5, 6]),
        (4, &[H264_FILLER, 0xff, 0xff, 0xff, 0x80]),
    ]);
    let mut out = vec![0xaa];
    assert!(strip_filler_nal_units(Codec::H264, &unit, &mut out));
    assert_eq!(
        out,
        annexb(&[(4, &[H264_IDR, 4, 5, 6])]),
        "`out` is replaced, not appended to"
    );
}

#[test]
fn strip_filler_removes_filler_in_the_middle_and_at_the_start() {
    let filler: &[u8] = &[H264_FILLER, 0xff, 0xff, 0x80];
    let unit = annexb(&[
        (4, filler),
        (4, &[H264_SPS, 1]),
        (3, filler),
        (3, &[H264_IDR, 9, 9]),
        (4, filler),
        (4, filler),
        (3, &[H264_SLICE, 7]),
    ]);
    let mut out = Vec::new();
    assert!(strip_filler_nal_units(Codec::H264, &unit, &mut out));
    // The start codes of the kept units are kept as they were.
    assert_eq!(
        out,
        annexb(&[
            (4, &[H264_SPS, 1]),
            (3, &[H264_IDR, 9, 9]),
            (3, &[H264_SLICE, 7])
        ])
    );
}

#[test]
fn strip_filler_handles_h265() {
    let unit = annexb(&[
        (4, &[H265_VPS, 1, 0]),
        (4, &[H265_FILLER, 1, 0xff, 0x80]),
        (4, &[H265_IDR, 1, 5, 5]),
    ]);
    let mut out = Vec::new();
    assert!(strip_filler_nal_units(Codec::H265, &unit, &mut out));
    assert_eq!(
        out,
        annexb(&[(4, &[H265_VPS, 1, 0]), (4, &[H265_IDR, 1, 5, 5])])
    );
    // The H.264 filler byte means something else in H.265.
    let unit = annexb(&[(4, &[H264_FILLER, 1, 2])]);
    assert!(!strip_filler_nal_units(Codec::H265, &unit, &mut out));
}

#[test]
fn strip_filler_of_a_unit_that_is_only_filler_leaves_nothing() {
    let unit = annexb(&[
        (4, &[H264_FILLER, 0xff, 0x80]),
        (3, &[H264_FILLER, 0xff, 0x80]),
    ]);
    let mut out = vec![1, 2, 3];
    assert!(strip_filler_nal_units(Codec::H264, &unit, &mut out));
    assert!(out.is_empty());
}

#[test]
fn strip_filler_keeps_bytes_in_front_of_the_first_start_code() {
    let mut unit = vec![0xde, 0xad];
    unit.extend(annexb(&[(4, &[H264_FILLER, 0xff]), (4, &[H264_IDR, 1])]));
    let mut out = Vec::new();
    assert!(strip_filler_nal_units(Codec::H264, &unit, &mut out));
    let mut expected = vec![0xde, 0xad];
    expected.extend(annexb(&[(4, &[H264_IDR, 1])]));
    assert_eq!(out, expected);
}

#[test]
fn strip_filler_does_nothing_for_av1_and_for_degenerate_input() {
    let mut out = vec![7];
    let unit = annexb(&[(4, &[H264_FILLER, 0xff])]);
    assert!(!strip_filler_nal_units(Codec::Av1, &unit, &mut out));
    assert!(!strip_filler_nal_units(Codec::H264, &[], &mut out));
    assert!(
        !strip_filler_nal_units(Codec::H264, &[0, 0, 1], &mut out),
        "a start code alone"
    );
    assert!(
        !strip_filler_nal_units(Codec::H264, &[1, 2, 3, 4], &mut out),
        "no start code"
    );
    assert_eq!(out, [7]);
}

/// Stripping never loses or invents a byte of the other units: over every
/// arrangement of four units, the result is the stream of the units that
/// are not filler.
#[test]
fn strip_filler_keeps_exactly_the_other_units() {
    let filler: &[u8] = &[H264_FILLER, 0xff, 0xff, 0x80];
    let slice: &[u8] = &[H264_SLICE, 0x11, 0x22, 0x33];
    for pattern in 0_u32..16 {
        for start_code in [3, 4] {
            let nals: Vec<(usize, &[u8])> = (0..4)
                .map(|bit| {
                    (
                        start_code,
                        if pattern >> bit & 1 == 1 {
                            filler
                        } else {
                            slice
                        },
                    )
                })
                .collect();
            let kept: Vec<(usize, &[u8])> = nals
                .iter()
                .copied()
                .filter(|(_, nal)| *nal != filler)
                .collect();
            let unit = annexb(&nals);
            let mut out = Vec::new();
            let stripped = strip_filler_nal_units(Codec::H264, &unit, &mut out);
            assert_eq!(stripped, pattern != 0, "pattern {pattern:04b}");
            if stripped {
                assert_eq!(out, annexb(&kept), "pattern {pattern:04b}");
            }
        }
    }
}

// ── nal_units ────────────────────────────────────────────────────────────

#[test]
fn nal_units_splits_at_both_kinds_of_start_code() {
    let stream = annexb(&[
        (4, &[H264_SPS, 1, 2]),
        (3, &[H264_PPS, 3]),
        (4, &[H264_IDR, 4, 5]),
    ]);
    let nals: Vec<&[u8]> = nal_units(&stream).collect();
    assert_eq!(
        nals,
        [&[H264_SPS, 1, 2][..], &[H264_PPS, 3], &[H264_IDR, 4, 5]]
    );
}

#[test]
fn nal_units_skips_what_is_in_front_of_the_first_start_code() {
    let mut stream = vec![9, 9, 9];
    stream.extend(annexb(&[(3, &[H264_IDR, 1])]));
    assert_eq!(nal_units(&stream).collect::<Vec<_>>(), [&[H264_IDR, 1][..]]);
}

#[test]
fn nal_units_of_degenerate_input() {
    assert_eq!(nal_units(&[]).count(), 0);
    assert_eq!(nal_units(&[1, 2, 3, 4, 5]).count(), 0, "no start code");
    assert_eq!(
        nal_units(&[0, 0, 1]).count(),
        0,
        "a start code with nothing after it"
    );
    assert_eq!(nal_units(&[0, 0, 0, 1]).count(), 0);
    assert_eq!(nal_units(&[0, 0, 0, 0, 0, 0]).count(), 0, "zeros only");
    // One byte after the start code is a NAL unit.
    assert_eq!(
        nal_units(&[0, 0, 1, H264_IDR]).collect::<Vec<_>>(),
        [&[H264_IDR][..]]
    );
}

/// The edges the C++ scan has: a zero in front of a four-byte start code
/// stays with the unit before it, and the search for the end starts one
/// byte into the unit.
#[test]
fn nal_units_edges_of_the_cpp_scan() {
    // `.. 05 00 | 00 00 00 01 ..`: the extra zero belongs to the first unit.
    let stream = [0, 0, 1, H264_IDR, 5, 0, 0, 0, 0, 1, H264_SLICE, 6];
    let nals: Vec<&[u8]> = nal_units(&stream).collect();
    assert_eq!(nals, [&[H264_IDR, 5, 0][..], &[H264_SLICE, 6]]);

    // Two start codes back to back: the second is not seen as the end of
    // an empty unit, because a unit has at least one byte.
    let stream = [0, 0, 1, 0, 0, 1, H264_IDR];
    let nals: Vec<&[u8]> = nal_units(&stream).collect();
    assert_eq!(nals, [&[0, 0, 1, H264_IDR][..]]);
}

// ── parameter_sets ───────────────────────────────────────────────────────

#[test]
fn parameter_sets_of_an_h264_keyframe() {
    let keyframe = annexb(&[
        (4, &[H264_AUD, 0x10]),
        (4, &[H264_SPS, 0x64, 0, 0x28]),
        (4, &[H264_PPS, 0xee, 0x3c]),
        (4, &[H264_IDR, 1, 2, 3]),
    ]);
    let sets = parameter_sets(Codec::H264, &keyframe).expect("a keyframe has them");
    assert_eq!(sets.vps, None);
    assert_eq!(sets.sps, [H264_SPS, 0x64, 0, 0x28]);
    assert_eq!(sets.pps, [H264_PPS, 0xee, 0x3c]);
}

#[test]
fn parameter_sets_of_an_h265_keyframe() {
    let keyframe = annexb(&[
        (4, &[H265_VPS, 1, 0x0c]),
        (4, &[H265_SPS, 1, 0x01]),
        (4, &[H265_PPS, 1, 0xc1]),
        (3, &[H265_IDR, 1, 9]),
    ]);
    let sets = parameter_sets(Codec::H265, &keyframe).expect("a keyframe has them");
    assert_eq!(sets.vps, Some(&[H265_VPS, 1, 0x0c][..]));
    assert_eq!(sets.sps, [H265_SPS, 1, 0x01]);
    assert_eq!(sets.pps, [H265_PPS, 1, 0xc1]);
}

#[test]
fn parameter_sets_takes_the_first_of_each_kind() {
    let keyframe = annexb(&[
        (4, &[H264_SPS, 1]),
        (4, &[H264_SPS, 2]),
        (4, &[H264_PPS, 3]),
        (4, &[H264_PPS, 4]),
    ]);
    let sets = parameter_sets(Codec::H264, &keyframe).expect("has them");
    assert_eq!(
        (sets.sps, sets.pps),
        (&[H264_SPS, 1][..], &[H264_PPS, 3][..])
    );
}

/// "H264 keyframe missing SPS/PPS", "H265 keyframe missing VPS/SPS/PPS".
#[test]
fn parameter_sets_missing_one_is_none() {
    let delta = annexb(&[(4, &[H264_SLICE, 1, 2])]);
    assert_eq!(parameter_sets(Codec::H264, &delta), None);
    let no_pps = annexb(&[(4, &[H264_SPS, 1]), (4, &[H264_IDR, 2])]);
    assert_eq!(parameter_sets(Codec::H264, &no_pps), None);
    let no_sps = annexb(&[(4, &[H264_PPS, 1]), (4, &[H264_IDR, 2])]);
    assert_eq!(parameter_sets(Codec::H264, &no_sps), None);
    let no_vps = annexb(&[(4, &[H265_SPS, 1, 1]), (4, &[H265_PPS, 1, 1])]);
    assert_eq!(parameter_sets(Codec::H265, &no_vps), None);
    assert_eq!(parameter_sets(Codec::H264, &[]), None);
    // AV1 has no parameter sets in this sense.
    let h264 = annexb(&[(4, &[H264_SPS, 1]), (4, &[H264_PPS, 2])]);
    assert_eq!(parameter_sets(Codec::Av1, &h264), None);
}

/// Wider than the C++, which compared the whole first byte with `0x67` and
/// `0x68`: a parameter set whose `nal_ref_idc` is not 3 is found too.
#[test]
fn parameter_sets_match_the_type_not_the_whole_byte() {
    let keyframe = annexb(&[(4, &[0x27, 1]), (4, &[0x28, 2]), (4, &[H264_IDR, 3])]);
    let sets = parameter_sets(Codec::H264, &keyframe).expect("found by type");
    assert_eq!((sets.sps, sets.pps), (&[0x27, 1][..], &[0x28, 2][..]));
}

// ── Annex B to length-prefixed and back ──────────────────────────────────

#[test]
fn annexb_to_length_prefixed_leaves_parameter_sets_out() {
    let keyframe = annexb(&[
        (4, &[H264_AUD, 0x10]),
        (4, &[H264_SPS, 1, 2]),
        (4, &[H264_PPS, 3]),
        (4, &[H264_SEI, 4, 5]),
        (4, &[H264_IDR, 6, 7, 8]),
        (3, &[H264_SLICE, 9]),
    ]);
    let mut sample = Vec::new();
    annexb_to_length_prefixed(Codec::H264, &keyframe, &mut sample);
    assert_eq!(
        sample,
        [0, 0, 0, 4, H264_IDR, 6, 7, 8, 0, 0, 0, 2, H264_SLICE, 9]
    );
}

#[test]
fn annexb_to_length_prefixed_h265() {
    let keyframe = annexb(&[
        (4, &[H265_AUD, 1]),
        (4, &[H265_VPS, 1, 2]),
        (4, &[H265_SPS, 1, 3]),
        (4, &[H265_PPS, 1, 4]),
        (4, &[H265_IDR, 1, 5, 6]),
    ]);
    let mut sample = Vec::new();
    annexb_to_length_prefixed(Codec::H265, &keyframe, &mut sample);
    assert_eq!(sample, [0, 0, 0, 4, H265_IDR, 1, 5, 6]);
}

#[test]
fn annexb_to_length_prefixed_appends() {
    let mut sample = vec![0xaa];
    annexb_to_length_prefixed(Codec::H264, &annexb(&[(4, &[H264_SLICE, 1])]), &mut sample);
    assert_eq!(sample, [0xaa, 0, 0, 0, 2, H264_SLICE, 1]);
    // Nothing for AV1, nothing for input without NAL units.
    let before = sample.clone();
    annexb_to_length_prefixed(Codec::Av1, &annexb(&[(4, &[H264_SLICE, 1])]), &mut sample);
    annexb_to_length_prefixed(Codec::H264, &[1, 2, 3], &mut sample);
    annexb_to_length_prefixed(Codec::H264, &[], &mut sample);
    assert_eq!(sample, before);
}

#[test]
fn left_out_of_sample_is_per_codec() {
    for byte in [H264_SPS, H264_PPS, H264_SEI, H264_AUD] {
        assert!(is_left_out_of_sample(Codec::H264, byte), "{byte:#x}");
    }
    for byte in [H264_IDR, H264_SLICE, H264_FILLER] {
        assert!(!is_left_out_of_sample(Codec::H264, byte), "{byte:#x}");
    }
    for byte in [H265_VPS, H265_SPS, H265_PPS, H265_AUD] {
        assert!(is_left_out_of_sample(Codec::H265, byte), "{byte:#x}");
    }
    assert!(!is_left_out_of_sample(Codec::H265, H265_IDR));
    assert!(!is_left_out_of_sample(Codec::Av1, H264_SPS));
}

#[test]
fn length_prefixed_to_annexb_writes_four_byte_start_codes() {
    let sample = [0, 0, 0, 3, H264_IDR, 1, 2, 0, 0, 0, 1, H264_SLICE];
    let mut out = Vec::new();
    length_prefixed_to_annexb(&sample, &mut out);
    assert_eq!(out, annexb(&[(4, &[H264_IDR, 1, 2]), (4, &[H264_SLICE])]));
}

/// `sample_to_wire`: `if (offset + nal_len > total) break;`
#[test]
fn length_prefixed_to_annexb_stops_at_a_truncated_unit() {
    // The second unit claims 9 bytes and has 2.
    let sample = [0, 0, 0, 2, H264_IDR, 1, 0, 0, 0, 9, H264_SLICE, 5];
    let mut out = vec![0xaa];
    length_prefixed_to_annexb(&sample, &mut out);
    let mut expected = vec![0xaa];
    expected.extend(annexb(&[(4, &[H264_IDR, 1])]));
    assert_eq!(out, expected);

    // A length field that is cut off, a huge length, nothing at all.
    let mut out = Vec::new();
    length_prefixed_to_annexb(&[0, 0, 0], &mut out);
    length_prefixed_to_annexb(&[0xff, 0xff, 0xff, 0xff, 1], &mut out);
    length_prefixed_to_annexb(&[], &mut out);
    assert!(out.is_empty());
    // A unit of length 0 is a start code alone, as in C++.
    length_prefixed_to_annexb(&[0, 0, 0, 0], &mut out);
    assert_eq!(out, START_CODE);
}

/// What `sample_to_wire` builds for a keyframe: the parameter sets, each
/// behind a start code, then the units of the sample. Converting that back
/// gives the sample without the parameter sets.
#[test]
fn keyframe_round_trip_through_both_conversions() {
    let sps: &[u8] = &[H264_SPS, 0x64, 0x00, 0x28];
    let pps: &[u8] = &[H264_PPS, 0xee];
    let idr: &[u8] = &[H264_IDR, 0x88, 0x84, 0x00, 0x33];
    let slice: &[u8] = &[H264_SLICE, 0x9a];

    let mut sample = Vec::new();
    for nal in [idr, slice] {
        sample.extend_from_slice(&(nal.len() as u32).to_be_bytes());
        sample.extend_from_slice(nal);
    }

    let mut wire = Vec::new();
    append_annexb_nal(&mut wire, sps);
    append_annexb_nal(&mut wire, pps);
    length_prefixed_to_annexb(&sample, &mut wire);
    assert_eq!(wire, annexb(&[(4, sps), (4, pps), (4, idr), (4, slice)]));

    let sets = parameter_sets(Codec::H264, &wire).expect("a keyframe");
    assert_eq!((sets.sps, sets.pps), (sps, pps));

    let mut back = Vec::new();
    annexb_to_length_prefixed(Codec::H264, &wire, &mut back);
    assert_eq!(back, sample);
}

/// No input makes any helper panic: every byte string of length up to 5
/// over a small alphabet that contains what the parsers branch on.
#[test]
fn no_short_input_panics() {
    let alphabet = [0_u8, 1, H264_FILLER, H264_SPS, 0xff];
    let mut out = Vec::new();
    for len in 0..=5_u32 {
        for index in 0..alphabet.len().pow(len) {
            let mut rest = index;
            let data: Vec<u8> = (0..len)
                .map(|_| {
                    let byte = alphabet[rest % alphabet.len()];
                    rest /= alphabet.len();
                    byte
                })
                .collect();
            for codec in Codec::ALL {
                out.clear();
                let _ = strip_filler_nal_units(codec, &data, &mut out);
                let _ = parameter_sets(codec, &data);
                annexb_to_length_prefixed(codec, &data, &mut out);
            }
            length_prefixed_to_annexb(&data, &mut out);
            for nal in nal_units(&data) {
                assert!(!nal.is_empty());
            }
        }
    }
}
