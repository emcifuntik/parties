//! What needs the GPU but no Direct3D device: capabilities, the error
//! paths, object lifetimes, intra refresh and the sequence policy on real
//! streams.
//!
//! Run with `cargo test -p parties-nvcodec --test hardware -- --ignored
//! --nocapture --test-threads 1` on a machine with an NVIDIA GPU.

mod common;

use std::panic::{AssertUnwindSafe, catch_unwind};

use common::{MovingPicture, encode_stream};
use parties_nvcodec::cuda::{Context, Cuda};
use parties_nvcodec::nvdec::{
    ChromaFormat, Cuvid, DisplayInfo, HostDecoder, PacketFlags, Parser, ParserEvents,
    ParserOptions, PictureParams, VideoFormat,
};
use parties_nvcodec::nvenc::{
    BufferFormat, ConstantBitrate, EncoderConfig, FrameRate, Input, Nvenc, Picture, PictureType,
    Refresh,
};
use parties_nvcodec::{Codec, Error, Result};

fn gpu() -> (Cuda, Context, Nvenc, Cuvid) {
    let cuda = Cuda::load().expect("the CUDA driver");
    let context = cuda
        .create_context(&cuda.device(0).expect("a device"))
        .expect("a context");
    let nvenc = Nvenc::load().expect("NVENC");
    let cuvid = Cuvid::load(&cuda).expect("cuvid");
    (cuda, context, nvenc, cuvid)
}

fn config(codec: Codec, width: u32, height: u32) -> EncoderConfig {
    let frame_rate = FrameRate::fps(60);
    EncoderConfig::low_latency(
        codec,
        width,
        height,
        frame_rate,
        ConstantBitrate::with_buffer_of_frames(4_000_000, frame_rate, 2, 50_000),
        60 * 120,
    )
}

#[test]
#[ignore = "needs an NVIDIA GPU"]
fn reports_what_the_gpu_encodes_and_decodes() {
    let (cuda, context, nvenc, cuvid) = gpu();
    let device = cuda.device(0).expect("a device");
    println!(
        "device: {} ({} MiB), CUDA driver {}, NVENC API {} (crate built for {}), \
         opaque decode entry points: {}",
        device.name().expect("a name"),
        device.total_memory().expect("memory") >> 20,
        cuda.driver_version().expect("a version"),
        nvenc.driver_api_version(),
        parties_nvcodec::nvenc::API_VERSION,
        cuvid.has_opaque_output(),
    );
    assert!(device.adapter_luid().expect("a LUID query").is_some() || !cfg!(windows));

    let session = nvenc.open_session_cuda(&context).expect("a session");
    let encode = session.all_capabilities().expect("encode capabilities");
    for caps in &encode {
        let profiles: Vec<String> = caps.profiles.iter().map(ToString::to_string).collect();
        println!(
            "encode {}: {}x{} to {}x{}, {} MB/frame, {} MB/s, B-frames {}, 10-bit {}, 4:4:4 {}, \
             4:2:2 {}, lossless {}, intra refresh {}, dynamic bitrate {}, dynamic resolution {}, \
             custom VBV {}, lookahead {}, engines {}\n  profiles: {}\n  inputs: {:?}",
            caps.codec,
            caps.min_width,
            caps.min_height,
            caps.max_width,
            caps.max_height,
            caps.max_macroblocks_per_frame,
            caps.max_macroblocks_per_second,
            caps.max_b_frames,
            caps.ten_bit,
            caps.yuv444,
            caps.yuv422,
            caps.lossless,
            caps.intra_refresh,
            caps.dynamic_bitrate,
            caps.dynamic_resolution,
            caps.custom_vbv_buffer,
            caps.lookahead,
            caps.encoder_engines,
            profiles.join(", "),
            caps.input_formats,
        );
        assert!(caps.max_width >= 1920 && caps.max_height >= 1080);
        assert!(caps.input_formats.contains(&BufferFormat::Nv12));
        assert!(caps.input_formats.contains(&BufferFormat::Argb));
        assert!(!caps.profiles.is_empty());
        assert!(caps.dynamic_bitrate && caps.custom_vbv_buffer);
    }
    assert!(encode.iter().any(|caps| caps.codec == Codec::H264));

    let decode = cuvid
        .all_decode_capabilities(&context)
        .expect("decode capabilities");
    for caps in &decode {
        println!(
            "decode {} {:?} {}-bit: {}x{} to {}x{}, {} MB, output mask {:#06x} (opaque NV12 {}), \
             engines {}",
            caps.codec,
            caps.chroma,
            caps.bit_depth,
            caps.min_width,
            caps.min_height,
            caps.max_width,
            caps.max_height,
            caps.max_macroblocks,
            caps.output_format_mask,
            caps.opaque_nv12_output(),
            caps.decoder_engines,
        );
    }
    assert!(decode.iter().any(|caps| {
        caps.codec == Codec::H264 && caps.chroma == ChromaFormat::Yuv420 && caps.bit_depth == 8
    }));
    let memory = context.memory_info().expect("memory info");
    assert!(memory.free <= memory.total && memory.total > 0);
}

/// The driver allows a handful of encoder sessions at a time. Opening and
/// refusing far more than that in a row only works if a refused session is
/// closed.
#[test]
#[ignore = "needs an NVIDIA GPU"]
fn a_refused_configuration_leaves_no_session_behind() {
    let (_cuda, context, nvenc, _cuvid) = gpu();
    let mut refusal = None;
    for _ in 0..64 {
        let session = nvenc.open_session_cuda(&context).expect("a session");
        // Valid on its face, larger than any encoder takes.
        let error = session
            .into_encoder(&config(Codec::H264, 16_384, 16_384))
            .expect_err("the driver refuses 16384 x 16384");
        assert!(matches!(error, Error::Nvenc { .. }), "{error}");
        assert!(!error.is_device_lost() && !error.is_not_available());
        refusal = Some(error);
    }
    println!("refused 64 times with: {}", refusal.expect("an error"));

    // A configuration that is wrong on its face never reaches the driver.
    let session = nvenc.open_session_cuda(&context).expect("a session");
    let error = session
        .into_encoder(&config(Codec::H264, 0, 720))
        .expect_err("zero width");
    assert!(matches!(error, Error::InvalidArgument(_)));

    // And sessions that work can still be opened after all that.
    let encoder = nvenc
        .open_session_cuda(&context)
        .expect("a session")
        .into_encoder(&config(Codec::H264, 1280, 720))
        .expect("an encoder");
    let error = encoder
        .create_input_buffer(BufferFormat::Yuv444)
        .expect_err("not writable");
    assert!(matches!(error, Error::Unsupported(_)));
}

#[test]
#[ignore = "needs an NVIDIA GPU"]
fn objects_of_a_session_may_be_dropped_in_any_order_and_on_any_thread() {
    let (_cuda, context, nvenc, _cuvid) = gpu();
    let mut picture = MovingPicture::new(1280, 720);
    picture.draw(0);

    // The encoder goes first, its buffers later, on another thread.
    let mut encoder = nvenc
        .open_session_cuda(&context)
        .expect("a session")
        .into_encoder(&config(Codec::Hevc, 1280, 720))
        .expect("an encoder");
    let mut input = encoder
        .create_input_buffer(BufferFormat::Nv12)
        .expect("an input buffer");
    let mut output = encoder
        .create_bitstream_buffer()
        .expect("a bitstream buffer");
    let spare = encoder
        .create_bitstream_buffer()
        .expect("a bitstream buffer");
    input
        .write_nv12(&picture.luma, 1280, &picture.chroma, 1280)
        .expect("a picture");
    let length = encoder
        .encode(Input::Buffer(&input), &mut output, &Picture::default())
        .expect("a frame")
        .len();
    assert!(length > 0);
    let headers = encoder.sequence_headers().expect("headers");
    assert!(!headers.is_empty() && headers.len() <= 512);
    drop(encoder);
    std::thread::spawn(move || {
        drop(output);
        drop(input);
        drop(spare);
    })
    .join()
    .expect("the buffers drop on another thread");

    // The whole encoder moves to another thread and works there.
    let mut encoder = nvenc
        .open_session_cuda(&context)
        .expect("a session")
        .into_encoder(&config(Codec::H264, 1280, 720))
        .expect("an encoder");
    let mut input = encoder
        .create_input_buffer(BufferFormat::Nv12)
        .expect("an input buffer");
    let mut output = encoder
        .create_bitstream_buffer()
        .expect("a bitstream buffer");
    std::thread::spawn(move || {
        input
            .write_nv12(&picture.luma, 1280, &picture.chroma, 1280)
            .expect("a picture");
        let frame = encoder
            .encode(Input::Buffer(&input), &mut output, &Picture::default())
            .expect("a frame");
        assert!(frame.is_keyframe());
    })
    .join()
    .expect("the encoder works on another thread");
}

#[test]
#[ignore = "needs an NVIDIA GPU"]
fn buffers_of_another_session_are_refused_before_the_driver_sees_them() {
    let (_cuda, context, nvenc, _cuvid) = gpu();
    let open = |width, height| {
        nvenc
            .open_session_cuda(&context)
            .expect("a session")
            .into_encoder(&config(Codec::H264, width, height))
            .expect("an encoder")
    };
    let mut first = open(1280, 720);
    let second = open(1280, 720);
    let input = first
        .create_input_buffer(BufferFormat::Nv12)
        .expect("an input buffer");
    let mut output = first.create_bitstream_buffer().expect("a bitstream buffer");
    let foreign_input = second
        .create_input_buffer(BufferFormat::Nv12)
        .expect("an input buffer");
    let mut foreign_output = second
        .create_bitstream_buffer()
        .expect("a bitstream buffer");

    let error = first
        .encode(
            Input::Buffer(&foreign_input),
            &mut output,
            &Picture::default(),
        )
        .expect_err("a foreign input");
    assert!(matches!(error, Error::InvalidArgument(_)));
    let error = first
        .encode(
            Input::Buffer(&input),
            &mut foreign_output,
            &Picture::default(),
        )
        .expect_err("a foreign output");
    assert!(matches!(error, Error::InvalidArgument(_)));
    // The session is none the worse for it.
    first
        .encode(Input::Buffer(&input), &mut output, &Picture::default())
        .expect("a frame");
}

#[test]
#[ignore = "needs an NVIDIA GPU"]
fn intra_refresh_replaces_keyframes_and_a_keyframe_can_still_be_forced() {
    let (_cuda, context, nvenc, cuvid) = gpu();
    for codec in Codec::ALL {
        let session = nvenc.open_session_cuda(&context).expect("a session");
        let supported = session
            .capabilities(codec)
            .expect("capabilities")
            .intra_refresh;
        let mut config = config(codec, 1280, 720);
        config.refresh = Refresh::IntraRefresh {
            period: 60,
            frames: 15,
        };
        let mut encoder = match session.into_encoder(&config) {
            Ok(encoder) => encoder,
            Err(error) => {
                println!("{codec}: intra refresh refused (capability {supported}): {error}");
                assert!(
                    !supported,
                    "{codec} advertises intra refresh and refuses it: {error}"
                );
                continue;
            }
        };
        let mut input = encoder
            .create_input_buffer(BufferFormat::Nv12)
            .expect("an input buffer");
        let mut output = encoder
            .create_bitstream_buffer()
            .expect("a bitstream buffer");
        let mut decoder = HostDecoder::new(&cuvid, &context, codec).expect("a decoder");
        let mut picture = MovingPicture::new(1280, 720);
        let mut keyframes = Vec::new();
        let mut refresh_pictures = 0;
        let mut decoded = 0;
        for frame in 0..150usize {
            picture.draw(frame);
            input
                .write_nv12(&picture.luma, 1280, &picture.chroma, 1280)
                .expect("a picture");
            let bitstream = encoder
                .encode(
                    Input::Buffer(&input),
                    &mut output,
                    &Picture {
                        timestamp: frame as u64,
                        force_keyframe: frame == 100,
                    },
                )
                .expect("a frame");
            if bitstream.is_keyframe() {
                keyframes.push(frame);
            }
            if bitstream.picture_type() == PictureType::IntraRefresh {
                refresh_pictures += 1;
            }
            let access_unit = bitstream.to_vec();
            drop(bitstream);
            decoder
                .decode(&access_unit, frame as i64, |_| decoded += 1)
                .expect("decodes");
        }
        println!(
            "{codec}: intra refresh accepted (capability {supported}); keyframes at {keyframes:?}, \
             {refresh_pictures} pictures reported as intra refresh, {decoded} of 150 decoded"
        );
        assert_eq!(keyframes, [0, 100], "{codec}");
        assert_eq!(decoded, 150, "{codec}");
    }
}

#[test]
#[ignore = "needs an NVIDIA GPU"]
fn a_new_resolution_rebuilds_the_decoder_and_a_repeated_one_does_not() {
    let (_cuda, context, nvenc, cuvid) = gpu();
    for codec in Codec::ALL {
        let small =
            encode_stream(&nvenc, &context, codec, 1280, 720, 12, 3_000_000).expect("a stream");
        // 1080 rows are coded as 1088: the visible size comes from the
        // display area.
        let large =
            encode_stream(&nvenc, &context, codec, 1920, 1080, 12, 6_000_000).expect("a stream");
        let mut decoder = HostDecoder::new(&cuvid, &context, codec).expect("a decoder");
        let mut sizes = Vec::new();
        for (stream, expected) in [
            (&small, (1280, 720)),
            (&large, (1920, 1080)),
            (&small, (1280, 720)),
            (&small, (1280, 720)),
        ] {
            for (index, access_unit) in stream.iter().enumerate() {
                let mut frames = 0;
                decoder
                    .decode(access_unit, index as i64, |frame| {
                        frames += 1;
                        assert_eq!((frame.width, frame.height), expected, "{codec}");
                        assert_eq!(frame.luma.len(), (frame.width * frame.height) as usize);
                    })
                    .expect("decodes");
                assert_eq!(frames, 1, "{codec}");
            }
            sizes.push(expected);
        }
        let stats = decoder.stats();
        println!(
            "{codec}: 4 streams (720p, 1080p, 720p, 720p): {} sequences, decoder created {} \
             times, reused {} times",
            stats.sequences, stats.decoder_creations, stats.decoder_reuses
        );
        // One decoder per change of size, and none for the stream that
        // repeats the size before it.
        assert_eq!(stats.decoder_creations, 3, "{codec}");
        assert_eq!(
            stats.sequences,
            stats.decoder_creations + stats.decoder_reuses,
            "{codec}"
        );
        assert_eq!(stats.frames, 48, "{codec}");
    }
}

/// A handler that fails, or panics, at a chosen picture.
struct Failing {
    cuvid: Cuvid,
    context: Context,
    decoder: Option<parties_nvcodec::nvdec::Decoder>,
    pictures: u32,
    fail_at: Option<u32>,
    panic_at: Option<u32>,
    displayed: u32,
}

impl ParserEvents for Failing {
    fn sequence(&mut self, format: &VideoFormat) -> Result<u32> {
        use parties_nvcodec::nvdec::{DecoderConfig, Deinterlace, OutputEngine, SurfaceFormat};
        let surfaces = format.min_decode_surfaces + 4;
        self.decoder = None;
        self.decoder = Some(parties_nvcodec::nvdec::Decoder::new(
            &self.cuvid,
            &self.context,
            &DecoderConfig {
                codec: format.codec.expect("a codec of this crate"),
                coded_width: format.coded_width,
                coded_height: format.coded_height,
                chroma: format.chroma.expect("a chroma format"),
                bit_depth: format.bit_depth_luma,
                decode_surfaces: surfaces,
                output: SurfaceFormat::Nv12,
                display_area: Some(format.display_area),
                target_width: format.coded_width,
                target_height: format.coded_height,
                output_surfaces: 2,
                max_width: 0,
                max_height: 0,
                deinterlace: Deinterlace::Weave,
                engine: OutputEngine::VideoProcessor,
            },
        )?);
        Ok(surfaces)
    }

    fn decode(&mut self, picture: &mut PictureParams<'_>) -> Result<()> {
        self.pictures += 1;
        if self.fail_at == Some(self.pictures) {
            return Err(Error::InvalidArgument("the handler refuses this picture"));
        }
        if self.panic_at == Some(self.pictures) {
            panic!("the handler panics at this picture");
        }
        self.decoder.as_mut().expect("a decoder").decode(picture)
    }

    fn display(&mut self, info: &DisplayInfo) -> Result<()> {
        let mapped = self.decoder.as_mut().expect("a decoder").map(info)?;
        assert!(mapped.pitch() >= mapped.width());
        self.displayed += 1;
        Ok(())
    }
}

#[test]
#[ignore = "needs an NVIDIA GPU"]
fn a_handler_that_fails_or_panics_surfaces_from_parse_and_the_parser_survives() {
    let (_cuda, context, nvenc, cuvid) = gpu();
    let stream =
        encode_stream(&nvenc, &context, Codec::H264, 1280, 720, 8, 3_000_000).expect("a stream");
    let flags = PacketFlags {
        end_of_picture: true,
        discontinuity: false,
    };
    let mut parser = Parser::new(&cuvid, Codec::H264, ParserOptions::default()).expect("a parser");
    let mut handler = Failing {
        cuvid: cuvid.clone(),
        context: context.clone(),
        decoder: None,
        pictures: 0,
        fail_at: Some(3),
        panic_at: Some(5),
        displayed: 0,
    };

    let mut outcomes = Vec::new();
    for (index, access_unit) in stream.iter().enumerate() {
        let outcome = catch_unwind(AssertUnwindSafe(|| {
            parser.parse(access_unit, index as i64, flags, &mut handler)
        }));
        outcomes.push(match outcome {
            Ok(Ok(())) => "ok",
            Ok(Err(Error::InvalidArgument(_))) => "failed",
            Ok(Err(other)) => panic!("unexpected error: {other}"),
            Err(_) => "panicked",
        });
    }
    println!(
        "outcomes per access unit: {outcomes:?}, displayed {}",
        handler.displayed
    );
    // cuvid itself reports success for the access unit whose callback
    // failed; the failure and the panic still come out of `parse`.
    assert_eq!(
        outcomes,
        ["ok", "ok", "failed", "ok", "panicked", "ok", "ok", "ok"]
    );
    assert_eq!(handler.pictures, 8);
    parser.flush(&mut handler).expect("flushes");
    drop(parser);
}

#[test]
#[ignore = "needs an NVIDIA GPU"]
fn bytes_that_are_no_bitstream_do_no_harm() {
    let (_cuda, context, nvenc, cuvid) = gpu();
    for codec in Codec::ALL {
        let stream =
            encode_stream(&nvenc, &context, codec, 1280, 720, 6, 3_000_000).expect("a stream");
        let mut decoder = HostDecoder::new(&cuvid, &context, codec).expect("a decoder");
        let mut seed = 0x1234_5678u32;
        let mut frames = 0;
        let mut errors = Vec::new();
        for round in 0..32 {
            let garbage: Vec<u8> = (0..4096)
                .map(|_| {
                    seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                    (seed >> 24) as u8
                })
                .collect();
            if let Err(error) = decoder.decode(&garbage, round, |_| frames += 1) {
                // Refused, which is not the same as a lost device.
                assert!(!error.is_device_lost(), "{error}");
                errors.push(error.to_string());
            }
        }
        let _ = decoder.decode(&[], 0, |_| frames += 1);
        let noise_frames = frames;
        errors.dedup();

        // The same decoder still decodes a real stream that starts with a
        // keyframe.
        let mut recovered = 0;
        for (index, access_unit) in stream.iter().enumerate() {
            if decoder
                .decode(access_unit, index as i64, |_| recovered += 1)
                .is_err()
            {
                break;
            }
        }
        println!(
            "{codec}: 32 packets of noise gave {noise_frames} frames and these errors: {errors:?}; the same decoder then decoded {recovered} of {} real frames",
            stream.len()
        );
        assert_eq!(noise_frames, 0, "{codec}");
        assert_eq!(recovered, stream.len(), "{codec}");
    }
}
