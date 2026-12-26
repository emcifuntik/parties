//! What the MediaCodec backend decides without a phone: where the samples of a
//! picture are, and what a decoder is asked for.

use parties_encdec::backends::media_codec::picture_layout::{
    Chroma, Crop, OutputFormat, PictureLayout, Plane, color, copy_picture, locate,
};
use parties_encdec::backends::media_codec::{
    HardwareDecoder, color_format_to_ask_for, first_of_each_codec, largest_unit, stream_header,
    stream_size,
};
use parties_encdec::limits::{MAX_ENCODED_FRAME_BYTES, MAX_FRAME_DIMENSION};
use parties_encdec::{Codec, DecodeError, GpuFrame, I420Frame, Nv12Pool, Surface};

// ── Where the samples are ────────────────────────────────────────────────

const fn format(color_format: i32, width: i32, height: i32) -> OutputFormat {
    OutputFormat {
        color_format: Some(color_format),
        width: Some(width),
        height: Some(height),
        stride: None,
        slice_height: None,
        crop: None,
    }
}

const fn crop(left: i32, top: i32, width: i32, height: i32) -> Option<Crop> {
    Some(Crop {
        left,
        top,
        right: left + width - 1,
        bottom: top + height - 1,
    })
}

const fn plane(offset: usize, stride: usize) -> Plane {
    Plane { offset, stride }
}

#[track_caller]
fn refused(format: &OutputFormat, len: usize) {
    let answer = locate(format, len);
    assert!(
        matches!(answer, Err(DecodeError::UnsupportedFormat { .. })),
        "{format:?} in {len} bytes: {answer:?}"
    );
}

/// 1080 lines are coded as 1088, and a row of 1920 may be padded to 2048.
#[test]
fn nv12_with_padding_is_found() {
    for color_format in [
        color::SEMI_PLANAR,
        color::PACKED_SEMI_PLANAR,
        color::QCOM_SEMI_PLANAR,
        color::QCOM_SEMI_PLANAR_32M,
    ] {
        let padded = OutputFormat {
            stride: Some(2048),
            slice_height: Some(1088),
            crop: crop(0, 0, 1920, 1080),
            ..format(color_format, 1920, 1088)
        };
        assert_eq!(
            locate(&padded, 2048 * 1088 * 3 / 2),
            Ok(PictureLayout {
                width: 1920,
                height: 1080,
                luma: plane(0, 2048),
                chroma: Chroma::Pairs(plane(2048 * 1088, 2048)),
            })
        );
    }
}

/// What is missing, nothing, negative or smaller than the picture is the
/// coded size.
#[test]
fn a_stride_that_is_none_is_the_coded_width() {
    for useless in [None, Some(0), Some(-5), Some(639)] {
        let told = OutputFormat {
            stride: useless,
            slice_height: useless.map(|rows| rows / 2),
            ..format(color::SEMI_PLANAR, 640, 480)
        };
        let found = locate(&told, 640 * 480 * 3 / 2).expect("a picture");
        assert_eq!((found.width, found.height), (640, 480));
        assert_eq!(found.luma, plane(0, 640));
        assert_eq!(found.chroma, Chroma::Pairs(plane(640 * 480, 640)));
    }
}

/// The planes of I420 have half the stride and half the rows.
#[test]
fn planes_have_half_the_stride_of_the_luma_plane() {
    for color_format in [color::PLANAR, color::PACKED_PLANAR] {
        let padded = OutputFormat {
            stride: Some(896),
            slice_height: Some(496),
            crop: crop(0, 0, 854, 480),
            ..format(color_format, 864, 480)
        };
        let u = 896 * 496;
        assert_eq!(
            locate(&padded, 896 * 496 * 3 / 2),
            Ok(PictureLayout {
                width: 854,
                height: 480,
                luma: plane(0, 896),
                chroma: Chroma::Planes {
                    u: plane(u, 448),
                    v: plane(u + 448 * 248, 448),
                },
            })
        );
    }
}

/// The visible part need not begin at the first sample.
#[test]
fn a_crop_moves_every_plane() {
    let shifted = OutputFormat {
        crop: crop(8, 6, 20, 10),
        ..format(color::PLANAR, 64, 32)
    };
    let found = locate(&shifted, 64 * 32 * 3 / 2).expect("a picture");
    assert_eq!((found.width, found.height), (20, 10));
    assert_eq!(found.luma, plane(6 * 64 + 8, 64));
    let u = 64 * 32 + 3 * 32 + 4;
    assert_eq!(
        found.chroma,
        Chroma::Planes {
            u: plane(u, 32),
            v: plane(u + 32 * 16, 32),
        }
    );
    let pairs = OutputFormat {
        color_format: Some(color::SEMI_PLANAR),
        ..shifted
    };
    let found = locate(&pairs, 64 * 32 * 3 / 2).expect("a picture");
    assert_eq!(found.chroma, Chroma::Pairs(plane(64 * 32 + 3 * 64 + 8, 64)));
}

/// The last row of a buffer need not be padded; one byte less is no
/// picture.
#[test]
fn a_buffer_ends_with_the_last_sample() {
    let padded = OutputFormat {
        stride: Some(100),
        ..format(color::SEMI_PLANAR, 64, 32)
    };
    let len = 100 * 32 + 100 * 15 + 64;
    assert!(locate(&padded, len).is_ok());
    refused(&padded, len - 1);
    refused(&padded, 0);
    let planes = OutputFormat {
        color_format: Some(color::PLANAR),
        ..padded
    };
    let len = 100 * 32 + 50 * 16 + 50 * 15 + 32;
    assert!(locate(&planes, len).is_ok());
    refused(&planes, len - 1);
}

#[test]
fn a_layout_that_is_not_read_is_refused() {
    // P010 (10 bits), the flexible one, which names no layout, RGB, tiles of
    // Qualcomm, and none.
    for color_format in [54, color::FLEXIBLE, 16, 0x7FA3_0C03, 0, -1] {
        refused(&format(color_format, 640, 480), 1 << 24);
    }
    refused(
        &OutputFormat {
            color_format: None,
            ..format(0, 640, 480)
        },
        1 << 24,
    );
}

/// A decoder may name any numbers: an error or a picture inside of the
/// buffer, and no panic.
#[test]
fn hostile_numbers_never_point_outside_of_the_buffer() {
    let numbers = [i32::MIN, -1, 0, 1, 2, 3, 15, 16, 17, i32::MAX - 1, i32::MAX];
    let sizes = [None, Some(1), Some(16), Some(17), Some(i32::MAX)];
    let mut found = 0_u32;
    for color_format in [color::SEMI_PLANAR, color::PLANAR] {
        for (width, height) in pairs(&sizes) {
            for (stride, slice_height) in pairs(&sizes) {
                for (first, last) in pairs(&numbers) {
                    for (top, bottom) in [(0, 15), (first, last), (last, first)] {
                        let told = OutputFormat {
                            color_format: Some(color_format),
                            width,
                            height,
                            stride,
                            slice_height,
                            crop: Some(Crop {
                                left: first,
                                top,
                                right: last,
                                bottom,
                            }),
                        };
                        for len in [0, 1, 383, 384, 600] {
                            found += u32::from(inside(&told, len));
                        }
                    }
                }
            }
        }
    }
    assert!(found > 100, "the numbers hold no picture: {found}");
}

fn pairs<T: Copy>(values: &[T]) -> impl Iterator<Item = (T, T)> + '_ {
    values
        .iter()
        .flat_map(move |first| values.iter().map(move |second| (*first, *second)))
}

/// Whether `told` is a picture in `len` bytes, whose last samples are then
/// checked.
fn inside(told: &OutputFormat, len: usize) -> bool {
    let Ok(found) = locate(told, len) else {
        return false;
    };
    let ends = |plane: Plane, rows: u32, row: u32| {
        assert!(row as usize <= plane.stride, "{told:?}");
        let last = plane.offset + plane.stride * (rows as usize - 1) + row as usize;
        assert!(last <= len, "{told:?} in {len} bytes: {found:?}");
    };
    ends(found.luma, found.height, found.width);
    let (rows, row) = (found.height.div_ceil(2), found.width.div_ceil(2));
    match found.chroma {
        Chroma::Pairs(pairs) => ends(pairs, rows, row * 2),
        Chroma::Planes { u, v } => {
            ends(u, rows, row);
            ends(v, rows, row);
        }
    }
    true
}

// ── The picture that is read ─────────────────────────────────────────────

/// A picture of an odd size whose samples all differ from their neighbours.
fn picture(width: u32, height: u32) -> I420Frame {
    let samples =
        |count: u32, seed: u32| -> Vec<u8> { (0..count).map(|at| (at * 7 + seed) as u8).collect() };
    let (cw, ch) = (width.div_ceil(2), height.div_ceil(2));
    I420Frame::from_planes(
        width,
        height,
        &samples(width * height, 1),
        width as usize,
        &samples(cw * ch, 90),
        &samples(cw * ch, 170),
        cw as usize,
    )
    .expect("a valid picture")
}

/// The buffer of a codec with `picture` in it as `format` says, and 0xEE
/// where nothing of it is.
fn buffer_with(picture: &I420Frame, format: &OutputFormat) -> Vec<u8> {
    let (stride, rows) = (format.stride.unwrap(), format.slice_height.unwrap());
    let (stride, rows) = (stride as usize, rows as usize);
    let corner = format.crop.unwrap();
    let (left, top) = (corner.left as usize, corner.top as usize);
    let mut buffer = vec![0xEE; stride * rows * 3 / 2];
    let (w, cw) = (
        picture.width() as usize,
        picture.width().div_ceil(2) as usize,
    );
    for (index, row) in picture.y().chunks_exact(w).enumerate() {
        let at = (top + index) * stride + left;
        buffer[at..at + w].copy_from_slice(row);
    }
    let pairs = format.color_format == Some(color::SEMI_PLANAR);
    for (plane, samples) in [picture.u(), picture.v()].into_iter().enumerate() {
        for (at, sample) in samples.iter().enumerate() {
            let (row, column) = (top / 2 + at / cw, left / 2 + at % cw);
            let at = if pairs {
                row * stride + column * 2 + plane
            } else {
                row * stride / 2 + column + plane * (stride / 2 * rows / 2)
            };
            buffer[stride * rows + at] = *sample;
        }
    }
    buffer
}

#[test]
fn an_odd_picture_is_read_out_of_a_padded_buffer() {
    let expected = picture(37, 21);
    for color_format in [color::SEMI_PLANAR, color::PLANAR] {
        let told = OutputFormat {
            stride: Some(64),
            slice_height: Some(32),
            crop: crop(4, 2, 37, 21),
            ..format(color_format, 48, 32)
        };
        let buffer = buffer_with(&expected, &told);
        let read = copy_picture(&told, &buffer, &Nv12Pool::new(1), 5)
            .expect("a layout that is read")
            .expect("a picture");
        assert_eq!((read.width, read.height, read.timestamp), (37, 21, 5));
        assert_eq!(samples(&read), expected, "layout {color_format}");
    }
}

fn samples(picture: &GpuFrame) -> I420Frame {
    match &picture.surface {
        Surface::Nv12(planes) => planes.to_i420().expect("I420"),
        Surface::I420(planes) => planes.clone(),
        other => panic!("a picture in memory is not {}", other.kind()),
    }
}

/// Whoever holds every buffer costs a picture and not the stream.
#[test]
fn a_full_pool_drops_the_picture_and_counts_it() {
    let told = format(color::SEMI_PLANAR, 16, 16);
    let (buffer, pool) = (vec![128; 384], Nv12Pool::new(1));
    let held = copy_picture(&told, &buffer, &pool, 0).expect("a layout that is read");
    assert!(held.is_some());
    assert_eq!(
        copy_picture(&told, &buffer, &pool, 1).map(|it| it.is_some()),
        Ok(false)
    );
    assert_eq!(pool.exhausted(), 1);
    drop(held);
    assert_eq!(
        copy_picture(&told, &buffer, &pool, 2).map(|it| it.is_some()),
        Ok(true)
    );
}

/// 8193 pixels in a row are more than a frame of this crate has.
#[test]
fn a_picture_above_the_bounds_of_the_crate_is_refused() {
    let told = format(color::SEMI_PLANAR, 8194, 2);
    let answer = copy_picture(&told, &vec![0; 8194 * 3], &Nv12Pool::new(1), 0);
    assert!(
        matches!(answer, Err(DecodeError::UnsupportedFormat { .. })),
        "{answer:?}"
    );
}

// ── What is made, and asked for ──────────────────────────────────────────

#[test]
fn nv12_is_asked_for_before_i420_and_the_flexible_layout() {
    use color::{FLEXIBLE, PLANAR, QCOM_SEMI_PLANAR_32M, SEMI_PLANAR};
    for (offered, asked_for) in [
        (&[FLEXIBLE, PLANAR, SEMI_PLANAR][..], SEMI_PLANAR),
        (&[FLEXIBLE, PLANAR], PLANAR),
        (&[QCOM_SEMI_PLANAR_32M], FLEXIBLE),
        (&[], FLEXIBLE),
    ] {
        assert_eq!(color_format_to_ask_for(offered), asked_for, "{offered:?}");
    }
}

#[test]
fn the_first_decoder_of_each_codec_is_kept() {
    let decoder = |codec, name: &str| HardwareDecoder {
        codec,
        name: name.to_owned(),
        color_formats: vec![color::SEMI_PLANAR],
        low_latency: false,
    };
    let kept = first_of_each_codec(vec![
        decoder(Codec::H264, ""),
        decoder(Codec::H264, "cut\0off"),
        decoder(Codec::H264, "first"),
        decoder(Codec::H265, "hevc"),
        decoder(Codec::H264, "second"),
        decoder(Codec::H265, "hevc.low_latency"),
    ]);
    assert_eq!(
        kept,
        [decoder(Codec::H264, "first"), decoder(Codec::H265, "hevc")]
    );
}

/// A keyframe with other parameter sets is another stream; what comes after
/// them makes no difference.
#[test]
fn a_stream_is_told_by_its_header() {
    let unit = |sps: u8, slice: u8| {
        [
            &[0, 0, 0, 1, 0x67, sps][..],
            &[0, 0, 0, 1, 0x68, 2],
            &[0, 0, 0, 1, 0x65, slice],
        ]
        .concat()
    };
    let header = stream_header(Codec::H264, &unit(1, 7)).expect("a header");
    assert_eq!(
        stream_header(Codec::H264, &unit(1, 8)),
        Some(header.clone())
    );
    assert_ne!(stream_header(Codec::H264, &unit(3, 7)), Some(header));
    // No picture parameter set, and nothing of it.
    assert_eq!(stream_header(Codec::H264, &unit(1, 7)[..6]), None);
    assert_eq!(stream_header(Codec::H265, &unit(1, 7)), None);
    // AV1: a temporal delimiter, then a sequence header of three bytes.
    let av1 = [0x12, 0x00, 0x0A, 0x03, 1, 2, 3, 0x32, 0x01, 9];
    assert_eq!(stream_header(Codec::Av1, &av1).as_deref(), Some(&av1[2..7]));
    assert_eq!(stream_header(Codec::Av1, &av1[..2]), None);
}

/// An AV1 sequence header for pictures of `width` x `height`, up to the bits
/// that say so (AV1 specification section 5.5.1), as a reduced still picture
/// header, which is the shortest.
fn sequence_header(width: u32, height: u32) -> Vec<u8> {
    // seq_profile 0, still_picture, reduced_still_picture_header, level 0;
    // then the sizes, 16 bits each.
    let mut bits: Vec<bool> = vec![false, false, false, true, true];
    let mut put = |value: u32, count: u32| {
        bits.extend((0..count).rev().map(|bit| value >> bit & 1 == 1));
    };
    put(0, 5);
    put(15, 4);
    put(15, 4);
    put(width - 1, 16);
    put(height - 1, 16);
    let mut payload: Vec<u8> = bits
        .chunks(8)
        .map(|byte| {
            let bit = |at: usize| u8::from(byte.get(at) == Some(&true)) << (7 - at);
            (0..8).map(bit).sum()
        })
        .collect();
    let length = u8::try_from(payload.len()).expect("a short header");
    payload.splice(0..0, [0x0A, length]);
    payload
}

/// The size in the header of a peer is taken only within the bounds.
#[test]
fn a_stream_says_its_size_within_the_bounds() {
    let announced = (320, 180);
    let said = |width, height| {
        let header = sequence_header(width, height);
        stream_size(Codec::Av1, &header, announced)
    };
    for size in [(854, 480), (MAX_FRAME_DIMENSION, 4320)] {
        assert_eq!(said(size.0, size.1), Some(size));
    }
    for (width, height) in [
        (65_536, 65_536),
        (MAX_FRAME_DIMENSION + 1, 16),
        (MAX_FRAME_DIMENSION, MAX_FRAME_DIMENSION),
    ] {
        assert_eq!(said(width, height), None, "{width}x{height}");
    }
    // Nothing is read out of the others, nor out of a header that ends.
    for codec in [Codec::H264, Codec::H265] {
        let header = sequence_header(65_536, 65_536);
        assert_eq!(stream_size(codec, &header, announced), Some(announced));
    }
    assert_eq!(
        stream_size(Codec::Av1, &[0x0A, 1, 0], announced),
        Some(announced)
    );
}

#[test]
fn a_keyframe_of_half_a_picture_fits() {
    let most = i32::try_from(MAX_ENCODED_FRAME_BYTES).expect("it fits");
    for (width, height, bytes) in [
        (0, 0, 1 << 20),
        (1280, 720, 1 << 20),
        (1920, 1080, 1_555_200),
        (3840, 2160, most),
        (u32::MAX, u32::MAX, most),
    ] {
        assert_eq!(largest_unit(width, height), bytes, "{width}x{height}");
    }
}
