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

use parties_encdec::backends::openh264::{OpenH264Decoder, OpenH264Encoder};
use parties_encdec::backends::software_av1::SoftwareAv1Decoder;
use parties_encdec::backends::video_toolbox::{
    CoreVideoBuffer, VideoToolboxDecoder, hardware_decodes,
};
use parties_encdec::{
    Backend, Codec, CreateError, DecodeError, DecoderConfig, DrawingCard, EncodedFrame,
    EncoderConfig, GpuFrame, I420Frame, Nv12Pool, Platform, Registry, Surface, SurfaceKind,
    VideoDecoder, VideoEncoder,
};
use rav1e::prelude::{ChromaSampling, Config, Context, EncoderStatus, FrameType};

/// A picture whose three planes all move with `t`.
fn picture(width: u32, height: u32, t: usize) -> I420Frame {
    let (w, h) = (width as usize, height as usize);
    let (cw, ch) = (w.div_ceil(2), h.div_ceil(2));
    let plane = |w: usize, h: usize, value: &dyn Fn(usize, usize) -> usize| -> Vec<u8> {
        (0..h)
            .flat_map(|row| (0..w).map(move |column| (column, row)))
            .map(|(column, row)| (16 + value(column, row) % 200) as u8)
            .collect()
    };
    let y = plane(w, h, &|column, row| (column * 3 + row * 2 + t * 7) / 4);
    let u = plane(cw, ch, &|column, _| (column * 5 + t * 3) / 4);
    let v = plane(cw, ch, &|_, row| (row * 5 + t * 11) / 4);
    I420Frame::from_planes(width, height, &y, w, &u, &v, cw).expect("a valid picture")
}

/// A keyframe and `count - 1` delta frames of H.264.
fn h264(width: u32, height: u32, count: usize) -> Vec<EncodedFrame> {
    let mut encoder = OpenH264Encoder::new(&EncoderConfig {
        fps: 30,
        bitrate: 4_000_000,
        preferred_codec: Codec::H264,
        ..EncoderConfig::new(width, height)
    })
    .expect("the encoder");
    (0..count)
        .filter_map(|index| {
            let source = GpuFrame::from_i420(picture(width, height, index), 1000 + index as i64);
            encoder.encode(&source, index == 0).expect("encodes")
        })
        .collect()
}

/// A keyframe and `count - 1` delta frames of AV1.
fn av1(width: u32, height: u32, count: usize) -> Vec<EncodedFrame> {
    let mut config = rav1e::prelude::EncoderConfig::with_speed_preset(10);
    config.width = width as usize;
    config.height = height as usize;
    config.chroma_sampling = ChromaSampling::Cs420;
    config.low_latency = true;
    config.min_key_frame_interval = 0;
    config.max_key_frame_interval = 1000;
    config.quantizer = 80;
    let mut context: Context<u8> = Config::new()
        .with_encoder_config(config)
        .with_threads(1)
        .new_context()
        .expect("a valid encoder configuration");
    for index in 0..count {
        let source = picture(width, height, index);
        let mut frame = context.new_frame();
        let stride = width as usize;
        for (plane, (samples, stride)) in frame.planes.iter_mut().zip([
            (source.y(), stride),
            (source.u(), stride.div_ceil(2)),
            (source.v(), stride.div_ceil(2)),
        ]) {
            plane.copy_from_raw_u8(samples, stride, 1);
        }
        context.send_frame(frame).expect("takes the frame");
    }
    context.flush();
    let mut stream = Vec::new();
    loop {
        match context.receive_packet() {
            Ok(packet) => stream.push(EncodedFrame {
                codec: Codec::Av1,
                keyframe: packet.frame_type == FrameType::KEY,
                timestamp: 1000 + packet.input_frameno as i64,
                data: packet.data,
            }),
            Err(EncoderStatus::Encoded) => {}
            Err(EncoderStatus::LimitReached) => return stream,
            Err(status) => panic!("the encoder failed: {status:?}"),
        }
    }
}

fn software(codec: Codec) -> Box<dyn VideoDecoder> {
    let config = DecoderConfig::new(codec);
    match codec {
        Codec::H264 => Box::new(OpenH264Decoder::new(&config).expect("the software decoder")),
        _ => Box::new(SoftwareAv1Decoder::new(&config).expect("the software decoder")),
    }
}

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

/// Four fields of one colour each, 320x180: a keyframe and two delta frames
/// by libx265, as hexadecimal. No encoder of H.265 can be built with cargo
/// alone, so these few hundred bytes stand for one.
const H265_FIELDS: [&str; 3] = [
    "0000000140010c01ffff01600000030090000003000003003c92809000000001\
         42010101600000030090000003000003003ca00a080b9f7964a924caf0168080\
         000003008000000f04000000014401c172b462400000012801af0cd9d7718028\
         628efffe7227fff956ffff8a5877670e2aca4ebe966c9cd0793dfefffe3091bf\
         c8a2294f7ea07380ef56b000062cd572536dc370bef73e89e73469090c948389\
         fb9a928537e888f53b01185dc39593aed259aa890501dab4004a6e846ff0201a\
         2d73e1d32bfffbc22b757b2f9c36788137a3feabfc43fcad9f112ba65fb745be\
         691806080815e4daaf65f386cf10cf99ee86cbdb6c508fea2ed7b23c0ec0a14d\
         9d8000a7fc000003000012a00000030000030002adb9859e528ccb4e4a56b82d\
         61ba4f1f5c3f4c002e09d24d220014b0938a60c8ba3d974838d843ff23dc0085\
         bf179a3f400793c13970de3b157ea0062414cb0f542588424bbbf76a465a0063\
         bfdbf8c27ad674a1d09f3814d0199472bda006b2472c0ba23fec1c8379eb52f2\
         9faa3cb18016ca0906f99d809374892450c0000003000003000ae00000030000\
         0f28",
    "000000010201d0097e10c619b6f4a96c37f0f3e838eb57784a930cf706225145\
         80",
    "000000010201d011ffd443061936f4a96c37f0f3e838eb57784a930d431bd130",
];

/// H.265 has no software decoder to compare with. What the four fields hold
/// was read with another decoder (FFmpeg's).
#[test]
fn h265_is_decoded_to_the_colours_it_was_made_of() {
    for on_card in [false, true] {
        let Some(mut decoder) = hardware(Codec::H265, on_card) else {
            return;
        };
        for (index, hex) in H265_FIELDS.iter().enumerate() {
            let unit = EncodedFrame {
                codec: Codec::H265,
                keyframe: index == 0,
                timestamp: index as i64,
                data: (0..hex.len())
                    .step_by(2)
                    .map(|at| u8::from_str_radix(&hex[at..at + 2], 16).expect("hexadecimal"))
                    .collect(),
            };
            let picture = decoder.decode(&unit).unwrap().expect("a picture");
            assert_eq!((picture.width, picture.height), (320, 180));
            let held = samples(&picture);
            for (x, y, wanted) in [
                (80, 45, (95, 114, 90)),
                (240, 45, (101, 95, 187)),
                (80, 135, (89, 189, 105)),
                (240, 135, (208, 128, 128)),
            ] {
                let chroma = y / 2 * 160 + x / 2;
                let got = (held.y()[y * 320 + x], held.u()[chroma], held.v()[chroma]);
                assert_eq!(got, wanted, "unit {index} at {x}, {y}");
            }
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
