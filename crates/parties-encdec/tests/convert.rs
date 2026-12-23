//! The CPU pixel conversions (`convert`): the BGRA to I420 loop of the
//! software encoder, against BT.709 in floating point, and the NV12 and
//! padding helpers.

use parties_encdec::I420Frame;
use parties_encdec::convert::{
    bgra_to_i420, i420_len, i420_to_nv12, nv12_len, nv12_to_i420, pad_i420,
};

/// BT.709 in the studio range, in floating point: (Y, U, V).
fn bt709(r: f64, g: f64, b: f64) -> (f64, f64, f64) {
    (
        16.0 + (46.559 * r + 156.629 * g + 15.812 * b) / 255.0,
        128.0 + (-25.664 * r - 86.336 * g + 112.0 * b) / 255.0,
        128.0 + (112.0 * r - 101.730 * g - 10.270 * b) / 255.0,
    )
}

#[test]
fn bgra_to_i420_is_bt709_with_averaged_chroma() {
    // Odd sides: the last column and row have blocks of two pixels, the
    // corner one of a single pixel.
    let (width, height) = (7_usize, 5_usize);
    let stride = width * 4 + 8; // rows padded, as a mapped texture's are
    let mut bgra = vec![0xEE_u8; stride * height];
    let mut seed = 1_u32;
    for row in 0..height {
        for col in 0..width {
            for channel in 0..4 {
                seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12_345);
                bgra[row * stride + col * 4 + channel] = (seed >> 16) as u8;
            }
        }
    }
    let mut out = vec![0; i420_len(7, 5)];
    bgra_to_i420(&bgra, stride, 7, 5, &mut out).expect("valid input");
    let (y, chroma) = out.split_at(width * height);
    let (cw, ch) = (width.div_ceil(2), height.div_ceil(2));
    let (u, v) = chroma.split_at(cw * ch);
    let pixel = |col: usize, row: usize| {
        let p = &bgra[row * stride + col * 4..];
        (f64::from(p[2]), f64::from(p[1]), f64::from(p[0]))
    };
    for row in 0..height {
        for col in 0..width {
            let (r, g, b) = pixel(col, row);
            let expected = bt709(r, g, b).0;
            let got = f64::from(y[row * width + col]);
            assert!(
                (got - expected).abs() <= 1.0,
                "Y at {col},{row}: {got} for {expected}"
            );
        }
    }
    for row in 0..ch {
        for col in 0..cw {
            // The mean of the block, of what there is of it.
            let (mut r, mut g, mut b, mut count) = (0.0, 0.0, 0.0, 0.0);
            for (c, w) in [
                (col * 2, row * 2),
                (col * 2 + 1, row * 2),
                (col * 2, row * 2 + 1),
                (col * 2 + 1, row * 2 + 1),
            ] {
                if c < width && w < height {
                    let (pr, pg, pb) = pixel(c, w);
                    r += pr;
                    g += pg;
                    b += pb;
                    count += 1.0;
                }
            }
            let (_, eu, ev) = bt709(r / count, g / count, b / count);
            let (gu, gv) = (f64::from(u[row * cw + col]), f64::from(v[row * cw + col]));
            assert!((gu - eu).abs() <= 1.5, "U at {col},{row}: {gu} for {eu}");
            assert!((gv - ev).abs() <= 1.5, "V at {col},{row}: {gv} for {ev}");
        }
    }
    // The corners of the range, and the primaries: what a viewer's BT.709
    // conversion turns back into the same colours.
    for (r, g, b, ey, eu, ev) in [
        (0, 0, 0, 16, 128, 128),
        (255, 255, 255, 235, 128, 128),
        (255, 0, 0, 63, 102, 240),
        (0, 255, 0, 172, 42, 26),
        (0, 0, 255, 32, 240, 118),
    ] {
        let pixel = [b, g, r, 255];
        let mut out = vec![0; i420_len(1, 1)];
        bgra_to_i420(&pixel, 4, 1, 1, &mut out).expect("valid input");
        assert_eq!(out, [ey, eu, ev], "for red {r}, green {g}, blue {b}");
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
