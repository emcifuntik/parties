//! The MediaCodec decoder on Android, on streams made in the test: H.264 by
//! OpenH264, AV1 by `rav1e`, and a small one of H.265. A bitstream defines
//! its pictures exactly, so every picture is compared, sample by sample,
//! with that of the software decoder of the same codec.
//!
//! Built with cargo for the emulator or a phone, pushed to
//! `/data/local/tmp` and run there with `--ignored --nocapture`. Which
//! decoders are tried is said by `H264_DECODER`, `H265_DECODER` and
//! `AV1_DECODER`; without one it is the decoder the system prefers for the
//! codec, which may be one on the processor. `LOW_LATENCY=1` asks them for
//! their low latency.

#![cfg(all(
    target_os = "android",
    feature = "software-h264",
    feature = "software-av1"
))]

mod hardware_buffers;
mod streams;

use std::time::{Duration, Instant};

use ndk::media::media_codec::MediaCodec;
use parties_encdec::backends::media_codec::flight::MAX_UNITS_IN_FLIGHT;
use parties_encdec::backends::media_codec::picture_layout::color;
use parties_encdec::backends::media_codec::{
    HardwareDecoder, MediaCodecDecoder, MediaCodecDecoderFactory, mime_type,
};
use parties_encdec::limits::MAX_ENCODED_FRAME_BYTES;
use parties_encdec::{
    Backend, Codec, CreateError, DecodeError, DecoderConfig, EncodedFrame, GpuFrame, I420Frame,
    Registry, Surface, SurfaceKind, VideoDecoder,
};
use streams::{assert_fields, av1, h264, h265_fields, software};

/// How many units at the end of a stream may stay without a picture: what a
/// decoder holds back.
const MOST_HELD_BACK: usize = 3;

/// The time of broken units and of those between them, which no whole stream
/// has.
const BROKEN: i64 = -1;

/// The decoder that is tried for `codec`, which lists the layouts
/// `color_formats`. `None`, said, where the system has none.
fn listed(codec: Codec, color_formats: &[i32]) -> Option<HardwareDecoder> {
    let variable = match codec {
        Codec::H264 => "H264_DECODER",
        Codec::H265 => "H265_DECODER",
        Codec::Av1 => "AV1_DECODER",
    };
    let name = std::env::var(variable).ok().or_else(|| {
        let preferred = MediaCodec::from_decoder_type(mime_type(codec))?;
        preferred.name().ok()
    });
    let Some(name) = name else {
        println!("this system does not decode {codec}: not tested");
        return None;
    };
    println!("{codec}: {name}");
    Some(HardwareDecoder {
        codec,
        name,
        color_formats: color_formats.to_vec(),
        low_latency: std::env::var_os("LOW_LATENCY").is_some(),
    })
}

fn made(decoder: &HardwareDecoder, width: u32, height: u32) -> MediaCodecDecoder {
    let config = DecoderConfig {
        width,
        height,
        ..DecoderConfig::new(decoder.codec)
    };
    let started = Instant::now();
    let made = MediaCodecDecoder::new(decoder.clone(), &config).expect("the decoder is made");
    println!("made for {width}x{height} in {:?}", started.elapsed());
    made
}

/// A decoder of `codec` that gives NV12.
fn hardware(codec: Codec, width: u32, height: u32) -> Option<MediaCodecDecoder> {
    listed(codec, &[color::SEMI_PLANAR]).map(|decoder| made(&decoder, width, height))
}

fn samples(picture: &GpuFrame) -> I420Frame {
    match &picture.surface {
        Surface::Nv12(planes) => planes.to_i420().expect("I420"),
        Surface::I420(planes) => planes.clone(),
        Surface::HardwareBuffer(buffer) => hardware_buffers::read_back(picture, buffer),
        other => panic!("a decoder of Android has no {}", other.kind()),
    }
}

/// Decodes `stream` with both and compares every picture that comes. A
/// decoder may be a few units late, never wrong. What is late of
/// [`BROKEN`] units is not of this stream. Returns where the last picture was.
#[track_caller]
fn same_pictures(
    decoder: &mut MediaCodecDecoder,
    stream: &[EncodedFrame],
    what: &str,
) -> Option<SurfaceKind> {
    let mut reference = software(stream[0].codec);
    let expected: Vec<GpuFrame> = stream
        .iter()
        .map(|unit| reference.decode(unit).unwrap().expect("a picture a unit"))
        .collect();
    let mut times = Vec::with_capacity(stream.len());
    let mut shown = Vec::with_capacity(stream.len());
    let mut layout = None;
    for (index, unit) in stream.iter().enumerate() {
        let what = format!("{what}, unit {index}");
        let started = Instant::now();
        let picture = decoder.decode(unit);
        times.push(started.elapsed());
        let Some(got) = picture.unwrap_or_else(|error| panic!("{what}: {error}")) else {
            continue;
        };
        if got.timestamp == BROKEN {
            continue;
        }
        let wanted = expected
            .iter()
            .find(|wanted| wanted.timestamp == got.timestamp)
            .unwrap_or_else(|| panic!("{what}: a picture of {}", got.timestamp));
        let size = |picture: &GpuFrame| (picture.width, picture.height);
        assert_eq!(size(&got), size(wanted), "{what}");
        assert!(samples(&got) == samples(wanted), "{what}: other samples");
        layout = Some(got.surface.kind());
        shown.push(got.timestamp);
    }
    assert!(shown.is_sorted_by(|a, b| a < b), "{what}: {shown:?}");
    assert!(
        shown.len() + MOST_HELD_BACK >= stream.len(),
        "{what}: {shown:?} of {}",
        stream.len()
    );
    let (first, rest) = times.split_first().expect("a unit");
    let mean = rest.iter().sum::<Duration>() / rest.len().max(1) as u32;
    println!(
        "{what}: {} of {} pictures, {layout:?}, first call {first:?}, then mean {mean:?}, longest {:?}",
        shown.len(),
        stream.len(),
        rest.iter().max()
    );
    layout
}

/// Gives `decoder` whole keyframes after broken units, until it says that it
/// is broken or gives a picture. The stream after it starts anew.
///
/// Neither is a fault: a decoder may stop working at a broken unit and say
/// nothing, which is found when it takes no more, and the H.264 decoder of
/// the emulator covers the damage up in the keyframe after it as well.
#[track_caller]
fn settle(decoder: &mut MediaCodecDecoder, keyframe: &EncodedFrame) {
    for count in 1..=MAX_UNITS_IN_FLIGHT + 1 {
        match decoder.decode(keyframe) {
            Ok(None) => {}
            Ok(Some(_)) | Err(DecodeError::Corrupt(_)) => {
                println!("settled after {count} keyframes");
                return;
            }
            Err(other) => panic!("{other}"),
        }
    }
    panic!("no picture, and no word of it");
}

/// Every size, as NV12 and, where it is even, as I420: of an odd picture
/// Android 16 leaves the last chroma column and row of I420 unwritten.
fn sizes(make: impl Fn(u32, u32, usize) -> Vec<EncodedFrame>, codec: Codec, all: &[(u32, u32)]) {
    for (width, height) in all {
        let stream = make(*width, *height, 12);
        let even = width % 2 == 0 && height % 2 == 0;
        let i420 = even.then_some(color::PLANAR);
        for color_format in [color::SEMI_PLANAR].into_iter().chain(i420) {
            let Some(decoder) = listed(codec, &[color_format]) else {
                return;
            };
            let what = format!("{codec} {width}x{height}, layout {color_format}");
            same_pictures(&mut made(&decoder, *width, *height), &stream, &what);
        }
    }
}

#[test]
#[ignore = "needs the codecs of a phone or an emulator"]
fn h264_is_decoded_to_the_pictures_of_the_software_decoder() {
    sizes(
        h264,
        Codec::H264,
        &[
            (320, 180),
            (640, 480),
            (854, 480),
            (1366, 768),
            (1920, 1080),
        ],
    );
}

#[test]
#[ignore = "needs the codecs of a phone or an emulator"]
fn av1_is_decoded_to_the_pictures_of_the_software_decoder() {
    sizes(
        av1,
        Codec::Av1,
        // Small ones: `rav1e` without optimisation makes them slowly.
        &[(320, 180), (641, 361), (854, 480)],
    );
}

/// A decoder that lists no layout that is read is asked for the flexible
/// one. What it answers is a picture that is read, or a refusal that sends
/// the stream on to the software.
#[test]
#[ignore = "needs the codecs of a phone or an emulator"]
fn a_layout_of_the_decoders_own_is_read_or_refused() {
    let Some(decoder) = listed(Codec::H264, &[]) else {
        return;
    };
    let stream = h264(320, 180, 8);
    let first = made(&decoder, 320, 180).decode(&stream[0]);
    println!("the flexible layout: {first:?}");
    match first {
        Err(DecodeError::UnsupportedFormat { .. }) => {}
        _ => {
            same_pictures(&mut made(&decoder, 320, 180), &stream, "flexible");
        }
    }
}

/// H.265 has no software decoder to compare with.
#[test]
#[ignore = "needs the codecs of a phone or an emulator"]
fn h265_is_decoded_to_the_colours_it_was_made_of() {
    let Some(mut decoder) = hardware(Codec::H265, 320, 180) else {
        return;
    };
    let mut shown = 0;
    for (index, unit) in h265_fields().iter().enumerate() {
        let started = Instant::now();
        let picture = decoder.decode(unit).expect("a unit that is whole");
        println!("H.265 unit {index}: {:?}", started.elapsed());
        if let Some(picture) = picture {
            assert_eq!((picture.width, picture.height), (320, 180));
            assert_fields(&samples(&picture), &format!("unit {index}"));
            shown += 1;
        }
    }
    assert!(shown > 0, "no picture at all");
}

/// A share changes its size, and with it its parameter sets, at a keyframe:
/// one decoder goes on with the new stream, and with the old one again.
#[test]
#[ignore = "needs the codecs of a phone or an emulator"]
fn a_stream_that_changes_at_a_keyframe_is_followed() {
    for codec in [Codec::H264, Codec::Av1] {
        let make = if codec == Codec::H264 { h264 } else { av1 };
        let (small, large) = (make(320, 180, 8), make(854, 480, 8));
        let Some(mut decoder) = hardware(codec, 320, 180) else {
            continue;
        };
        for (stream, what) in [
            (&small, "small"),
            (&large, "large"),
            (&small, "small again"),
        ] {
            same_pictures(&mut decoder, stream, &format!("{codec} {what}"));
        }
    }
}

/// After a flush nothing of the stream before comes, and a delta frame is
/// refused.
#[test]
#[ignore = "needs the codecs of a phone or an emulator"]
fn a_flush_leaves_nothing_of_the_stream_before() {
    let Some(mut decoder) = hardware(Codec::H264, 320, 180) else {
        return;
    };
    let stream = h264(320, 180, 8);
    for unit in &stream[..4] {
        decoder.decode(unit).expect("a unit that is whole");
    }
    assert!(decoder.flush().expect("a flush").is_none());
    let refused = decoder.decode(&stream[4]).expect_err("no keyframe");
    assert!(matches!(refused, DecodeError::Corrupt(_)), "{refused}");
    same_pictures(&mut decoder, &stream, "after the flush");
}

/// What a peer sends is not trusted: a broken unit is an answer and no
/// crash, and the next keyframe is decoded.
#[test]
#[ignore = "needs the codecs of a phone or an emulator"]
fn a_broken_stream_is_refused_and_a_keyframe_mends_it() {
    for codec in [Codec::H264, Codec::Av1] {
        let make = if codec == Codec::H264 { h264 } else { av1 };
        let stream = make(320, 180, 8);
        let Some(mut decoder) = hardware(codec, 320, 180) else {
            continue;
        };
        let unit = |keyframe: bool, data: Vec<u8>| EncodedFrame {
            codec,
            keyframe,
            timestamp: BROKEN,
            data,
        };
        // A stream does not start with a delta frame, nor with nothing.
        for (what, broken) in [
            ("a delta frame first", stream[1].clone()),
            ("an empty unit", unit(true, Vec::new())),
            ("noise", unit(true, vec![0xff; 400])),
            ("start codes only", unit(true, [0, 0, 0, 1].repeat(40))),
        ] {
            let error = decoder.decode(&broken).expect_err(what);
            assert!(
                matches!(error, DecodeError::Corrupt(_)),
                "{codec} {what}: {error}"
            );
        }
        same_pictures(&mut decoder, &stream, &format!("{codec} after the noise"));

        let mut answers = [0; 3];
        let mut count = |answer: Result<Option<GpuFrame>, DecodeError>| match answer {
            Ok(Some(_)) => answers[0] += 1,
            Ok(None) => answers[1] += 1,
            Err(DecodeError::Corrupt(_)) => answers[2] += 1,
            Err(other) => panic!("{codec}: {other}"),
        };
        let (key, delta) = (&stream[0].data, &stream[1].data);
        for end in (0..key.len()).step_by(key.len() / 12 + 1) {
            count(decoder.decode(&unit(true, key[..end].to_vec())));
        }
        settle(&mut decoder, &unit(true, key.clone()));
        same_pictures(&mut decoder, &stream, &format!("{codec} after the cuts"));

        for at in (0..delta.len()).step_by(delta.len() / 12 + 1) {
            let mut data = delta.clone();
            data[at] ^= 0xff;
            count(decoder.decode(&unit(true, key.clone())));
            count(decoder.decode(&unit(false, data)));
        }
        println!("{codec} broken: pictures, nothing, errors: {answers:?}");
        settle(&mut decoder, &unit(true, key.clone()));
        same_pictures(
            &mut decoder,
            &stream,
            &format!("{codec} after the noise in it"),
        );

        // A unit of another codec is told apart.
        let mut other = stream[0].clone();
        other.codec = Codec::H265;
        assert!(matches!(
            decoder.decode(&other),
            Err(DecodeError::WrongCodec { .. })
        ));
    }
}

/// A unit that does not fit into a buffer of the codec is refused with both
/// lengths, or decoded where the buffers are that large.
#[test]
#[ignore = "needs the codecs of a phone or an emulator"]
fn a_unit_larger_than_a_buffer_is_refused_and_a_keyframe_mends_it() {
    let Some(mut decoder) = hardware(Codec::H264, 320, 180) else {
        return;
    };
    const LARGEST: usize = MAX_ENCODED_FRAME_BYTES;
    let stream = h264(320, 180, 8);
    same_pictures(&mut decoder, &stream, "before");
    let mut large = stream[1].clone();
    large.data.resize(LARGEST, 0);
    match decoder.decode(&large) {
        Err(DecodeError::FrameTooLarge { len, max }) => {
            println!("a buffer of the codec has {max} bytes");
            assert!(len == LARGEST && max < len);
        }
        other => println!("a unit of {LARGEST} bytes: {other:?}"),
    }
    same_pictures(&mut decoder, &stream, "after the large unit");
}

/// Two streams are watched at once.
#[test]
#[ignore = "needs the codecs of a phone or an emulator"]
fn two_decoders_do_not_disturb_each_other() {
    let threads: Vec<_> = [(320, 180), (640, 480)]
        .into_iter()
        .map(|(width, height)| {
            std::thread::spawn(move || {
                let Some(mut decoder) = hardware(Codec::H264, width, height) else {
                    return;
                };
                let stream = h264(width, height, 40);
                same_pictures(&mut decoder, &stream, &format!("{width}x{height} of two"));
            })
        })
        .collect();
    for thread in threads {
        thread.join().expect("the thread of a decoder");
    }
}

/// The registry of a phone takes MediaCodec first, and goes on to the
/// software when the system does not make what it lists.
#[test]
#[ignore = "needs the codecs of a phone or an emulator"]
fn the_registry_takes_the_phone_first_and_the_software_after_it() {
    let registry = |decoders: Vec<HardwareDecoder>| {
        let mut registry = Registry::with_builtin();
        registry
            .register_decoder(Box::new(MediaCodecDecoderFactory::new(decoders)))
            .expect("the backend of the platform");
        registry
    };
    let layouts = [color::SEMI_PLANAR];
    let here: Vec<HardwareDecoder> = [Codec::H264, Codec::H265]
        .into_iter()
        .filter_map(|codec| listed(codec, &layouts))
        .collect();
    let missing = HardwareDecoder {
        name: "no.such.decoder".to_owned(),
        ..here[0].clone()
    };
    let phone = registry(here);
    for codec in [Codec::H264, Codec::H265] {
        let started = Instant::now();
        let found = phone.probe_hardware_decoder(codec).expect("a decoder");
        assert_eq!(found.backend, Backend::MediaCodec);
        println!("{codec} was found in {:?}", started.elapsed());
    }
    let without = registry(vec![missing]);
    let created = without
        .create_decoder(&DecoderConfig::new(Codec::H264))
        .expect("the software decoder");
    assert_eq!(created.candidate.backend, Backend::OpenH264);
    assert!(matches!(
        created.failed[0].error,
        CreateError::Unavailable { .. }
    ));
}
