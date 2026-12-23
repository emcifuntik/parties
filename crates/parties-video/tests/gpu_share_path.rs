//! The path of a shared window on the GPU, at the size the owner reported
//! a damaged picture at: a 3840x2088 window under a limit of 1080 lines is
//! scaled to 1986x1080 by the Direct3D 11 scaler, encoded by NVENC from
//! the scaler's own targets and decoded by NVDEC into memory, as the
//! clients do it.
//!
//! The window is the one of a browser playing a video: a flat dark side
//! bar with a marked left edge, a flat dark strip at the bottom, and a
//! busy picture that moves in the rest and takes every bit of the role's
//! 8 Mbit/s. Once with nothing in the side bar and once with lines of
//! "text" in it.
//!
//! What the owner saw was a fine regular pattern of coloured dots on the
//! flat dark colour at the left and in the bottom left corner. It is the
//! encoder's: with a first pass at quarter resolution and no adaptive
//! quantisation, NVENC left the chroma of flat parts within a block or
//! so of a hard edge or of the busy picture wrong by up to 14 steps, in a
//! pattern that alternates from sample to sample, with the luma exact,
//! and never repaired it while the part stood still (the same values at
//! frame 30 and at frame 900). What is checked:
//!
//! - the scaler writes the flat parts exactly and keeps the mark at the
//!   left edge (it does, and did);
//! - far from anything else ([`DEEP`]), the decoded flat colour is the
//!   one that went in, in all three planes (it is, and was);
//! - between [`NEAR`] and [`DEEP`] pixels from the borders of the flat
//!   parts, no more than [`MAX_NEAR_OFF`] of the chroma samples are off:
//!   this is what the old settings failed;
//! - the mark at the left edge has its colour on average.
//!
//! Ignored: it needs an NVIDIA GPU. No window is opened.
//!
//! ```text
//! cargo test -p parties-video --test gpu_share_path -- --ignored --nocapture
//! ```
//!
//! Ran on an RTX 5090 (2026-12-20).
#![cfg(windows)]

use parties_encdec::backends::d3d11::Readback;
use parties_encdec::backends::nvidia::{NvdecDecoder, NvencEncoder};
use parties_encdec::{
    Codec, D3d11Texture, DecoderConfig, EncoderConfig, GpuFrame, NativeHandle, PixelFormat,
    Surface, SurfaceLayout, VideoDecoder, VideoEncoder,
};
use parties_video::GpuScaler;
use parties_video::sizing::{Scale, encode_size};
use parties_video::source::windows::create_d3d11_device;
use parties_video::source::windows::scaler::D3d11Scaler;
use windows::Win32::Graphics::Direct3D11::{
    D3D11_BIND_RENDER_TARGET, D3D11_BIND_SHADER_RESOURCE, D3D11_SUBRESOURCE_DATA,
    D3D11_TEXTURE2D_DESC, D3D11_USAGE_DEFAULT, ID3D11Device, ID3D11Texture2D,
};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC};

/// The window, and the limit of its height.
const WINDOW: (u32, u32) = (3840, 2088);
const MAX_HEIGHT: u32 = 1080;

/// Blue, green, red of the flat parts, and of the mark at the left edge.
const NAVY: [u8; 3] = [52, 18, 26];
const MARK: [u8; 3] = [0, 0, 255];
/// [`NAVY`] and [`MARK`] as Y, U and V of BT.709 in the studio range.
const NAVY_YUV: [u8; 3] = [35, 142, 130];
const MARK_YUV: [u8; 3] = [63, 102, 240];
/// The width of the mark, in pixels of the window.
const MARK_WIDTH: usize = 16;

/// How far from anything that is not the flat colour a sample is "deep"
/// in it, and how far it is "near" its border, in pixels of the encoded
/// picture. A block of AV1 or H.265 is at most 64 pixels.
const DEEP: usize = 64;
const NEAR: usize = 8;
/// How far a decoded sample may be from what went in.
const TOLERANCE: u8 = 3;
/// How far the mean of the mark may be in each plane. A saturated stripe
/// eight pixels wide is four chroma samples, next to the edge of the
/// picture, and single samples of it are off by up to 18 next to text; a
/// wrong origin or a wrong row length would move the mean by tens.
const MARK_TOLERANCE: f64 = 4.0;
/// The largest share of the chroma samples near a border that may be more
/// than [`TOLERANCE`] off, per codec in the order AV1, H.265, H.264, in
/// any frame from [`FIRST_CHECKED`] on. Measured, without and with text
/// in the side bar:
///
/// | | Quarter pass, no AQ | One pass, spatial AQ |
/// |---|---|---|
/// | AV1 | 2.80 % and 3.31 % | 1.03 % and 1.31 % |
/// | H.265 | 1.05 % and 3.85 % | 0.27 % and 0.57 % |
/// | H.264 | 1.50 % and 2.56 % | 0.09 % and 0.11 % |
///
/// What is left with AV1 does not go away with time either; see
/// `docs/architecture/08-client-design.md`, section 5.2.2.
const MAX_NEAR_OFF: [f64; 3] = [0.02, 0.01, 0.0075];
/// Frames per run, and the first one that is checked: for a second the
/// picture is still being built up from a keyframe of two frame intervals
/// of bits. What is left after that is what stays.
const FRAMES: u32 = 150;
const FIRST_CHECKED: u32 = 60;
const BITRATE: u32 = 8_000_000;

fn hash(mut x: u32) -> u32 {
    x ^= x >> 16;
    x = x.wrapping_mul(0x7feb_352d);
    x ^= x >> 15;
    x = x.wrapping_mul(0x846c_a68b);
    x ^ (x >> 16)
}

/// The window at time `t`, as BGRA; `text`: with lines of light strokes
/// in the side bar.
fn scene(t: u32, text: bool) -> Vec<u8> {
    let (w, h) = (WINDOW.0 as usize, WINDOW.1 as usize);
    let (side, bottom) = (w * 15 / 100, h - h / 10);
    let mut pixels = vec![0_u8; w * h * 4];
    for row in 0..h {
        for col in 0..w {
            let bgr: [u8; 3] = if col < MARK_WIDTH && row < bottom {
                MARK
            } else if col < side || row >= bottom {
                let line =
                    col > 60 && col + 60 < side && row < bottom && row % 88 > 24 && row % 88 < 56;
                let stroke = hash((col as u32 / 4) ^ ((row as u32 / 4) << 14)) & 3 == 0;
                if text && line && stroke {
                    [214, 196, 204]
                } else {
                    NAVY
                }
            } else {
                let x = (col + 14 * t as usize) as u32;
                let y = (row + 6 * t as usize) as u32;
                let cell = hash((x / 12) ^ ((y / 12) << 12) ^ ((t / 2) << 24));
                let fine = hash((x / 2) ^ ((y / 2) << 13) ^ (t << 26));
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

/// A picture as a texture of the kind the capture ring holds.
fn texture(device: &ID3D11Device, pixels: &[u8]) -> ID3D11Texture2D {
    let desc = D3D11_TEXTURE2D_DESC {
        Width: WINDOW.0,
        Height: WINDOW.1,
        MipLevels: 1,
        ArraySize: 1,
        Format: DXGI_FORMAT_B8G8R8A8_UNORM,
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        Usage: D3D11_USAGE_DEFAULT,
        BindFlags: (D3D11_BIND_SHADER_RESOURCE.0 | D3D11_BIND_RENDER_TARGET.0).cast_unsigned(),
        CPUAccessFlags: 0,
        MiscFlags: 0,
    };
    let data = D3D11_SUBRESOURCE_DATA {
        pSysMem: pixels.as_ptr().cast(),
        SysMemPitch: WINDOW.0 * 4,
        SysMemSlicePitch: 0,
    };
    let mut texture = None;
    // SAFETY: a complete description; `data` points to `WINDOW.1` rows of
    // `WINDOW.0 * 4` bytes, which `pixels` holds until after the call;
    // `texture` is valid to write to.
    #[allow(unsafe_code)]
    unsafe { device.CreateTexture2D(&desc, Some(&data), Some(&mut texture)) }
        .unwrap_or_else(|error| panic!("the source texture: {error}"));
    texture.expect("no source texture")
}

/// Where the scaled picture is flat: for every pixel, whether everything
/// within a distance is the flat colour.
struct Flat {
    width: usize,
    height: usize,
    /// How many pixels above and to the left of each are not the flat
    /// colour (a summed-area table, one row and one column larger).
    others: Vec<u32>,
}

impl Flat {
    /// Reads a scaled picture (BGRA rows of `pitch` bytes).
    fn of(data: &[u8], pitch: usize, width: usize, height: usize) -> Self {
        let mut others = vec![0_u32; (width + 1) * (height + 1)];
        for row in 0..height {
            let mut in_row = 0;
            for col in 0..width {
                in_row += u32::from(data[row * pitch + col * 4..][..3] != NAVY);
                others[(row + 1) * (width + 1) + col + 1] =
                    others[row * (width + 1) + col + 1] + in_row;
            }
        }
        Self {
            width,
            height,
            others,
        }
    }

    /// Whether the pixel and everything within `distance` of it is the
    /// flat colour, and inside the picture.
    fn around(&self, col: usize, row: usize, distance: usize) -> bool {
        if col < distance
            || row < distance
            || col + distance >= self.width
            || row + distance >= self.height
        {
            return false;
        }
        let at = |col: usize, row: usize| self.others[row * (self.width + 1) + col];
        let (left, top) = (col - distance, row - distance);
        let (right, bottom) = (col + distance + 1, row + distance + 1);
        at(right, bottom) + at(left, top) == at(right, top) + at(left, bottom)
    }
}

/// The lowest and the highest of every `step`th byte of a block of rows.
fn range(
    data: &[u8],
    stride: usize,
    step: usize,
    cols: core::ops::Range<usize>,
    rows: core::ops::Range<usize>,
) -> (u8, u8) {
    let mut range = (u8::MAX, u8::MIN);
    for row in rows {
        for col in cols.clone() {
            let sample = data[row * stride + col * step];
            range = (range.0.min(sample), range.1.max(sample));
        }
    }
    range
}

/// The mean of every `step`th byte of a block of rows.
fn mean(
    data: &[u8],
    stride: usize,
    step: usize,
    cols: core::ops::Range<usize>,
    rows: core::ops::Range<usize>,
) -> f64 {
    let count = (cols.len() * rows.len()).max(1);
    let sum: u64 = rows
        .flat_map(|row| cols.clone().map(move |col| (row, col)))
        .map(|(row, col)| u64::from(data[row * stride + col * step]))
        .sum();
    sum as f64 / count as f64
}

/// What one decoded picture has of the flat parts.
#[derive(Default)]
struct Damage {
    /// Chroma samples deep in the flat colour, and how many of them are
    /// more than [`TOLERANCE`] off.
    deep: u32,
    deep_off: u32,
    /// The same near its borders (and not deep).
    near: u32,
    near_off: u32,
    /// The largest error of a chroma sample deep in it, and of a luma
    /// sample.
    worst_chroma: u8,
    worst_luma: u8,
}

fn damage(picture: &parties_encdec::Nv12Frame, flat: &Flat) -> Damage {
    let stride = picture.stride();
    let mut damage = Damage::default();
    for row in 0..flat.height / 2 {
        for col in 0..flat.width / 2 {
            if !flat.around(col * 2, row * 2, NEAR) {
                continue;
            }
            let deep = flat.around(col * 2, row * 2, DEEP);
            let u = picture.uv()[row * stride + col * 2];
            let v = picture.uv()[row * stride + col * 2 + 1];
            let error = u.abs_diff(NAVY_YUV[1]).max(v.abs_diff(NAVY_YUV[2]));
            let off = u32::from(error > TOLERANCE);
            if deep {
                damage.deep += 1;
                damage.deep_off += off;
                damage.worst_chroma = damage.worst_chroma.max(error);
                let luma = picture.y()[row * 2 * stride + col * 2].abs_diff(NAVY_YUV[0]);
                damage.worst_luma = damage.worst_luma.max(luma);
            } else {
                damage.near += 1;
                damage.near_off += off;
            }
        }
    }
    damage
}

#[test]
#[ignore = "needs an NVIDIA GPU"]
fn a_window_scaled_to_1986_by_1080_keeps_its_edge_and_its_flat_parts() {
    let (width, height) = encode_size(
        WINDOW.0,
        WINDOW.1,
        Scale::Full,
        Some((u32::from(u16::MAX) - 1, MAX_HEIGHT)),
    );
    assert_eq!((width, height), (1986, 1080), "the size of the report");
    let device = create_d3d11_device().expect("a Direct3D 11 device");
    let mut scaler = D3d11Scaler::new(device.clone()).expect("the scaler");
    let mut readback = Readback::new(&device, width, height).expect("a staging texture");
    let (w, h) = (width as usize, height as usize);
    // The mark, away from its borders.
    let mark_cols = 0..MARK_WIDTH * w / WINDOW.0 as usize - 2;
    let mark_rows = 8..h / 2;

    for text in [false, true] {
        // The capture ring: four textures that go round.
        let ring: Vec<GpuFrame> = (0..4)
            .map(|t| GpuFrame {
                timestamp: 0,
                width: WINDOW.0,
                height: WINDOW.1,
                surface: Surface::D3d11(D3d11Texture {
                    texture: NativeHandle::new(texture(&device, &scene(t, text))),
                    layout: SurfaceLayout::uncropped(WINDOW.0, WINDOW.1, PixelFormat::Bgra8),
                }),
            })
            .collect();
        for (codec, max_near_off) in [Codec::Av1, Codec::H265, Codec::H264]
            .into_iter()
            .zip(MAX_NEAR_OFF)
        {
            let config = EncoderConfig {
                fps: 60,
                bitrate: BITRATE,
                preferred_codec: codec,
                device: Some(NativeHandle::new(device.clone())),
                ..EncoderConfig::new(width, height)
            };
            let mut encoder = NvencEncoder::new(&config, codec).expect("NVENC");
            let mut decoder = NvdecDecoder::new(&DecoderConfig::new(codec)).expect("NVDEC");
            let mut bytes = 0_u64;
            let mut flat: Option<Flat> = None;
            let mut last = Damage::default();
            let mut worst_near_off = 0.0_f64;
            for index in 0..FRAMES {
                let mut input = ring[(index % 4) as usize].clone();
                input.timestamp = i64::from(index) * 166_667;
                let scaled = scaler.scale(&input, width, height).expect("scaled");
                if index % 30 == 29 {
                    let Surface::D3d11(target) = &scaled.surface else {
                        panic!("the scaled frame is not a Direct3D 11 texture");
                    };
                    let target = target
                        .texture
                        .downcast_ref::<ID3D11Texture2D>()
                        .expect("a texture")
                        .clone();
                    readback
                        .read(&target, |data, pitch| {
                            // The scaler writes a flat colour exactly: where
                            // the window is flat for a few pixels around,
                            // the scaled picture is the same colour. And
                            // the mark is at the left edge, from column 0.
                            let scaled_flat = Flat::of(data, pitch, w, h);
                            let side = w * 15 / 100;
                            assert!(
                                scaled_flat.around(side / 2, h - h / 20, h / 20 - 8),
                                "frame {index}: the scaled corner is not the flat colour"
                            );
                            assert!(
                                text || scaled_flat.around(side / 2, h / 2, side / 2 - 16),
                                "frame {index}: the scaled side bar is not the flat colour"
                            );
                            for (channel, mark) in MARK.into_iter().enumerate() {
                                let marked = mark_cols.clone();
                                assert_eq!(
                                    range(&data[channel..], pitch, 4, marked, mark_rows.clone()),
                                    (mark, mark),
                                    "frame {index}: channel {channel} of the scaled left edge"
                                );
                            }
                            flat.get_or_insert(scaled_flat);
                        })
                        .expect("read back");
                }
                let Some(unit) = encoder.encode(&scaled, index == 0).expect("encoded") else {
                    continue;
                };
                bytes += unit.data.len() as u64;
                let Some(picture) = decoder.decode(&unit).expect("decoded") else {
                    continue;
                };
                assert_eq!((picture.width, picture.height), (width, height));
                if index < FIRST_CHECKED {
                    continue;
                }
                let Surface::Nv12(picture) = &picture.surface else {
                    panic!("NVDEC without a render device gives NV12 in memory");
                };
                let flat = flat.as_ref().expect("read back before the first check");
                let found = damage(picture, flat);
                let near_off = f64::from(found.near_off) / f64::from(found.near.max(1));
                worst_near_off = worst_near_off.max(near_off);
                // With text in the side bar nothing is that far from it.
                assert!(text || found.deep > 10_000, "{} deep samples", found.deep);
                assert!(
                    found.deep_off == 0 && found.worst_luma <= TOLERANCE,
                    "{codec:?}, text {text}, frame {index}: {} of {} chroma samples deep in \
                     the flat colour are off, the worst by {}; the worst luma by {}",
                    found.deep_off,
                    found.deep,
                    found.worst_chroma,
                    found.worst_luma
                );
                assert!(
                    near_off <= max_near_off,
                    "{codec:?}, text {text}, frame {index}: {:.2} % of the chroma samples \
                     near the borders of the flat colour are off",
                    near_off * 100.0
                );
                // The mark at the left edge, in all three planes.
                let stride = picture.stride();
                let half = |range: &core::ops::Range<usize>| range.start / 2..range.end / 2;
                let planes = [
                    mean(picture.y(), stride, 1, mark_cols.clone(), mark_rows.clone()),
                    mean(picture.uv(), stride, 2, half(&mark_cols), half(&mark_rows)),
                    mean(
                        &picture.uv()[1..],
                        stride,
                        2,
                        half(&mark_cols),
                        half(&mark_rows),
                    ),
                ];
                for (found, mark) in planes.into_iter().zip(MARK_YUV) {
                    assert!(
                        (found - f64::from(mark)).abs() <= MARK_TOLERANCE,
                        "{codec:?}, text {text}, frame {index}: the left edge is {planes:?} \
                         in Y, U and V on average, {MARK_YUV:?} went in"
                    );
                }
                last = found;
            }
            println!(
                "{codec:?}, text {text}: {} kbit/s of {} asked; at the last frame {} of {} \
                 chroma samples deep in the flat colour off (worst {}), {:.2} % of {} near \
                 its borders (at most {:.2} % since frame {FIRST_CHECKED})",
                bytes * 8 * 60 / u64::from(FRAMES) / 1000,
                BITRATE / 1000,
                last.deep_off,
                last.deep,
                last.worst_chroma,
                f64::from(last.near_off) * 100.0 / f64::from(last.near.max(1)),
                last.near,
                worst_near_off * 100.0
            );
        }
    }
}
