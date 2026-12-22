//! The VideoToolbox encoder on macOS. What it makes is decoded again, by
//! OpenH264 for H.264 and by the hardware for both codecs, and compared with
//! the pictures that went in.
//!
//! These run in the usual tests: they open no window and ask the user for
//! nothing. A machine without a hardware encoder (most virtual ones) says so
//! and passes over them.

#![cfg(all(target_os = "macos", feature = "software-h264"))]

use std::time::{Duration, Instant};

use parties_encdec::backends::openh264::OpenH264Decoder;
use parties_encdec::backends::video_toolbox::{
    CoreVideoBuffer, VideoToolboxDecoder, VideoToolboxEncoder, hardware_decodes,
};
use parties_encdec::bitstream::annexb::parameter_sets;
use parties_encdec::{
    Backend, Codec, CreateError, DecoderConfig, DrawingCard, EncodeError, EncodedFrame,
    EncoderConfig, GpuFrame, I420Frame, NativeHandle, Nv12Frame, Nv12Pool, PixelBuffer,
    PixelFormat, Registry, Surface, SurfaceLayout, VideoDecoder, VideoEncoder,
};

const CODECS: [Codec; 2] = [Codec::H264, Codec::H265];

fn config(width: u32, height: u32, codec: Codec, bitrate: u32) -> EncoderConfig {
    EncoderConfig {
        fps: 30,
        bitrate,
        preferred_codec: codec,
        ..EncoderConfig::new(width, height)
    }
    .normalized()
    .expect("a valid configuration")
}

/// The encoder, or `None`, said, where the machine has none.
fn encoder(config: &EncoderConfig, codec: Codec) -> Option<VideoToolboxEncoder> {
    match VideoToolboxEncoder::new(config, codec) {
        Ok(encoder) => Some(encoder),
        Err(CreateError::Backend(error)) => {
            // Where the hardware decodes nothing there is none at all; where
            // it does, a refusal is a mistake of ours.
            assert!(!hardware_decodes(codec), "{codec}: {error}");
            println!("this machine does not encode {codec} in hardware ({error}): not tested");
            None
        }
        Err(error) => panic!("{codec}: {error}"),
    }
}

/// Smooth shapes that move with `t`, with colours that differ from place to
/// place.
fn picture(width: u32, height: u32, t: usize) -> I420Frame {
    let (w, h) = (width as usize, height as usize);
    let (cw, ch) = (w.div_ceil(2), h.div_ceil(2));
    let wave = |at: usize, length: usize| {
        let angle = (at + t * 2) as f64 / length as f64 * core::f64::consts::TAU;
        angle.sin()
    };
    let plane = |w: usize, h: usize, value: &dyn Fn(usize, usize) -> f64| -> Vec<u8> {
        (0..h)
            .flat_map(|row| (0..w).map(move |column| (column, row)))
            .map(|(column, row)| value(column, row).round() as u8)
            .collect()
    };
    let y = plane(w, h, &|column, row| {
        120.0 + 50.0 * wave(column, 160) + 40.0 * wave(row, 120)
    });
    let u = plane(cw, ch, &|column, _| 128.0 + 60.0 * wave(column, 200));
    let v = plane(cw, ch, &|_, row| 128.0 + 60.0 * wave(row, 200));
    I420Frame::from_planes(width, height, &y, w, &u, &v, cw).expect("a valid picture")
}

/// Noise that no encoder can make small, another one for every `t`.
fn noise(width: u32, height: u32, t: usize) -> I420Frame {
    let mut state = 0x9E37_79B9_7F4A_7C15_u64 ^ (t as u64 + 1).wrapping_mul(0xD134_2543_DE82_EF95);
    let mut plane = |samples: usize| -> Vec<u8> {
        (0..samples)
            .map(|_| {
                state ^= state << 13;
                state ^= state >> 7;
                state ^= state << 17;
                16 + (state >> 32) as u8 % 200
            })
            .collect()
    };
    let (w, cw) = (width as usize, width.div_ceil(2) as usize);
    let (y, u, v) = (
        plane(w * height as usize),
        plane(cw * height.div_ceil(2) as usize),
        plane(cw * height.div_ceil(2) as usize),
    );
    I420Frame::from_planes(width, height, &y, w, &u, &v, cw).expect("a valid picture")
}

/// `frame` in NV12.
fn nv12(frame: &I420Frame, width: u32, height: u32) -> Nv12Frame {
    let (w, cw) = (width as usize, width.div_ceil(2) as usize);
    let uv: Vec<u8> = frame
        .u()
        .iter()
        .zip(frame.v())
        .flat_map(|(u, v)| [*u, *v])
        .collect();
    Nv12Frame::copy_rows(
        &Nv12Pool::new(1),
        width,
        height,
        |row| frame.y().get(row as usize * w..),
        |row| uv.get(row as usize * cw * 2..),
    )
    .expect("a valid picture")
}

/// The samples of a decoded picture, wherever it is.
fn samples(picture: &GpuFrame) -> I420Frame {
    match &picture.surface {
        Surface::I420(planes) => planes.clone(),
        Surface::Nv12(planes) => planes.to_i420().expect("I420"),
        other => panic!("not asked for: {}", other.kind()),
    }
}

/// The mean difference between the samples of the first `width` by `height`
/// pixels, for each plane.
fn difference(got: &GpuFrame, wanted: &I420Frame, width: u32, height: u32) -> [f64; 3] {
    let planes = samples(got);
    let mean = |got: &[u8], stride: u32, wanted: &[u8], width: u32, height: u32| {
        let (mut sum, stride, width) = (0_u64, stride as usize, width as usize);
        for row in 0..height as usize {
            let (got, wanted) = (&got[row * stride..], &wanted[row * width..]);
            sum += got
                .iter()
                .zip(&wanted[..width])
                .map(|(a, b)| u64::from(a.abs_diff(*b)))
                .sum::<u64>();
        }
        sum as f64 / (width as f64 * f64::from(height))
    };
    let (half, half_width, half_height) =
        (got.width.div_ceil(2), width.div_ceil(2), height.div_ceil(2));
    [
        mean(planes.y(), got.width, wanted.y(), width, height),
        mean(planes.u(), half, wanted.u(), half_width, half_height),
        mean(planes.v(), half, wanted.v(), half_width, half_height),
    ]
}

/// Everything here that decodes `codec`.
fn decoders(codec: Codec) -> Vec<Box<dyn VideoDecoder>> {
    let config = DecoderConfig::new(codec);
    let mut all: Vec<Box<dyn VideoDecoder>> = Vec::new();
    if codec == Codec::H264 {
        all.push(Box::new(OpenH264Decoder::new(&config).expect("OpenH264")));
    }
    if hardware_decodes(codec) {
        all.push(Box::new(
            VideoToolboxDecoder::new(&config).expect("VideoToolbox"),
        ));
    }
    all
}

#[test]
fn what_is_encoded_is_decoded_to_the_same_pictures() {
    // 1366 is no multiple of 16; 641 by 361 is odd and rounded up.
    for (width, height) in [(320, 180), (641, 361), (1366, 768), (1920, 1080)] {
        for codec in CODECS {
            let config = config(width, height, codec, 12_000_000);
            let Some(mut encoder) = encoder(&config, codec) else {
                continue;
            };
            let info = encoder.info();
            assert_eq!((info.backend, info.codec), (Backend::VideoToolbox, codec));
            assert_eq!((info.width, info.height), (config.width, config.height));
            let mut decoders = decoders(codec);
            for index in 0..6 {
                let what = format!("{codec} {width}x{height}, frame {index}");
                let source = picture(width, height, index);
                let timestamp = 1_000 + index as i64;
                // Both layouts of memory, in turn.
                let frame = if index % 2 == 0 {
                    GpuFrame::from_i420(source.clone(), timestamp)
                } else {
                    GpuFrame::from_nv12(nv12(&source, width, height), timestamp)
                };
                let unit = encoder
                    .encode(&frame, false)
                    .unwrap_or_else(|error| panic!("{what}: {error}"))
                    .unwrap_or_else(|| panic!("{what}: no access unit"));
                assert_eq!((unit.codec, unit.timestamp), (codec, timestamp), "{what}");
                assert_eq!(unit.keyframe, index == 0, "{what}");
                // Who joins starts at a keyframe and needs what describes
                // the stream in it.
                assert_eq!(
                    parameter_sets(codec, &unit.data).is_some(),
                    unit.keyframe,
                    "{what}"
                );
                for decoder in &mut decoders {
                    let by = decoder.info().backend;
                    let got = decoder
                        .decode(&unit)
                        .unwrap_or_else(|error| panic!("{what}, {by}: {error}"))
                        .unwrap_or_else(|| panic!("{what}, {by}: held back"));
                    assert_eq!(
                        (got.width, got.height),
                        (config.width, config.height),
                        "{what}"
                    );
                    let difference = difference(&got, &source, width, height);
                    assert!(
                        difference.iter().all(|mean| *mean < 3.0),
                        "{what}, {by}: {difference:?}"
                    );
                }
            }
        }
    }
}

#[test]
fn a_keyframe_comes_when_it_is_asked_for() {
    for codec in CODECS {
        let Some(mut encoder) = encoder(&config(640, 360, codec, 2_000_000), codec) else {
            continue;
        };
        let units: Vec<EncodedFrame> = (0..12)
            .map(|index| {
                let frame = GpuFrame::from_i420(picture(640, 360, index), index as i64);
                encoder
                    .encode(&frame, index == 7)
                    .expect("encodes")
                    .expect("an access unit")
            })
            .collect();
        let keyframes: Vec<usize> = (0..units.len())
            .filter(|index| units[*index].keyframe)
            .collect();
        assert_eq!(keyframes, [0, 7], "{codec}");
        // A viewer that begins there sees the picture.
        for mut decoder in decoders(codec) {
            for (index, unit) in units.iter().enumerate().skip(7) {
                let got = decoder.decode(unit).expect("decodes").expect("a picture");
                let difference = difference(&got, &picture(640, 360, index), 640, 360);
                assert!(
                    difference.iter().all(|mean| *mean < 4.0),
                    "{codec}, frame {index}: {difference:?}"
                );
            }
        }
    }
}

/// What came out in the seconds after the first one, as a share of the
/// bitrate, and how many frames were left out in them.
fn in_real_time(
    encoder: &mut VideoToolboxEncoder,
    pictures: &[I420Frame],
    bitrate: u32,
) -> (f64, usize) {
    encoder.set_bitrate(bitrate);
    let mut next = Instant::now();
    let (mut bytes, mut left_out) = (0, 0);
    for index in 0..120 {
        std::thread::sleep(next.saturating_duration_since(Instant::now()));
        next += Duration::from_nanos(33_333_333);
        let source = pictures[index % pictures.len()].clone();
        let unit = encoder
            .encode(&GpuFrame::from_i420(source, index as i64), false)
            .expect("encodes");
        if index >= 30 {
            bytes += unit.as_ref().map_or(0, |unit| unit.data.len());
            left_out += usize::from(unit.is_none());
        }
    }
    (bytes as f64 * 8.0 / 3.0 / f64::from(bitrate), left_out)
}

/// Real time, for the rate control counts real seconds: fine grain that
/// moves takes the rate it is given, before and after it is lowered, and
/// loses no frame. Noise no encoder can make small is held at the rate too,
/// with fewer frames.
#[test]
fn the_bitrate_is_kept_and_follows_a_change() {
    let grain: Vec<I420Frame> = (0..30)
        .map(|t| {
            let (smooth, rough) = (picture(1280, 720, t * 3), noise(1280, 720, t));
            let y: Vec<u8> = smooth
                .y()
                .iter()
                .zip(rough.y())
                .map(|(smooth, rough)| smooth - 8 + rough % 17)
                .collect();
            I420Frame::from_planes(1280, 720, &y, 1280, smooth.u(), smooth.v(), 640)
                .expect("a valid picture")
        })
        .collect();
    let rough: Vec<I420Frame> = (0..8).map(|t| noise(1280, 720, t)).collect();
    std::thread::scope(|scope| {
        for codec in CODECS {
            let (grain, rough) = (&grain, &rough);
            scope.spawn(move || {
                let Some(mut encoder) = encoder(&config(1280, 720, codec, 12_000_000), codec)
                else {
                    return;
                };
                for bitrate in [12_000_000, 5_000_000] {
                    let (rate, left_out) = in_real_time(&mut encoder, grain, bitrate);
                    println!("{codec}, grain at {bitrate}: {rate:.2}, {left_out} left out");
                    assert!(
                        (0.5..1.25).contains(&rate),
                        "{codec} at {bitrate}: {rate:.2}"
                    );
                    assert_eq!(left_out, 0, "{codec} at {bitrate}");
                }
                let (rate, left_out) = in_real_time(&mut encoder, rough, 5_000_000);
                println!("{codec}, noise: {rate:.2}, {left_out} left out");
                assert!(rate < 1.6, "{codec}, noise: {rate:.2}");
            });
        }
    });
}

/// A buffer of the system goes in without a copy, as the capture gives it.
#[test]
fn a_buffer_of_the_system_is_encoded_where_it_is() {
    for codec in CODECS {
        let (width, height) = (1280, 720);
        let config = config(width, height, codec, 8_000_000);
        let (Some(mut first), Some(mut second)) =
            (encoder(&config, codec), encoder(&config, codec))
        else {
            continue;
        };
        if !hardware_decodes(codec) {
            continue;
        }
        let mut on_card = VideoToolboxDecoder::new(&DecoderConfig {
            card: Some(DrawingCard::new((0, 0), true)),
            ..DecoderConfig::new(codec)
        })
        .expect("the decoder");
        let mut decoder = VideoToolboxDecoder::new(&DecoderConfig::new(codec)).expect("a decoder");
        for index in 0..3 {
            let source = picture(width, height, index);
            let unit = first
                .encode(&GpuFrame::from_i420(source.clone(), 5), false)
                .expect("encodes")
                .expect("an access unit");
            let buffer = on_card.decode(&unit).expect("decodes").expect("a picture");
            assert!(matches!(buffer.surface, Surface::PixelBuffer(_)));
            let again = second
                .encode(&buffer, false)
                .expect("encodes")
                .expect("an access unit");
            let got = decoder.decode(&again).expect("decodes").expect("a picture");
            let difference = difference(&got, &source, width, height);
            assert!(
                difference.iter().all(|mean| *mean < 4.0),
                "{codec}, frame {index}: {difference:?}"
            );
        }
    }
}

#[test]
fn what_the_encoder_cannot_take_is_refused_and_the_next_frame_goes_on() {
    for codec in CODECS {
        let Some(mut encoder) = encoder(&config(640, 360, codec, 2_000_000), codec) else {
            continue;
        };
        assert!(matches!(
            encoder.encode(&GpuFrame::from_i420(picture(320, 180, 0), 0), false),
            Err(EncodeError::FrameSize {
                expected_width: 640,
                expected_height: 360,
                width: 320,
                height: 180,
                ..
            })
        ));
        // A handle that holds something else than a buffer of the system.
        let mut foreign = GpuFrame::from_i420(picture(640, 360, 0), 0);
        foreign.surface = Surface::PixelBuffer(PixelBuffer {
            buffer: NativeHandle::new(7_u32),
            layout: SurfaceLayout::uncropped(640, 360, PixelFormat::Nv12),
        });
        let Surface::PixelBuffer(buffer) = &foreign.surface else {
            unreachable!()
        };
        assert!(buffer.buffer.downcast_ref::<CoreVideoBuffer>().is_none());
        assert!(matches!(
            encoder.encode(&foreign, true),
            Err(EncodeError::UnsupportedSurface { .. })
        ));
        let unit = encoder
            .encode(&GpuFrame::from_i420(picture(640, 360, 0), 0), false)
            .expect("encodes")
            .expect("an access unit");
        assert!(unit.keyframe, "{codec}: the first unit that comes out");
    }
    assert!(matches!(
        VideoToolboxEncoder::new(&config(640, 360, Codec::Av1, 2_000_000), Codec::Av1),
        Err(CreateError::UnsupportedCodec { .. })
    ));
}

/// Who asks for AV1 gets the next codec of the hardware, and a machine
/// without any gets OpenH264.
#[test]
fn the_registry_takes_the_hardware_first() {
    let config = config(1280, 720, Codec::Av1, 4_000_000);
    let made = Registry::with_builtin()
        .create_encoder(&config)
        .expect("an encoder");
    let expected = if encoder(&config, Codec::H265).is_some() {
        (Backend::VideoToolbox, Codec::H265)
    } else if encoder(&config, Codec::H264).is_some() {
        (Backend::VideoToolbox, Codec::H264)
    } else {
        (Backend::OpenH264, Codec::H264)
    };
    assert_eq!((made.candidate.backend, made.candidate.codec), expected);
}
