//! The VideoToolbox decoder on macOS, on streams made in the test: H.264 by
//! OpenH264, AV1 by `rav1e`. A bitstream defines its pictures exactly, so
//! every picture is compared, sample by sample, with that of the software
//! decoder of the same codec.
//!
//! These run in the usual tests: they open no window and ask the user for
//! nothing. A codec the machine does not decode in hardware (AV1 before the
//! M3, all of them on most virtual machines) is said and passed over.

#![cfg(all(
    target_os = "macos",
    feature = "software-h264",
    feature = "software-av1"
))]

mod streams;

use parties_encdec::backends::video_toolbox::{
    CoreVideoBuffer, VideoToolboxDecoder, hardware_decodes,
};
use parties_encdec::{
    Backend, Codec, CreateError, DecodeError, DecoderConfig, DrawingCard, EncodedFrame, GpuFrame,
    I420Frame, Nv12Pool, Platform, Registry, Surface, SurfaceKind, VideoDecoder,
};
use streams::{assert_fields, av1, h264, h265_fields, software};

/// A decoder that copies its pictures into memory, or leaves them where
/// they were decoded. `None`, said, where the machine has none.
fn hardware(codec: Codec, on_card: bool) -> Option<VideoToolboxDecoder> {
    if !hardware_decodes(codec) {
        println!("this machine does not decode {codec} in hardware: not tested");
        return None;
    }
    let config = DecoderConfig {
        card: on_card.then(|| DrawingCard::new((0, 0), true)),
        ..DecoderConfig::new(codec)
    };
    Some(VideoToolboxDecoder::new(&config).expect("the decoder is made"))
}

/// The samples of a picture, wherever it is.
fn samples(picture: &GpuFrame) -> I420Frame {
    match &picture.surface {
        Surface::Nv12(planes) => planes.to_i420().expect("I420"),
        Surface::PixelBuffer(buffer) => {
            let held = buffer
                .buffer
                .downcast_ref::<CoreVideoBuffer>()
                .expect("what the decoder puts in the handle");
            assert_eq!(
                held.size(),
                (buffer.layout.surface_width, buffer.layout.surface_height)
            );
            assert!(!held.as_ptr().is_null());
            held.to_nv12(&Nv12Pool::new(1), picture.width, picture.height)
                .expect("the buffer is read")
                .to_i420()
                .expect("I420")
        }
        other => panic!("a picture of the hardware is not {}", other.kind()),
    }
}

/// Decodes `stream` with both and compares every picture.
fn same_pictures(decoder: &mut VideoToolboxDecoder, stream: &[EncodedFrame], what: &str) {
    let mut reference = software(stream[0].codec);
    for (index, unit) in stream.iter().enumerate() {
        let what = format!("{what}, unit {index}");
        let expected = reference.decode(unit).unwrap().expect("a picture a unit");
        let got = decoder
            .decode(unit)
            .unwrap_or_else(|error| panic!("{what}: {error}"))
            .unwrap_or_else(|| panic!("{what}: no picture"));
        assert_eq!(got.timestamp, unit.timestamp, "{what}");
        assert_eq!(
            (got.width, got.height),
            (expected.width, expected.height),
            "{what}"
        );
        let (got, expected) = (
            samples(&got),
            expected.as_i420().expect("in memory").clone(),
        );
        assert!(got == expected, "{what}: the samples differ");
    }
}

/// Every codec and size, in memory and where they were decoded.
fn sizes(make: impl Fn(u32, u32, usize) -> Vec<EncodedFrame>, codec: Codec, all: &[(u32, u32)]) {
    for (width, height) in all {
        let stream = make(*width, *height, 3);
        assert_eq!(stream.len(), 3);
        for on_card in [false, true] {
            let Some(mut decoder) = hardware(codec, on_card) else {
                return;
            };
            let what = format!("{codec} {width}x{height}, on the card: {on_card}");
            same_pictures(&mut decoder, &stream, &what);
        }
    }
}

#[test]
fn h264_is_decoded_to_the_pictures_of_the_software_decoder() {
    sizes(
        h264,
        Codec::H264,
        &[(320, 180), (640, 480), (1366, 768), (1920, 1080)],
    );
}

#[test]
fn av1_is_decoded_to_the_pictures_of_the_software_decoder() {
    sizes(
        av1,
        Codec::Av1,
        // Small ones: `rav1e` without optimisation makes them slowly.
        &[(320, 180), (641, 361), (640, 480)],
    );
}

/// H.265 has no software decoder to compare with.
#[test]
fn h265_is_decoded_to_the_colours_it_was_made_of() {
    for on_card in [false, true] {
        let Some(mut decoder) = hardware(Codec::H265, on_card) else {
            return;
        };
        for (index, unit) in h265_fields().iter().enumerate() {
            let picture = decoder.decode(unit).unwrap().expect("a picture");
            assert_eq!((picture.width, picture.height), (320, 180));
            assert_fields(&samples(&picture), &format!("unit {index}"));
        }
    }
}

/// Every client of Parties encodes in BT.709 and says so in no stream, and
/// the system guesses by the size of the picture: the buffer says it.
#[test]
fn a_picture_on_the_card_says_its_matrix_whatever_its_size() {
    for (width, height) in [(320, 180), (640, 480), (1920, 1080)] {
        let Some(mut decoder) = hardware(Codec::H264, true) else {
            return;
        };
        let picture = decoder.decode(&h264(width, height, 1)[0]).unwrap();
        let Some(Surface::PixelBuffer(buffer)) = picture.map(|picture| picture.surface) else {
            panic!("no picture on the card");
        };
        let held = buffer.buffer.downcast_ref::<CoreVideoBuffer>().unwrap();
        assert!(held.is_bt709(), "{width}x{height}");
    }
}

/// A share changes its size, and with it its parameter sets, at a keyframe:
/// one decoder goes on with the new stream, and with the old one again.
#[test]
fn a_stream_that_changes_at_a_keyframe_is_followed() {
    for codec in [Codec::H264, Codec::Av1] {
        let make = if codec == Codec::H264 { h264 } else { av1 };
        let (small, large) = (make(320, 180, 3), make(640, 360, 3));
        let Some(mut decoder) = hardware(codec, true) else {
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

/// The pictures somebody holds stay as they are while the decoder goes on:
/// the system does not write into a buffer that is held.
#[test]
fn a_picture_that_is_held_is_not_written_again() {
    let Some(mut decoder) = hardware(Codec::H264, true) else {
        return;
    };
    let stream = h264(320, 180, 24);
    let held: Vec<(GpuFrame, I420Frame)> = stream
        .iter()
        .map(|unit| {
            let picture = decoder.decode(unit).unwrap().expect("a picture");
            let seen = samples(&picture);
            (picture, seen)
        })
        .collect();
    // They also outlive the decoder.
    drop(decoder);
    for (index, (picture, seen)) in held.iter().enumerate() {
        assert!(samples(picture) == *seen, "picture {index} was written");
        assert_eq!(picture.surface.kind(), SurfaceKind::PixelBuffer);
    }
}

/// What a peer sends is not trusted: every broken unit is an error, and the
/// next keyframe is decoded.
#[test]
fn a_broken_stream_is_refused_and_a_keyframe_mends_it() {
    for codec in [Codec::H264, Codec::Av1] {
        let stream = if codec == Codec::H264 {
            h264(320, 180, 4)
        } else {
            av1(320, 180, 4)
        };
        let Some(mut decoder) = hardware(codec, false) else {
            continue;
        };
        let unit = |keyframe: bool, data: Vec<u8>| EncodedFrame {
            codec,
            keyframe,
            timestamp: 0,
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
        // Every cut of a keyframe, and every byte turned over in a delta
        // frame: an answer, whatever it is, and no crash.
        let key = &stream[0].data;
        for end in (0..key.len()).step_by(key.len() / 40 + 1) {
            let _ = decoder.decode(&unit(true, key[..end].to_vec()));
        }
        for at in (0..stream[1].data.len()).step_by(stream[1].data.len() / 40 + 1) {
            let mut data = stream[1].data.clone();
            data[at] ^= 0xff;
            let _ = decoder.decode(&stream[0]);
            let _ = decoder.decode(&unit(false, data));
        }
        same_pictures(&mut decoder, &stream, &format!("{codec} after the cuts"));
        // A unit of another codec is told apart.
        let mut other = stream[0].clone();
        other.codec = Codec::H265;
        assert!(matches!(
            decoder.decode(&other),
            Err(DecodeError::WrongCodec { .. })
        ));
    }
}

/// The registry of a Mac takes the hardware first, and what it does not
/// have goes to the software.
#[test]
fn the_registry_takes_the_hardware_first() {
    let registry = Registry::with_builtin();
    assert_eq!(registry.platform(), Platform::MacOs);
    for codec in Codec::ALL {
        let made = registry.create_decoder(&DecoderConfig::new(codec));
        if hardware_decodes(codec) {
            let made = made.expect("a decoder");
            assert_eq!(made.candidate.backend, Backend::VideoToolbox, "{codec}");
            assert_eq!(
                registry.probe_hardware_decoder(codec).unwrap().backend,
                Backend::VideoToolbox
            );
        } else {
            assert!(matches!(
                VideoToolboxDecoder::new(&DecoderConfig::new(codec)),
                Err(CreateError::UnsupportedCodec { .. })
            ));
            assert_eq!(made.is_ok(), codec != Codec::H265, "{codec}");
        }
    }
}
