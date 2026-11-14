//! The CPU pixel conversions (`convert`): the BGRA to I420 loop of the C++
//! OpenH264 encoder, value for value, and the NV12 and padding helpers.

use parties_encdec::I420Frame;
use parties_encdec::convert::{
    bgra_to_i420, i420_len, i420_to_nv12, nv12_len, nv12_to_i420, pad_i420,
};

/// The C++ arithmetic, written out the way `openh264_encoder.cpp` writes
/// it (`static_cast<uint8_t>(...) + 16` into a `uint8_t`).
fn cpp_y(r: i32, g: i32, b: i32) -> u8 {
    (((66 * r + 129 * g + 25 * b + 128) >> 8) as u8).wrapping_add(16)
}
fn cpp_u(r: i32, g: i32, b: i32) -> u8 {
    (((-38 * r - 74 * g + 112 * b + 128) >> 8) as u8).wrapping_add(128)
}
fn cpp_v(r: i32, g: i32, b: i32) -> u8 {
    (((112 * r - 94 * g - 18 * b + 128) >> 8) as u8).wrapping_add(128)
}

#[test]
fn bgra_to_i420_matches_the_cpp_loop() {
    let (width, height) = (6_u32, 4_u32);
    let stride = 6 * 4 + 8; // rows padded, as a mapped texture's are
    let mut bgra = vec![0xEE_u8; stride * 4];
    let mut seed = 1_u32;
    for row in 0..4 {
        for col in 0..6 {
            for channel in 0..4 {
                seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12_345);
                bgra[row * stride + col * 4 + channel] = (seed >> 16) as u8;
            }
        }
    }
    let mut out = vec![0; i420_len(width, height)];
    bgra_to_i420(&bgra, stride, width, height, &mut out).expect("valid input");
    let (y, chroma) = out.split_at(24);
    let (u, v) = chroma.split_at(6);
    for row in 0..4 {
        for col in 0..6 {
            let p = &bgra[row * stride + col * 4..];
            let (b, g, r) = (i32::from(p[0]), i32::from(p[1]), i32::from(p[2]));
            assert_eq!(y[row * 6 + col], cpp_y(r, g, b), "Y at {col},{row}");
            if row % 2 == 0 && col % 2 == 0 {
                assert_eq!(u[row / 2 * 3 + col / 2], cpp_u(r, g, b));
                assert_eq!(v[row / 2 * 3 + col / 2], cpp_v(r, g, b));
            }
        }
    }
    // The corners of the range.
    for (r, g, b, ey, eu, ev) in [(0, 0, 0, 16, 128, 128), (255, 255, 255, 235, 128, 128)] {
        let pixel = [b, g, r, 255];
        let mut out = vec![0; i420_len(1, 1)];
        bgra_to_i420(&pixel, 4, 1, 1, &mut out).expect("valid input");
        assert_eq!(out, [ey, eu, ev]);
    }
}

#[test]
fn bgra_to_i420_refuses_short_input() {
    let mut out = vec![0; i420_len(4, 2)];
    assert!(bgra_to_i420(&[0; 31], 16, 4, 2, &mut out).is_none());
    assert!(
        bgra_to_i420(&[0; 32], 12, 4, 2, &mut out).is_none(),
        "stride shorter than a row"
    );
    assert!(bgra_to_i420(&[0; 32], 16, 4, 2, &mut [0; 3]).is_none());
    assert!(bgra_to_i420(&[0; 32], 16, 4, 2, &mut out).is_some());
}

#[test]
fn nv12_round_trips_through_i420() {
    for (width, height) in [(4_u32, 2_u32), (5, 3), (1, 1), (16, 9)] {
        let len = i420_len(width, height);
        let data: Vec<u8> = (0..len).map(|i| (i * 7 % 251) as u8).collect();
        let cw = width.div_ceil(2) as usize;
        let luma = (width * height) as usize;
        let chroma = cw * height.div_ceil(2) as usize;
        let frame = I420Frame::from_planes(
            width,
            height,
            &data[..luma],
            width as usize,
            &data[luma..luma + chroma],
            &data[luma + chroma..],
            cw,
        )
        .expect("a frame");
        let mut nv12 = vec![0; nv12_len(width, height)];
        i420_to_nv12(&frame, &mut nv12).expect("the right length");
        // Without padding the chroma rows are `2 * cw` long, so the stride
        // must cover both planes: use a padded copy for odd widths.
        let stride = (2 * cw).max(width as usize);
        let rows = height as usize;
        let mut padded = vec![0; stride * rows + stride * height.div_ceil(2) as usize];
        for row in 0..rows {
            padded[row * stride..row * stride + width as usize]
                .copy_from_slice(&nv12[row * width as usize..(row + 1) * width as usize]);
        }
        for row in 0..height.div_ceil(2) as usize {
            let source = &nv12[luma + row * 2 * cw..luma + (row + 1) * 2 * cw];
            padded[stride * rows + row * stride..][..2 * cw].copy_from_slice(source);
        }
        let back = nv12_to_i420(&padded, stride, stride * rows, width, height).expect("valid");
        assert_eq!(back, frame, "{width}x{height}");
    }
}

#[test]
fn nv12_to_i420_refuses_short_planes() {
    // A 4x4 picture with a surface of 4 rows: 16 luma, 8 chroma bytes.
    assert!(nv12_to_i420(&[0; 24], 4, 16, 4, 4).is_some());
    assert!(nv12_to_i420(&[0; 23], 4, 16, 4, 4).is_none());
    assert!(
        nv12_to_i420(&[0; 24], 4, 12, 4, 4).is_none(),
        "chroma inside the luma"
    );
    assert!(
        nv12_to_i420(&[0; 24], 3, 16, 4, 4).is_none(),
        "stride shorter than a row"
    );
    assert!(
        nv12_to_i420(&[0; 24], 4, 16, 0, 4).is_none(),
        "an empty picture"
    );
}

#[test]
fn padding_repeats_the_last_column_and_row() {
    // 3x3: Y rows 1 2 3 / 4 5 6 / 7 8 9, chroma 2x2.
    let y = [1, 2, 3, 4, 5, 6, 7, 8, 9];
    let u = [10, 11, 12, 13];
    let v = [20, 21, 22, 23];
    let frame = I420Frame::from_planes(3, 3, &y, 3, &u, &v, 2).expect("a frame");
    let mut out = Vec::new();
    pad_i420(&frame, 4, 4, &mut out).expect("larger");
    assert_eq!(
        out,
        [
            1, 2, 3, 3, 4, 5, 6, 6, 7, 8, 9, 9, 7, 8, 9, 9, // Y
            10, 11, 12, 13, // U, already the size of the padded chroma
            20, 21, 22, 23, // V
        ]
    );
    // Same size: a plain copy.
    pad_i420(&frame, 3, 3, &mut out).expect("same size");
    assert_eq!(out.len(), i420_len(3, 3));
    assert_eq!(&out[..9], &y);
    // Smaller: refused.
    assert!(pad_i420(&frame, 2, 4, &mut out).is_none());
}
