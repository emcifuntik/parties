//! The software AV1 decoder, on real AV1 bitstreams.
//!
//! No test clip is stored in the repository and none is downloaded: every
//! bitstream here is made in the test by `rav1e`, an AV1 encoder that is a
//! dev-dependency of this crate, from pictures generated in code. The
//! encoder also returns its own reconstruction of each frame, and AV1
//! decoding is exact, so the decoder's output is compared with it sample
//! by sample.
//!
//! The C++ decoder (`encdec/src/dav1d/dav1d_decoder.cpp`) has no test of
//! its own; these are written from its behaviour and from the contract of
//! `Decoder::decode`.

#![cfg(feature = "software-av1")]

use parties_encdec::backends::software_av1::{
    MAX_DECODE_THREADS, MIN_DECODE_THREADS, SoftwareAv1Decoder, SoftwareAv1Factory, decode_threads,
};
use parties_encdec::limits::MAX_ENCODED_FRAME_BYTES;
use parties_encdec::registry::DecoderFactory;
use parties_encdec::{
    Backend, Codec, CodecSet, ConfigError, CreateError, DecodeError, DecodeRecovery, DecoderConfig,
    DecoderInfo, EncodedFrame, GpuFrame, I420Frame, VideoDecoder,
};
use rav1e::prelude::{
    CastFromPrimitive, ChromaSampling, Config, Context, EncoderConfig, EncoderStatus, Frame,
    FrameType, Pixel, SceneDetectionSpeed,
};

/// One encoded frame and what the encoder says it decodes to.
struct Encoded {
    frame: EncodedFrame,
    /// The encoder's reconstruction: the visible Y, U and V samples, each
    /// plane without padding, as 16-bit values so that 10-bit fits.
    reconstruction: [Vec<u16>; 3],
}

/// A picture that moves with `index`: diagonal gradients in all three
/// planes, so that inter frames have something to predict.
fn fill_frame<T: Pixel>(frame: &mut Frame<T>, width: usize, height: usize, index: usize, max: u32) {
    for (plane_index, plane) in frame.planes.iter_mut().enumerate() {
        let (plane_width, plane_height) = if plane_index == 0 {
            (width, height)
        } else {
            (width.div_ceil(2), height.div_ceil(2))
        };
        let stride = plane.cfg.stride;
        let samples = plane.data_origin_mut();
        for row in 0..plane_height {
            for column in 0..plane_width {
                let value = match plane_index {
                    0 => (column * 3 + row * 2 + index * 7) as u32 % (max + 1),
                    1 => (column * 5 + index * 3) as u32 % (max + 1),
                    _ => (row * 5 + index * 11) as u32 % (max + 1),
                };
                samples[row * stride + column] = T::cast_from(value);
            }
        }
    }
}

/// Encodes `count` frames of `width` by `height` at `bit_depth` bits: a
/// keyframe, then delta frames, one access unit each, without reordering.
fn encode<T: Pixel>(width: usize, height: usize, count: usize, bit_depth: usize) -> Vec<Encoded> {
    let mut config = EncoderConfig::with_speed_preset(10);
    config.width = width;
    config.height = height;
    config.bit_depth = bit_depth;
    config.chroma_sampling = ChromaSampling::Cs420;
    // What the encoders of Parties do: no reordering, and keyframes only
    // where asked (here: the first frame).
    config.low_latency = true;
    config.speed_settings.scene_detection_mode = SceneDetectionSpeed::None;
    config.min_key_frame_interval = 0;
    config.max_key_frame_interval = 1000;
    config.quantizer = 80;
    let mut context: Context<T> = Config::new()
        .with_encoder_config(config)
        .with_threads(1)
        .new_context()
        .expect("a valid encoder configuration");

    for index in 0..count {
        let mut frame = context.new_frame();
        fill_frame(&mut frame, width, height, index, (1 << bit_depth) - 1);
        context
            .send_frame(frame)
            .expect("the encoder takes the frame");
    }
    context.flush();

    let mut encoded = Vec::new();
    loop {
        match context.receive_packet() {
            Ok(packet) => {
                let reconstruction = packet
                    .rec
                    .as_ref()
                    .expect("the encoder returns its reconstruction");
                let plane = |index: usize| {
                    let (plane_width, plane_height) = if index == 0 {
                        (width, height)
                    } else {
                        (width.div_ceil(2), height.div_ceil(2))
                    };
                    let plane = &reconstruction.planes[index];
                    (0..plane_height)
                        .flat_map(|row| {
                            (0..plane_width).map(move |column| u16::cast_from(plane.p(column, row)))
                        })
                        .collect::<Vec<u16>>()
                };
                encoded.push(Encoded {
                    frame: EncodedFrame {
                        codec: Codec::Av1,
                        keyframe: packet.frame_type == FrameType::KEY,
                        // Any number: the decoder carries it through.
                        timestamp: 1_000_000 + packet.input_frameno as i64 * 333_333,
                        data: packet.data.clone(),
                    },
                    reconstruction: [plane(0), plane(1), plane(2)],
                });
            }
            Err(EncoderStatus::Encoded) => {}
            Err(EncoderStatus::LimitReached) => break,
            Err(status) => panic!("the encoder failed: {status:?}"),
        }
    }
    assert_eq!(encoded.len(), count, "one access unit per frame");
    assert!(encoded[0].frame.keyframe, "the first frame is a keyframe");
    assert!(
        encoded[1..].iter().all(|encoded| !encoded.frame.keyframe),
        "then delta frames"
    );
    encoded
}

fn decoder() -> SoftwareAv1Decoder {
    SoftwareAv1Decoder::new(&DecoderConfig::new(Codec::Av1)).expect("the decoder starts")
}

fn as_u16(samples: &[u8]) -> Vec<u16> {
    samples.iter().map(|sample| u16::from(*sample)).collect()
}

/// Asserts that `picture` is exactly what the encoder reconstructed.
fn assert_matches_reconstruction(picture: &GpuFrame, encoded: &Encoded, what: &str) {
    assert_eq!(
        picture.timestamp, encoded.frame.timestamp,
        "{what}: the timestamp is carried"
    );
    let frame: &I420Frame = picture
        .as_i420()
        .expect("the software decoder outputs I420");
    assert_eq!(
        (picture.width, picture.height),
        (frame.width(), frame.height()),
        "{what}"
    );
    assert_eq!(
        as_u16(frame.y()),
        encoded.reconstruction[0],
        "{what}: Y plane"
    );
    assert_eq!(
        as_u16(frame.u()),
        encoded.reconstruction[1],
        "{what}: U plane"
    );
    assert_eq!(
        as_u16(frame.v()),
        encoded.reconstruction[2],
        "{what}: V plane"
    );
}

// ── Decoding ─────────────────────────────────────────────────────────────

/// A keyframe and the delta frames after it decode, one picture per access
/// unit and without delay, to exactly what the encoder reconstructed.
#[test]
fn decodes_a_keyframe_and_its_delta_frames_exactly() {
    let stream = encode::<u8>(96, 64, 4, 8);
    let mut decoder = decoder();
    for (index, encoded) in stream.iter().enumerate() {
        let picture = decoder
            .decode(&encoded.frame)
            .unwrap_or_else(|error| panic!("frame {index}: {error}"))
            .unwrap_or_else(|| panic!("frame {index}: no delay, so a picture per access unit"));
        assert_eq!((picture.width, picture.height), (96, 64));
        assert_matches_reconstruction(&picture, encoded, &format!("frame {index}"));
        // Nothing is left behind.
        assert!(decoder.flush().expect("flush").is_none(), "frame {index}");
    }
    assert_eq!(decoder.dropped_frames(), 0);
}

/// The pictures are not all the same: the test above would pass on a
/// decoder that returned its first picture forever, were it not for the
/// encoder's reconstructions differing too. Make that explicit.
#[test]
fn consecutive_pictures_differ() {
    let stream = encode::<u8>(64, 48, 3, 8);
    assert_ne!(stream[0].reconstruction, stream[1].reconstruction);
    assert_ne!(stream[1].reconstruction, stream[2].reconstruction);
}

/// Sizes that are not a multiple of the block size, and odd sizes, where
/// the chroma planes round up.
#[test]
fn decodes_sizes_that_are_not_block_aligned() {
    for (width, height) in [(70, 50), (33, 17), (16, 16)] {
        let stream = encode::<u8>(width, height, 2, 8);
        let mut decoder = decoder();
        for (index, encoded) in stream.iter().enumerate() {
            let picture = decoder
                .decode(&encoded.frame)
                .unwrap_or_else(|error| panic!("{width}x{height} frame {index}: {error}"))
                .expect("a picture");
            assert_eq!(
                (picture.width as usize, picture.height as usize),
                (width, height)
            );
            let frame = picture.as_i420().expect("I420");
            assert_eq!(frame.chroma_width() as usize, width.div_ceil(2));
            assert_eq!(frame.chroma_height() as usize, height.div_ceil(2));
            assert_matches_reconstruction(
                &picture,
                encoded,
                &format!("{width}x{height} frame {index}"),
            );
        }
    }
}

/// The decoder follows the bitstream, not the size it was configured with:
/// a stream that changes size at a keyframe keeps decoding.
#[test]
fn follows_a_size_change_at_a_keyframe() {
    let small = encode::<u8>(64, 48, 2, 8);
    let large = encode::<u8>(128, 80, 2, 8);
    let config = DecoderConfig {
        width: 64,
        height: 48,
        ..DecoderConfig::new(Codec::Av1)
    };
    let mut decoder = SoftwareAv1Decoder::new(&config).expect("the decoder starts");
    for (name, stream, size) in [("small", &small, (64, 48)), ("large", &large, (128, 80))] {
        for (index, encoded) in stream.iter().enumerate() {
            let picture = decoder
                .decode(&encoded.frame)
                .expect("decodes")
                .expect("a picture");
            assert_eq!(
                (picture.width, picture.height),
                size,
                "{name} frame {index}"
            );
            assert_matches_reconstruction(&picture, encoded, &format!("{name} frame {index}"));
        }
    }
}

/// Two decoders do not share state.
#[test]
fn decoders_are_independent() {
    let stream = encode::<u8>(64, 48, 3, 8);
    let mut first = decoder();
    let mut second = decoder();
    for encoded in &stream {
        let picture = first
            .decode(&encoded.frame)
            .expect("decodes")
            .expect("a picture");
        assert_matches_reconstruction(&picture, encoded, "first decoder");
    }
    for encoded in &stream {
        let picture = second
            .decode(&encoded.frame)
            .expect("decodes")
            .expect("a picture");
        assert_matches_reconstruction(&picture, encoded, "second decoder");
    }
}

/// The decoder moves to another thread with its state: the pipeline makes
/// it on one thread and decodes on another.
#[test]
fn decoder_moves_between_threads() {
    let stream = encode::<u8>(64, 48, 3, 8);
    let mut decoder = decoder();
    let picture = decoder
        .decode(&stream[0].frame)
        .expect("decodes")
        .expect("a picture");
    assert_matches_reconstruction(&picture, &stream[0], "on the first thread");

    let stream = std::thread::spawn(move || {
        for encoded in &stream[1..] {
            let picture = decoder
                .decode(&encoded.frame)
                .expect("decodes")
                .expect("a picture");
            assert_matches_reconstruction(&picture, encoded, "on the second thread");
        }
        // The decoder is dropped, and so closed, on this thread.
        stream
    })
    .join()
    .expect("the decoding thread does not panic");
    assert_eq!(stream.len(), 3);
}

/// Making and dropping decoders, used and unused, leaves nothing behind
/// that stops the next one (its threads end when it is dropped).
#[test]
fn decoders_can_be_made_and_dropped_repeatedly() {
    let stream = encode::<u8>(32, 32, 1, 8);
    for round in 0..8 {
        let mut decoder = decoder();
        if round % 2 == 0 {
            let picture = decoder
                .decode(&stream[0].frame)
                .expect("decodes")
                .expect("a picture");
            assert_matches_reconstruction(&picture, &stream[0], "repeated");
        }
    }
}

// ── Errors: what `false` from `Decoder::decode` meant ────────────────────

/// Bytes that are not AV1 never become a picture: they are refused with an
/// error that asks for a keyframe, or skipped where the AV1 syntax says to
/// skip (see `obus_of_a_reserved_type_are_skipped`). The decoder works
/// again from the next keyframe.
#[test]
fn garbage_is_refused_and_the_decoder_recovers_at_a_keyframe() {
    let stream = encode::<u8>(64, 48, 2, 8);
    let mut decoder = decoder();
    // A frame OBU (type 6, with a size field) whose payload is noise, with
    // no sequence header before it.
    let mut noise_frame = vec![0x32, 60];
    noise_frame.extend((0..60_u8).map(|index| index.wrapping_mul(37).wrapping_add(11)));
    let frame = |data| EncodedFrame {
        codec: Codec::Av1,
        keyframe: true,
        timestamp: 0,
        data,
    };

    // The forbidden bit of the OBU header is set: refused.
    let error = decoder
        .decode(&frame(vec![0xff; 64]))
        .expect_err("not an OBU");
    assert!(matches!(error, DecodeError::Corrupt(_)), "{error:?}");
    assert_eq!(error.recovery(), DecodeRecovery::RequestKeyframe);
    assert!(!error.is_device_lost());

    let garbage = [
        noise_frame,
        // The keyframe of the stream with every byte changed.
        stream[0]
            .frame
            .data
            .iter()
            .map(|byte| byte ^ 0x5a)
            .collect(),
        (0..=255).collect::<Vec<u8>>(),
        (0..=255).rev().collect::<Vec<u8>>(),
    ];
    for (index, garbage) in garbage.into_iter().enumerate() {
        match decoder.decode(&frame(garbage)) {
            Ok(None) => {}
            Ok(Some(picture)) => panic!("garbage {index} became a picture: {picture:?}"),
            Err(error) => {
                assert_eq!(
                    error.recovery(),
                    DecodeRecovery::RequestKeyframe,
                    "garbage {index}"
                );
            }
        }
    }
    for encoded in &stream {
        let picture = decoder
            .decode(&encoded.frame)
            .expect("decodes")
            .expect("a picture");
        assert_matches_reconstruction(&picture, encoded, "after garbage");
    }
}

/// Bytes that AV1 tells a decoder to skip (OBUs of a reserved type) are
/// consumed without a picture and without an error, and do not disturb the
/// stream around them.
#[test]
fn obus_of_a_reserved_type_are_skipped() {
    let stream = encode::<u8>(64, 48, 2, 8);
    let mut decoder = decoder();
    // OBU type 0 is reserved; without a size field it runs to the end.
    let reserved = EncodedFrame {
        codec: Codec::Av1,
        keyframe: false,
        timestamp: 0,
        data: vec![0x00; 64],
    };

    assert!(decoder.decode(&reserved).expect("skipped").is_none());
    let picture = decoder
        .decode(&stream[0].frame)
        .expect("decodes")
        .expect("a picture");
    assert_matches_reconstruction(&picture, &stream[0], "keyframe");
    assert!(decoder.decode(&reserved).expect("skipped").is_none());
    let picture = decoder
        .decode(&stream[1].frame)
        .expect("decodes")
        .expect("a picture");
    assert_matches_reconstruction(&picture, &stream[1], "delta frame");
}

/// An access unit cut short is an error, not a picture and not a panic.
#[test]
fn a_truncated_access_unit_is_an_error() {
    let stream = encode::<u8>(96, 64, 1, 8);
    let whole = &stream[0].frame;
    for keep in [whole.data.len() / 2, whole.data.len() - 1, 3] {
        let mut decoder = decoder();
        let cut = EncodedFrame {
            data: whole.data[..keep].to_vec(),
            ..whole.clone()
        };
        let error = decoder
            .decode(&cut)
            .expect_err("a truncated unit does not decode");
        assert_eq!(
            error.recovery(),
            DecodeRecovery::RequestKeyframe,
            "{keep} bytes: {error:?}"
        );
        // The same decoder takes the whole unit afterwards.
        let picture = decoder.decode(whole).expect("decodes").expect("a picture");
        assert_matches_reconstruction(&picture, &stream[0], "after a truncated unit");
    }
}

/// A delta frame without the keyframe it refers to is an error: the
/// decoder must not output a picture built on nothing.
#[test]
fn a_delta_frame_without_its_keyframe_is_an_error() {
    let stream = encode::<u8>(64, 48, 2, 8);
    let mut decoder = decoder();
    let error = decoder
        .decode(&stream[1].frame)
        .expect_err("no reference to predict from");
    assert_eq!(
        error.recovery(),
        DecodeRecovery::RequestKeyframe,
        "{error:?}"
    );
}

/// A stream with more than 8 bits per sample is refused as unsupported:
/// the decoder outputs 8-bit frames only, and never passes 16-bit samples
/// on as if they were bytes (which the C++ would).
#[test]
fn a_10_bit_stream_is_refused_as_unsupported() {
    let stream = encode::<u16>(64, 48, 1, 10);
    let mut decoder = decoder();
    let error = decoder
        .decode(&stream[0].frame)
        .expect_err("10-bit is not output");
    assert_eq!(
        error,
        DecodeError::UnsupportedFormat {
            backend: Backend::SoftwareAv1,
            reason: "more than 8 bits per sample"
        }
    );
    assert_eq!(error.recovery(), DecodeRecovery::RequestKeyframe);
    // An 8-bit stream still decodes afterwards.
    let stream = encode::<u8>(64, 48, 1, 8);
    let picture = decoder
        .decode(&stream[0].frame)
        .expect("decodes")
        .expect("a picture");
    assert_matches_reconstruction(&picture, &stream[0], "after a 10-bit stream");
}

#[test]
fn a_frame_of_another_codec_is_refused_without_touching_the_decoder() {
    let stream = encode::<u8>(64, 48, 2, 8);
    let mut decoder = decoder();
    let picture = decoder
        .decode(&stream[0].frame)
        .expect("decodes")
        .expect("a picture");
    assert_matches_reconstruction(&picture, &stream[0], "keyframe");

    for codec in [Codec::H264, Codec::H265] {
        let frame = EncodedFrame {
            codec,
            ..stream[1].frame.clone()
        };
        assert_eq!(
            decoder.decode(&frame).expect_err("another codec"),
            DecodeError::WrongCodec {
                expected: Codec::Av1,
                got: codec
            }
        );
    }
    // The reference state is intact: the delta frame still decodes.
    let picture = decoder
        .decode(&stream[1].frame)
        .expect("decodes")
        .expect("a picture");
    assert_matches_reconstruction(&picture, &stream[1], "delta frame");
}

#[test]
fn an_empty_or_oversized_frame_is_refused() {
    let mut decoder = decoder();
    let frame = |data| EncodedFrame {
        codec: Codec::Av1,
        keyframe: false,
        timestamp: 0,
        data,
    };

    let error = decoder
        .decode(&frame(Vec::new()))
        .expect_err("nothing to decode");
    assert!(matches!(error, DecodeError::Corrupt(_)), "{error:?}");

    let error = decoder
        .decode(&frame(vec![0; MAX_ENCODED_FRAME_BYTES + 1]))
        .expect_err("longer than a frame on the wire can be");
    assert_eq!(
        error,
        DecodeError::FrameTooLarge {
            len: MAX_ENCODED_FRAME_BYTES + 1,
            max: MAX_ENCODED_FRAME_BYTES
        }
    );
    assert_eq!(error.recovery(), DecodeRecovery::RequestKeyframe);
}

/// The queue of decoded frames is bounded. The streams of Parties show one
/// frame per access unit, so it never fills; here six access units are
/// handed over as one, which makes the decoder produce six pictures in one
/// call. The queue keeps the newest `MAX_PENDING_FRAMES` and counts the
/// rest as dropped.
#[test]
fn more_pictures_than_the_queue_holds_drops_the_oldest() {
    use parties_encdec::limits::MAX_PENDING_FRAMES;

    let stream = encode::<u8>(32, 32, 6, 8);
    let all_at_once = EncodedFrame {
        data: stream
            .iter()
            .flat_map(|encoded| encoded.frame.data.iter().copied())
            .collect(),
        ..stream[0].frame.clone()
    };
    let mut decoder = decoder();

    let mut pictures = Vec::new();
    pictures.extend(decoder.decode(&all_at_once).expect("decodes"));
    while let Some(picture) = decoder.flush().expect("flush") {
        pictures.push(picture);
    }
    assert_eq!(pictures.len(), MAX_PENDING_FRAMES);
    assert_eq!(
        decoder.dropped_frames(),
        (stream.len() - MAX_PENDING_FRAMES) as u64
    );
    // The newest four, oldest first.
    for (picture, encoded) in pictures
        .iter()
        .zip(&stream[stream.len() - MAX_PENDING_FRAMES..])
    {
        assert_eq!(
            as_u16(picture.as_i420().expect("I420").y()),
            encoded.reconstruction[0]
        );
    }
}

/// `flush` on a decoder that holds nothing.
#[test]
fn flush_of_an_idle_decoder_returns_nothing() {
    let mut decoder = decoder();
    assert!(decoder.flush().expect("flush").is_none());
    let stream = encode::<u8>(32, 32, 1, 8);
    assert!(decoder.decode(&stream[0].frame).expect("decodes").is_some());
    assert!(decoder.flush().expect("flush").is_none());
    assert!(decoder.flush().expect("flush").is_none());
}

// ── Construction ─────────────────────────────────────────────────────────

/// `Dav1dDecoder::init`: "if (codec != VideoCodecId::AV1) return false".
#[test]
fn only_av1_is_decoded() {
    for codec in [Codec::H264, Codec::H265] {
        let error = SoftwareAv1Decoder::new(&DecoderConfig::new(codec)).expect_err("AV1 only");
        assert_eq!(
            error,
            CreateError::UnsupportedCodec {
                backend: Backend::SoftwareAv1,
                codec
            }
        );
    }
    let config = DecoderConfig {
        width: 9000,
        height: 100,
        ..DecoderConfig::new(Codec::Av1)
    };
    assert_eq!(
        SoftwareAv1Decoder::new(&config).expect_err("too wide"),
        CreateError::Config(ConfigError::Size {
            width: 9000,
            height: 100
        })
    );
}

#[test]
fn info_and_factory() {
    let info = DecoderInfo {
        backend: Backend::SoftwareAv1,
        codec: Codec::Av1,
    };
    assert_eq!(decoder().info(), info);

    let factory = SoftwareAv1Factory;
    assert_eq!(factory.backend(), Backend::SoftwareAv1);
    assert_eq!(factory.codecs(), Some(CodecSet::of(Codec::Av1)));
    let made = factory
        .create(&DecoderConfig::new(Codec::Av1))
        .expect("the decoder starts");
    assert_eq!(made.info(), info);
    assert!(factory.create(&DecoderConfig::new(Codec::H264)).is_err());
}

/// `Dav1dDecoder::init`: "about half of the machine's hardware threads,
/// bounded to [4, 16]. hardware_concurrency() may report 0; treat that as
/// 4."
#[test]
fn thread_count_is_half_the_hardware_threads_between_4_and_16() {
    assert_eq!(decode_threads(0), 4);
    assert_eq!(decode_threads(1), 4);
    assert_eq!(decode_threads(8), 4);
    assert_eq!(decode_threads(9), 4);
    assert_eq!(decode_threads(10), 5);
    assert_eq!(decode_threads(16), 8);
    assert_eq!(decode_threads(24), 12);
    assert_eq!(decode_threads(32), 16);
    assert_eq!(decode_threads(33), 16);
    assert_eq!(decode_threads(256), 16);
    assert_eq!(decode_threads(usize::MAX), 16);
    assert_eq!((MIN_DECODE_THREADS, MAX_DECODE_THREADS), (4, 16));
}

// ── Measurement ──────────────────────────────────────────────────────────

/// Not a check: prints how fast the decoder is on this machine, for the
/// choice between building with and without the assembly
/// (`software-av1-asm`). Ignored because it only means something in a
/// release build, where it takes a while to encode its own input:
///
/// ```text
/// cargo test -p parties-encdec --release --test software_av1 -- --ignored --nocapture
/// ```
///
/// The input is synthetic (moving gradients), which is easier than a real
/// screen, so the numbers are an upper bound.
#[test]
#[ignore = "a measurement for release builds, not a check"]
fn measure_1080p_decode_speed() {
    const FRAMES: usize = 12;
    let stream = encode::<u8>(1920, 1080, FRAMES, 8);
    let bytes: usize = stream.iter().map(|encoded| encoded.frame.data.len()).sum();
    let mut decoder = decoder();
    // The keyframe first, apart: it is the slow one and the rare one.
    let started = std::time::Instant::now();
    decoder
        .decode(&stream[0].frame)
        .expect("decodes")
        .expect("a picture");
    let keyframe = started.elapsed();
    let started = std::time::Instant::now();
    for encoded in &stream[1..] {
        decoder
            .decode(&encoded.frame)
            .expect("decodes")
            .expect("a picture");
    }
    let delta = started.elapsed() / (FRAMES as u32 - 1);
    let per_second = 1.0 / delta.as_secs_f64();
    let assembly = cfg!(feature = "software-av1-asm");
    println!("1920x1080, {FRAMES} frames, {bytes} bytes, assembly: {assembly}");
    println!("keyframe {keyframe:?}, delta frame {delta:?} ({per_second:.0} frames per second)");
}
