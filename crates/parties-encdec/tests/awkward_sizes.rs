//! NVENC and NVDEC at sizes that are no multiple of anything convenient:
//! what a window scaled into a height limit has (3840x2088 under 1080
//! lines is 1986x1080: even, 2 modulo 4, no multiple of 8, 16 or 64).
//!
//! A picture with marked edges and flat corners goes in as a BGRA texture
//! and what the decoders give back is compared with it, band by band and
//! plane by plane, against BT.709 in the studio range: a column or a row
//! of padding shown, chroma read with the wrong stride or offset, or a
//! matrix that depends on the size, each fails one of the bands.
//!
//! A second test starves the encoder, as a game picture at a role's
//! bitrate limit does, and looks at a flat dark corner: it stays flat.
//!
//! Ignored: they need an NVIDIA GPU. No window is opened.
//!
//! ```text
//! cargo test -p parties-encdec --test awkward_sizes -- --ignored --nocapture
//! ```
//!
//! Ran on an RTX 5090 (2026-12-20): every size and codec within one step
//! of luma and four of chroma; before the streams said their colours, the
//! pictures up to 720 columns came back in BT.601 (red at Y 81 for 63).
#![cfg(windows)]

mod gpu_common;

use gpu_common::{device, frame, in_memory, software_decoder, texture};
use parties_encdec::backends::nvidia::{NvdecDecoder, NvencEncoder};
use parties_encdec::{
    Codec, DecoderConfig, EncodedFrame, EncoderConfig, I420Frame, NativeHandle, VideoDecoder,
    VideoEncoder,
};
use windows::Win32::Graphics::Direct3D11::ID3D11Device;

/// The sizes: the one of the report, the common odd laptop screen, sizes
/// 2 modulo 4 in both directions, one below the width where the driver
/// used to switch matrices, and a small one.
const SIZES: [(u32, u32); 6] = [
    (1986, 1080),
    (1366, 768),
    (1282, 722),
    (854, 480),
    (642, 362),
    (322, 182),
];

/// The width of the marks at the edges, in pixels.
const MARK: usize = 8;

/// Blue, green, red of the flat dark colour of the corners.
const NAVY: [u8; 3] = [52, 18, 26];

/// A BGRA picture with marked edges: red columns at the left, blue ones at
/// the right, green rows at the top, a flat dark block in each bottom
/// corner, and a gradient with a bar that moves with `t` in between.
fn pattern(width: u32, height: u32, t: u32) -> Vec<u8> {
    let (w, h) = (width as usize, height as usize);
    let corner = (w / 6, h / 6);
    let mut pixels = vec![0_u8; w * h * 4];
    for row in 0..h {
        for col in 0..w {
            let bgr: [u8; 3] = if row >= h - corner.1 && (col < corner.0 || col >= w - corner.0) {
                NAVY
            } else if col < MARK {
                [0, 0, 255]
            } else if col >= w - MARK {
                [255, 0, 0]
            } else if row < MARK {
                [0, 255, 0]
            } else if (col + 2 * t as usize) % 256 < 24 && row > h / 2 {
                [235, 235, 235]
            } else {
                [96, 64 + (col * 128 / w) as u8, 64 + (row * 128 / h) as u8]
            };
            let pixel = &mut pixels[(row * w + col) * 4..][..4];
            pixel[..3].copy_from_slice(&bgr);
            pixel[3] = 255;
        }
    }
    pixels
}

/// BT.709 in the studio range: (Y, U, V) of blue, green, red.
fn bt709(b: f64, g: f64, r: f64) -> (f64, f64, f64) {
    (
        16.0 + (46.559 * r + 156.629 * g + 15.812 * b) / 255.0,
        128.0 + (-25.664 * r - 86.336 * g + 112.0 * b) / 255.0,
        128.0 + (112.0 * r - 101.730 * g - 10.270 * b) / 255.0,
    )
}

/// The mean and the largest error of a plane kind over a band.
#[derive(Clone, Copy, Debug, Default)]
struct BandError {
    luma_mean: f64,
    luma_max: f64,
    chroma_mean: f64,
    chroma_max: f64,
}

/// The error of `decoded` against `source` over the columns `cols` and the
/// rows `rows` (in luma pixels): luma per pixel, chroma per sample against
/// the mean of its 2x2 block.
fn band_error(
    source: &[u8],
    decoded: &I420Frame,
    cols: core::ops::Range<usize>,
    rows: core::ops::Range<usize>,
) -> BandError {
    let (w, h) = (decoded.width() as usize, decoded.height() as usize);
    let cw = decoded.chroma_width() as usize;
    let at = |col: usize, row: usize| {
        let p = &source[(row * w + col) * 4..][..3];
        bt709(f64::from(p[0]), f64::from(p[1]), f64::from(p[2]))
    };
    let mut error = BandError::default();
    let (mut luma, mut chroma) = (0_u32, 0_u32);
    for row in rows {
        for col in cols.clone() {
            let dy = (f64::from(decoded.y()[row * w + col]) - at(col, row).0).abs();
            error.luma_mean += dy;
            error.luma_max = error.luma_max.max(dy);
            luma += 1;
            if row % 2 == 0 && col % 2 == 0 && row + 1 < h && col + 1 < w {
                let block = [
                    at(col, row),
                    at(col + 1, row),
                    at(col, row + 1),
                    at(col + 1, row + 1),
                ];
                let u = block.iter().map(|yuv| yuv.1).sum::<f64>() / 4.0;
                let v = block.iter().map(|yuv| yuv.2).sum::<f64>() / 4.0;
                let du = (f64::from(decoded.u()[(row / 2) * cw + col / 2]) - u).abs();
                let dv = (f64::from(decoded.v()[(row / 2) * cw + col / 2]) - v).abs();
                error.chroma_mean += du + dv;
                error.chroma_max = error.chroma_max.max(du).max(dv);
                chroma += 2;
            }
        }
    }
    error.luma_mean /= f64::from(luma.max(1));
    error.chroma_mean /= f64::from(chroma.max(1));
    error
}

fn encoder(
    device: &ID3D11Device,
    codec: Codec,
    (width, height): (u32, u32),
    bitrate: u32,
) -> NvencEncoder {
    let config = EncoderConfig {
        fps: 60,
        bitrate,
        preferred_codec: codec,
        device: Some(NativeHandle::new(device.clone())),
        ..EncoderConfig::new(width, height)
    };
    NvencEncoder::new(&config, codec).expect("NVENC")
}

/// Checks the last picture `decoder` makes of `units` against `source`.
fn check(
    what: &str,
    decoder: &mut dyn VideoDecoder,
    units: &[EncodedFrame],
    source: &[u8],
    (width, height): (u32, u32),
) {
    let mut last = None;
    for unit in units {
        if let Some(picture) = decoder
            .decode(unit)
            .unwrap_or_else(|error| panic!("{what}: {error}"))
        {
            last = Some(picture);
        }
    }
    let picture = last.unwrap_or_else(|| panic!("{what}: no picture"));
    assert_eq!(
        (picture.width, picture.height),
        (width, height),
        "{what}: the picture has the size that was encoded"
    );
    let decoded = in_memory(&picture.surface);
    let (w, h) = (width as usize, height as usize);
    let corner = (w / 6, h / 6);
    // Away from the marks' borders by two pixels: a border is a step the
    // codec may soften.
    let bands = [
        ("the left mark", 0..MARK - 2, MARK + 2..h - corner.1 - 2),
        ("the columns after it", MARK + 2..32, MARK + 2..h / 2),
        ("the body", 32..w - 32, MARK + 2..h / 2),
        (
            "the right mark",
            w - MARK + 2..w,
            MARK + 2..h - corner.1 - 2,
        ),
        ("the top mark", MARK + 2..w - MARK - 2, 0..MARK - 2),
        ("the bottom rows", corner.0 + 2..w - corner.0 - 2, h - 8..h),
        (
            "the bottom left corner",
            0..corner.0 - 2,
            h - corner.1 + 2..h,
        ),
        (
            "the bottom right corner",
            w - corner.0 + 2..w,
            h - corner.1 + 2..h,
        ),
    ];
    for (name, cols, rows) in bands {
        // The bar moves through the lower half: the bottom rows are
        // compared outside it.
        let error = band_error(source, &decoded, cols, rows);
        println!("{what}: {name}: {error:?}");
        if name == "the bottom rows" {
            continue;
        }
        assert!(
            error.luma_mean <= 1.5 && error.chroma_mean <= 1.5,
            "{what}: {name} is not the picture that went in: {error:?}"
        );
        assert!(
            error.luma_max <= 6.0 && error.chroma_max <= 8.0,
            "{what}: {name} has pixels that are not the picture's: {error:?}"
        );
    }
}

#[test]
#[ignore = "needs an NVIDIA GPU"]
fn the_edges_and_the_colours_survive_awkward_sizes() {
    let device = device();
    for codec in [Codec::Av1, Codec::H265, Codec::H264] {
        for (width, height) in SIZES {
            let mut encoder = encoder(&device, codec, (width, height), 20_000_000);
            let frames = 6;
            let units: Vec<EncodedFrame> = (0..frames)
                .filter_map(|index| {
                    let pixels = pattern(width, height, index);
                    let input = frame(
                        texture(&device, width, height, &pixels),
                        width,
                        height,
                        index,
                    );
                    encoder.encode(&input, index == 0).expect("encoded")
                })
                .collect();
            assert_eq!(units.len(), frames as usize, "a unit per frame");
            let source = pattern(width, height, frames - 1);
            let what = format!("{codec:?} {width}x{height}");
            let mut hardware = NvdecDecoder::new(&DecoderConfig::new(codec)).expect("NVDEC");
            check(
                &format!("{what}, NVDEC"),
                &mut hardware,
                &units,
                &source,
                (width, height),
            );
            // The software AV1 decoder gives a picture per unit, as NVDEC
            // does; the H.264 one holds one back, and there is none of
            // H.265.
            if codec == Codec::Av1
                && let Some(mut software) = software_decoder(codec)
            {
                check(
                    &format!("{what}, in software"),
                    software.as_mut(),
                    &units,
                    &source,
                    (width, height),
                );
            }
        }
    }
}

fn hash(mut x: u32) -> u32 {
    x ^= x >> 16;
    x = x.wrapping_mul(0x7feb_352d);
    x ^= x >> 15;
    x = x.wrapping_mul(0x846c_a68b);
    x ^ (x >> 16)
}

/// A window as a browser shows a video: a flat dark side bar at the left
/// and a flat dark strip at the bottom, and a busy picture that moves in
/// the rest.
fn scene(width: u32, height: u32, t: u32) -> Vec<u8> {
    let (w, h) = (width as usize, height as usize);
    let (side, bottom) = (w * 15 / 100, h - h / 10);
    let mut pixels = vec![0_u8; w * h * 4];
    for row in 0..h {
        for col in 0..w {
            let bgr: [u8; 3] = if col < side || row >= bottom {
                NAVY
            } else {
                let x = (col + 7 * t as usize) as u32;
                let y = (row + 3 * t as usize) as u32;
                let cell = hash((x / 6) ^ ((y / 6) << 12) ^ ((t / 2) << 24));
                let fine = hash(x ^ (y << 13) ^ (t << 26));
                [
                    (cell & 0xff) as u8 / 2 + (fine & 0x3f) as u8,
                    ((cell >> 8) & 0xff) as u8 / 2 + ((fine >> 8) & 0x3f) as u8,
                    ((cell >> 16) & 0xff) as u8 / 2 + ((fine >> 16) & 0x3f) as u8,
                ]
            };
            let pixel = &mut pixels[(row * w + col) * 4..][..4];
            pixel[..3].copy_from_slice(&bgr);
            pixel[3] = 255;
        }
    }
    pixels
}

/// The lowest and the highest sample of a plane over a block.
fn range(
    plane: &[u8],
    stride: usize,
    cols: core::ops::Range<usize>,
    rows: core::ops::Range<usize>,
) -> (u8, u8) {
    let mut range = (u8::MAX, u8::MIN);
    for row in rows {
        for &sample in &plane[row * stride..][cols.clone()] {
            range = (range.0.min(sample), range.1.max(sample));
        }
    }
    range
}

/// The share the owner reported: 1986x1080 at a role's 8 Mbit/s, a moving
/// picture that takes every bit there is, and a flat dark corner. A block
/// (64 pixels) away from the picture the corner comes out as flat as it
/// went in, in all three planes. Nearer to it the chroma of single samples
/// is off by more under a starved encoder; how many of them is what
/// `parties-video`'s `gpu_share_path` test bounds.
#[test]
#[ignore = "needs an NVIDIA GPU"]
fn a_flat_dark_corner_stays_flat_under_a_starved_encoder() {
    let (width, height) = (1986_u32, 1080_u32);
    let frames = 90_u32;
    let device = device();
    // The pictures are made once and go round: making one takes longer
    // than encoding it.
    let ring: Vec<_> = (0..12)
        .map(|t| texture(&device, width, height, &scene(width, height, t)))
        .collect();
    let (y, u, v) = bt709(f64::from(NAVY[0]), f64::from(NAVY[1]), f64::from(NAVY[2]));
    for codec in [Codec::Av1, Codec::H265] {
        let mut encoder = encoder(&device, codec, (width, height), 8_000_000);
        let mut decoder = NvdecDecoder::new(&DecoderConfig::new(codec)).expect("NVDEC");
        let (w, h) = (width as usize, height as usize);
        let cols = 16..w * 15 / 100 - 64;
        let rows = h - h / 10 + 64..h - 8;
        let mut bytes = 0_u64;
        for index in 0..frames {
            let input = frame(ring[(index % 12) as usize].clone(), width, height, index);
            let Some(unit) = encoder.encode(&input, index == 0).expect("encoded") else {
                continue;
            };
            bytes += unit.data.len() as u64;
            let Some(picture) = decoder.decode(&unit).expect("decoded") else {
                continue;
            };
            // The first pictures are still being built up.
            if index < 30 {
                continue;
            }
            let picture = in_memory(&picture.surface);
            let cw = picture.chroma_width() as usize;
            let chroma = (cols.start / 2..cols.end / 2, rows.start / 2..rows.end / 2);
            let planes = [
                ("Y", range(picture.y(), w, cols.clone(), rows.clone()), y),
                (
                    "U",
                    range(picture.u(), cw, chroma.0.clone(), chroma.1.clone()),
                    u,
                ),
                ("V", range(picture.v(), cw, chroma.0, chroma.1), v),
            ];
            for (name, (low, high), flat) in planes {
                assert!(
                    (f64::from(low) - flat).abs() <= 3.0 && (f64::from(high) - flat).abs() <= 3.0,
                    "{codec:?} frame {index}: {name} of the flat corner is {low} to {high}, \
                     {flat:.0} went in"
                );
            }
        }
        println!(
            "{codec:?}: {} kbit/s of 8000 asked",
            bytes * 8 * 60 / u64::from(frames) / 1000
        );
    }
}
