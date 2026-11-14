//! The software H.264 backend (`backends::openh264`) on synthetic pictures
//! made in the test: encoded, decoded back and compared by PSNR, across
//! sizes, a scene cut, a bitrate change and forced keyframes; and the
//! decoder fed broken streams. The C++ backend has no tests of its own;
//! these are written from its behaviour and from the requirements its
//! comments state.

#![cfg(feature = "software-h264")]

use parties_encdec::backends::openh264::{
    BitrateOption, MAX_ENCODE_LONG_SIDE, OpenH264Decoder, OpenH264DecoderFactory, OpenH264Encoder,
    OpenH264EncoderFactory, bitrate_update_order, decoding_state_error, restart_before,
    supports_encode_size,
};
use parties_encdec::bitstream::annexb::{h264_nal_type, nal_units, parameter_sets};
use parties_encdec::{
    Backend, Codec, CodecSet, CreateError, D3d11Texture, DecodeError, DecodeRecovery,
    DecoderConfig, EncodeError, EncodedFrame, EncoderConfig, GpuFrame, I420Frame, NativeHandle,
    PixelFormat, Platform, Registry, Surface, SurfaceKind, SurfaceLayout, VideoDecoder,
    VideoEncoder,
};

/// A picture of `width` by `height`: a diagonal gradient that moves with
/// `t`, a bright box that slides across it, and chroma that drifts. After
/// a scene cut (`scene == 1`) the content is entirely different: vertical
/// bands and a dark disc.
fn picture(width: u32, height: u32, t: u32, scene: u32) -> I420Frame {
    let (w, h) = (width as usize, height as usize);
    let (cw, ch) = (w.div_ceil(2), h.div_ceil(2));
    let mut y = vec![0_u8; w * h];
    for row in 0..h {
        for col in 0..w {
            let value = if scene == 0 {
                let base = (col + row + 3 * t as usize) % 512;
                let ramp = if base < 256 { base } else { 511 - base };
                let in_box = (col + 4 * t as usize) % w < w / 5 && row > h / 3 && row < h / 2;
                if in_box { 235 } else { 16 + ramp * 200 / 255 }
            } else {
                let band = (col / 24 + t as usize / 4) % 2;
                let (dx, dy) = (
                    col as i64 - (w / 2) as i64,
                    row as i64 - (h / 2) as i64 - i64::from(t),
                );
                let radius = (h / 4) as i64;
                if dx * dx + dy * dy < radius * radius {
                    30
                } else if band == 0 {
                    180
                } else {
                    90
                }
            };
            y[row * w + col] = value as u8;
        }
    }
    let mut u = vec![0_u8; cw * ch];
    let mut v = vec![0_u8; cw * ch];
    for row in 0..ch {
        for col in 0..cw {
            u[row * cw + col] = (96 + (col + t as usize) % 64 + 32 * scene as usize) as u8;
            v[row * cw + col] = (160 - (row + t as usize) % 64) as u8;
        }
    }
    I420Frame::from_planes(width, height, &y, w, &u, &v, cw).expect("a valid picture")
}

/// The PSNR of the luma of `decoded` against `source`, over the visible
/// area of `source` (a padded picture decodes to its padded size).
fn psnr(source: &I420Frame, decoded: &I420Frame) -> f64 {
    let (w, h) = (source.width() as usize, source.height() as usize);
    let dw = decoded.width() as usize;
    assert!(decoded.width() >= source.width() && decoded.height() >= source.height());
    let mut squared = 0_f64;
    for row in 0..h {
        for col in 0..w {
            let a = f64::from(source.y()[row * w + col]);
            let b = f64::from(decoded.y()[row * dw + col]);
            squared += (a - b) * (a - b);
        }
    }
    let mse = squared / (w * h) as f64;
    if mse == 0.0 {
        return 99.0;
    }
    10.0 * (255.0 * 255.0 / mse).log10()
}

fn config(width: u32, height: u32, bitrate: u32) -> EncoderConfig {
    EncoderConfig {
        fps: 30,
        bitrate,
        preferred_codec: Codec::H264,
        ..EncoderConfig::new(width, height)
    }
}

fn decoder() -> OpenH264Decoder {
    OpenH264Decoder::new(&DecoderConfig::new(Codec::H264)).expect("the decoder starts")
}

/// 100 ns per tick, 30 frames per second.
fn timestamp(index: u32) -> i64 {
    i64::from(index) * 333_333
}

fn decode_one(decoder: &mut OpenH264Decoder, frame: &EncodedFrame) -> I420Frame {
    let picture = decoder
        .decode(frame)
        .expect("the frame decodes")
        .expect("a picture per access unit");
    assert_eq!(picture.timestamp, frame.timestamp);
    picture.as_i420().expect("a picture in memory").clone()
}

/// Encodes `frames` pictures (a scene cut at the middle) and decodes every
/// access unit as it comes, checking the PSNR of each against `floor`.
fn round_trip(width: u32, height: u32, bitrate: u32, frames: u32, floor: f64) {
    let mut encoder = OpenH264Encoder::new(&config(width, height, bitrate)).expect("the encoder");
    let info = encoder.info();
    assert_eq!((info.backend, info.codec), (Backend::OpenH264, Codec::H264));
    assert_eq!(
        (info.width, info.height),
        (width.next_multiple_of(2), height.next_multiple_of(2))
    );
    let mut decoder = decoder();
    let mut worst = f64::INFINITY;
    let mut decoded = 0;
    for index in 0..frames {
        let scene = u32::from(index >= frames / 2);
        let source = picture(width, height, index, scene);
        let frame = GpuFrame::from_i420(source.clone(), timestamp(index));
        let Some(encoded) = encoder.encode(&frame, false).expect("the frame encodes") else {
            continue;
        };
        assert_eq!(encoded.codec, Codec::H264);
        assert_eq!(encoded.timestamp, timestamp(index));
        if index == 0 {
            assert!(encoded.keyframe, "the stream starts with a keyframe");
        }
        let picture = decode_one(&mut decoder, &encoded);
        assert_eq!(
            (picture.width(), picture.height()),
            (info.width, info.height),
            "the decoder outputs the encoded size"
        );
        worst = worst.min(psnr(&source, &picture));
        decoded += 1;
    }
    assert!(
        decoded >= frames * 9 / 10,
        "{decoded} of {frames} frames came out"
    );
    assert!(
        worst >= floor,
        "{width}x{height}: worst PSNR {worst:.1} dB under {floor} dB"
    );
}

#[test]
fn round_trip_at_several_sizes() {
    for (width, height) in [(320, 240), (640, 360), (176, 144), (1280, 720)] {
        round_trip(width, height, 3_000_000, 16, 30.0);
    }
}

/// `create_encoder` rounds an odd side up to even; a picture of the odd
/// size is padded by repeating its edge, and the decoder outputs the even
/// size, whose visible part matches.
#[test]
fn round_trip_at_odd_sizes() {
    for (width, height) in [(321, 241), (99, 64), (64, 77)] {
        round_trip(width, height, 2_000_000, 12, 30.0);
    }
}

/// The first frame and every frame asked to be a keyframe are IDRs with
/// their parameter sets, in the baseline profile (so without B-frames);
/// the other frames are not keyframes; and a new decoder starts from a
/// forced keyframe alone.
#[test]
fn forced_keyframes_are_idrs_a_fresh_decoder_starts_from() {
    let (width, height) = (320, 240);
    let mut encoder = OpenH264Encoder::new(&config(width, height, 2_000_000)).expect("the encoder");
    let mut decoder = decoder();
    for index in 0..30 {
        let source = picture(width, height, index, 0);
        let force = index == 12 || index == 25;
        let encoded = encoder
            .encode(
                &GpuFrame::from_i420(source.clone(), timestamp(index)),
                force,
            )
            .expect("the frame encodes")
            .expect("no frame is skipped at this rate");
        let expect_keyframe = index == 0 || force;
        assert_eq!(encoded.keyframe, expect_keyframe, "frame {index}");
        let idr = nal_units(&encoded.data).any(|nal| h264_nal_type(nal[0]) == 5);
        assert_eq!(idr, expect_keyframe, "frame {index}");
        if expect_keyframe {
            let sets = parameter_sets(Codec::H264, &encoded.data).expect("SPS and PPS");
            assert_eq!(sets.sps[1], 66, "profile_idc: baseline");
            // A viewer that joins at this keyframe.
            let mut fresh = self::decoder();
            let picture = decode_one(&mut fresh, &encoded);
            assert!(psnr(&source, &picture) > 30.0);
        }
        decode_one(&mut decoder, &encoded);
    }
}

/// The bitrate changes without a new encoder and without a keyframe; the
/// stream stays decodable and its size follows the rate.
#[test]
fn bitrate_changes_in_place() {
    let (width, height) = (640, 360);
    // The content needs about 550 kbit/s; 1.5 Mbit/s leaves it alone and
    // 150 kbit/s squeezes it.
    let mut encoder = OpenH264Encoder::new(&config(width, height, 1_500_000)).expect("the encoder");
    let mut decoder = decoder();
    let mut bytes = [0_usize; 2];
    let mut keyframes = 0;
    for index in 0..90 {
        if index == 45 {
            encoder.set_bitrate(150_000);
        }
        let source = picture(width, height, index, 0);
        let Some(encoded) = encoder
            .encode(&GpuFrame::from_i420(source, timestamp(index)), false)
            .expect("the frame encodes")
        else {
            continue;
        };
        keyframes += usize::from(encoded.keyframe);
        // The first 15 frames after each setting settle the rate control.
        if index % 45 >= 15 {
            bytes[usize::from(index >= 45)] += encoded.data.len();
        }
        decode_one(&mut decoder, &encoded);
    }
    assert_eq!(keyframes, 1, "only the first frame is a keyframe");
    assert!(
        bytes[1] * 2 < bytes[0],
        "a tenth of the rate makes a much smaller stream: {bytes:?}"
    );
    // And up again, past where it started.
    encoder.set_bitrate(6_000_000);
    for index in 90..100 {
        let source = picture(width, height, index, 0);
        if let Some(encoded) = encoder
            .encode(&GpuFrame::from_i420(source, timestamp(index)), false)
            .expect("the frame encodes")
        {
            decode_one(&mut decoder, &encoded);
        }
    }
}

/// At a rate far below what the content needs, rate control skips most
/// frames. A keyframe that is asked for is never lost to that: the frame it
/// was asked with, or the next one that comes out, is a keyframe.
///
/// (The OpenH264 built here does not skip a frame it was told to make an
/// IDR, so the pending path of the encoder is a safety net this test may
/// not reach; it checks the guarantee either way.)
#[test]
fn a_requested_keyframe_survives_frame_skipping() {
    let (width, height) = (640, 360);
    let mut encoder = OpenH264Encoder::new(&config(width, height, 50_000)).expect("the encoder");
    let mut skipped = 0;
    let mut requests = 0;
    let mut owed = false;
    let mut noise = 0x1234_5678_u32;
    for index in 0..120 {
        // Noise defeats prediction, so every frame is expensive.
        let mut y = vec![0_u8; (width * height) as usize];
        for sample in &mut y {
            noise ^= noise << 13;
            noise ^= noise >> 17;
            noise ^= noise << 5;
            *sample = (noise >> 24) as u8;
        }
        let chroma = vec![128_u8; (width * height / 4) as usize];
        let source = I420Frame::from_planes(
            width,
            height,
            &y,
            width as usize,
            &chroma,
            &chroma,
            (width / 2) as usize,
        )
        .expect("a picture");
        let force = index % 7 == 3;
        requests += u32::from(force);
        owed |= force;
        let result = encoder
            .encode(&GpuFrame::from_i420(source, timestamp(index)), force)
            .expect("the frame encodes");
        match result {
            None => skipped += 1,
            Some(encoded) => {
                if owed {
                    assert!(encoded.keyframe, "frame {index} pays the pending keyframe");
                    owed = false;
                }
            }
        }
    }
    assert!(skipped > 60, "rate control skips at this rate: {skipped}");
    assert!(requests > 10 && !owed);
}

#[test]
fn a_frame_of_another_size_is_refused() {
    let mut encoder = OpenH264Encoder::new(&config(320, 240, 1_000_000)).expect("the encoder");
    for (width, height) in [(318, 240), (320, 238), (640, 480), (317, 239), (321, 240)] {
        let frame = GpuFrame::from_i420(picture(width, height, 0, 0), 0);
        let error = encoder.encode(&frame, false).expect_err("the wrong size");
        assert_eq!(
            error,
            EncodeError::FrameSize {
                backend: Backend::OpenH264,
                expected_width: 320,
                expected_height: 240,
                width,
                height,
            }
        );
    }
    // The odd size that rounds up to the encoder's size is taken, by an
    // encoder made for either size.
    assert!(
        encoder
            .encode(&GpuFrame::from_i420(picture(319, 239, 0, 0), 0), false)
            .is_ok()
    );
    let mut odd = OpenH264Encoder::new(&config(319, 239, 1_000_000)).expect("the encoder");
    assert_eq!((odd.info().width, odd.info().height), (320, 240));
    assert!(
        odd.encode(&GpuFrame::from_i420(picture(319, 239, 0, 0), 0), false)
            .is_ok()
    );
}

/// Surfaces that are not in memory and not a recognisable Direct3D 11
/// texture are refused with their kind; nothing is read.
#[test]
fn a_surface_the_encoder_cannot_read_is_refused() {
    let mut encoder = OpenH264Encoder::new(&config(320, 240, 1_000_000)).expect("the encoder");
    let frame = GpuFrame {
        timestamp: 0,
        width: 320,
        height: 240,
        surface: Surface::D3d11(D3d11Texture {
            // Not a texture: a handle of some other payload.
            texture: NativeHandle::new(7_u32),
            layout: SurfaceLayout::uncropped(320, 240, PixelFormat::Bgra8),
        }),
    };
    assert_eq!(
        encoder.encode(&frame, false).expect_err("not readable"),
        EncodeError::UnsupportedSurface {
            backend: Backend::OpenH264,
            kind: SurfaceKind::D3d11
        }
    );
}

#[test]
fn sizes_beyond_openh264_are_refused_up_front() {
    assert!(supports_encode_size(3840, 2160));
    assert!(supports_encode_size(2160, 3840));
    assert!(supports_encode_size(2, 2));
    assert!(!supports_encode_size(3842, 2160));
    assert!(!supports_encode_size(3840, 2162));
    assert!(!supports_encode_size(4096, 2160));
    assert!(
        !supports_encode_size(321, 240),
        "odd sides are rounded up before"
    );
    assert!(!supports_encode_size(0, 240));
    assert_eq!(MAX_ENCODE_LONG_SIDE, 3840);

    let error = OpenH264Encoder::new(&config(4096, 2160, 8_000_000)).expect_err("too large");
    assert_eq!(
        error,
        CreateError::UnsupportedSize {
            backend: Backend::OpenH264,
            width: 4096,
            height: 2160
        }
    );
}

/// "Raise the max first when the rate goes up and lower it last when it
/// goes down."
#[test]
fn bitrate_options_are_ordered_so_the_target_never_exceeds_the_maximum() {
    assert_eq!(
        bitrate_update_order(1_000_000, 2_000_000, 2_000_000),
        [
            (BitrateOption::Max, 2_000_000),
            (BitrateOption::Target, 2_000_000)
        ]
    );
    assert_eq!(
        bitrate_update_order(2_000_000, 1_000_000, 1_000_000),
        [
            (BitrateOption::Target, 1_000_000),
            (BitrateOption::Max, 1_000_000)
        ]
    );
    assert_eq!(
        bitrate_update_order(1_000_000, 1_000_000, 1_000_000),
        [
            (BitrateOption::Target, 1_000_000),
            (BitrateOption::Max, 1_000_000)
        ]
    );
}

/// "Anything beyond frame pending ... means this and the following inter
/// frames reference pictures the decoder does not have."
#[test]
fn only_a_pending_frame_is_a_clean_decoding_state() {
    assert_eq!(decoding_state_error(0), None);
    assert_eq!(decoding_state_error(1), None, "dsFramePending");
    for state in [0x02, 0x04, 0x08, 0x10, 0x20, 0x03, 0x1000] {
        let failure = decoding_state_error(state).expect("an error");
        assert_eq!(failure.backend, Backend::OpenH264);
        assert_eq!(failure.code, i64::from(state));
    }
}

/// After a failure, the next access unit with an IDR starts on a fresh
/// decoder; nothing else does.
#[test]
fn a_damaged_decoder_restarts_at_an_idr_only() {
    let idr = [
        0, 0, 0, 1, 0x67, 1, 0, 0, 0, 1, 0x68, 1, 0, 0, 1, 0x65, 0x88,
    ];
    let delta = [0, 0, 0, 1, 0x41, 0x9a];
    assert!(restart_before(true, &idr));
    assert!(!restart_before(false, &idr));
    assert!(!restart_before(true, &delta));
    assert!(!restart_before(true, &[]));
    assert!(!restart_before(true, &[0, 0, 1]));
}

/// A short stream to break.
fn stream(frames: u32) -> Vec<EncodedFrame> {
    let mut encoder = OpenH264Encoder::new(&config(320, 240, 1_500_000)).expect("the encoder");
    (0..frames)
        .filter_map(|index| {
            encoder
                .encode(
                    &GpuFrame::from_i420(picture(320, 240, index, 0), timestamp(index)),
                    false,
                )
                .expect("the frame encodes")
        })
        .collect()
}

/// Truncated and corrupted access units, and bytes that are no stream at
/// all: the decoder returns errors that ask for a keyframe, never panics,
/// and decodes cleanly again from the next keyframe.
#[test]
fn broken_streams_are_errors_and_a_keyframe_recovers() {
    let frames = stream(10);
    assert!(frames[0].keyframe);
    let mut decoder = decoder();
    let mut errors = 0;

    // Truncated keyframes, at many lengths.
    for cut in [
        1,
        4,
        5,
        9,
        17,
        40,
        frames[0].data.len() / 3,
        frames[0].data.len() - 1,
    ] {
        let mut broken = frames[0].clone();
        broken.data.truncate(cut);
        if let Err(error) = decoder.decode(&broken) {
            assert_eq!(error.recovery(), DecodeRecovery::RequestKeyframe);
            errors += 1;
        }
    }
    // Corrupted bytes in every frame, and delta frames without their
    // keyframe.
    let mut seed = 0x9e37_79b9_u32;
    for round in 0..40 {
        let mut broken = frames[round % frames.len()].clone();
        for _ in 0..1 + round % 8 {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            let position = 4 + (seed as usize >> 8) % (broken.data.len() - 4);
            broken.data[position] ^= (seed >> 3) as u8 | 1;
        }
        if let Err(error) = decoder.decode(&broken) {
            assert_eq!(error.recovery(), DecodeRecovery::RequestKeyframe);
            errors += 1;
        }
    }
    let mut fresh = self::decoder();
    for delta in &frames[1..] {
        if let Err(error) = fresh.decode(delta) {
            assert_eq!(error.recovery(), DecodeRecovery::RequestKeyframe);
            errors += 1;
        }
    }
    // Not a stream at all.
    for garbage in [
        vec![0xff; 64],
        vec![0, 0, 0, 1],
        vec![0, 0, 1, 0x65, 0x88, 0x84],
        vec![7; 3000],
    ] {
        let frame = EncodedFrame {
            codec: Codec::H264,
            keyframe: true,
            timestamp: 0,
            data: garbage,
        };
        if let Err(error) = decoder.decode(&frame) {
            assert_eq!(error.recovery(), DecodeRecovery::RequestKeyframe);
            errors += 1;
        }
    }
    assert!(errors > 10, "broken input is reported, {errors} errors");

    // The next keyframe brings the picture back.
    let mut encoder = OpenH264Encoder::new(&config(320, 240, 1_500_000)).expect("the encoder");
    let source = picture(320, 240, 50, 0);
    let keyframe = encoder
        .encode(&GpuFrame::from_i420(source.clone(), 0), true)
        .expect("encodes")
        .expect("a frame");
    let picture = decode_one(&mut decoder, &keyframe);
    assert!(psnr(&source, &picture) > 30.0);
    while decoder.flush().expect("flushing is clean").is_some() {}
}

#[test]
fn input_the_decoder_never_hands_to_openh264() {
    let mut decoder = decoder();
    let av1 = EncodedFrame {
        codec: Codec::Av1,
        keyframe: true,
        timestamp: 0,
        data: vec![0x12, 0],
    };
    assert_eq!(
        decoder.decode(&av1).expect_err("another codec"),
        DecodeError::WrongCodec {
            expected: Codec::H264,
            got: Codec::Av1
        }
    );
    let empty = EncodedFrame {
        codec: Codec::H264,
        keyframe: false,
        timestamp: 0,
        data: Vec::new(),
    };
    assert_eq!(
        decoder.decode(&empty).expect_err("empty").recovery(),
        DecodeRecovery::RequestKeyframe
    );
    let huge = EncodedFrame {
        data: vec![0; parties_encdec::limits::MAX_ENCODED_FRAME_BYTES + 1],
        ..empty
    };
    assert!(matches!(
        decoder.decode(&huge),
        Err(DecodeError::FrameTooLarge { .. })
    ));
    assert!(matches!(
        OpenH264Decoder::new(&DecoderConfig::new(Codec::H265)),
        Err(CreateError::UnsupportedCodec {
            backend: Backend::OpenH264,
            codec: Codec::H265
        })
    ));
}

/// On Windows the selection ends with OpenH264: a registry with only the
/// software backends makes it for every preferred codec, H.264 encoded,
/// and the decoder of H.264 is OpenH264.
#[test]
fn the_registry_falls_back_to_software_h264() {
    let mut registry = Registry::new(Platform::Windows);
    registry
        .register_encoder(Box::new(OpenH264EncoderFactory))
        .expect("in the chain");
    registry
        .register_decoder(Box::new(OpenH264DecoderFactory))
        .expect("in the chain");
    for preferred in Codec::ALL {
        let created = registry
            .create_encoder(&EncoderConfig {
                preferred_codec: preferred,
                ..config(640, 360, 1_000_000)
            })
            .expect("the software encoder");
        assert_eq!(created.candidate.backend, Backend::OpenH264);
        assert_eq!(created.instance.info().codec, Codec::H264);
    }
    // Not when the room cannot take H.264.
    let av1_only = EncoderConfig {
        allowed_codecs: CodecSet::of(Codec::Av1),
        ..config(640, 360, 1_000_000)
    };
    assert!(registry.create_encoder(&av1_only).is_err());

    let decoder = registry
        .create_decoder(&DecoderConfig::new(Codec::H264))
        .expect("the software decoder");
    assert_eq!(decoder.candidate.backend, Backend::OpenH264);
}
