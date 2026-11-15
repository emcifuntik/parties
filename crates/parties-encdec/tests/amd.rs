//! The AMD backend (`backends::amf`): what it sets, which runs everywhere;
//! how it reads the errors of `parties-amf` and how its factory fails
//! without a device, which run on Windows without a GPU; and the encoder
//! and decoder themselves, which need an AMD GPU and are ignored.
//!
//! The C++ AMF backend has no tests; these are written from its behaviour.
//! The GPU tests are run with
//! `cargo test -p parties-encdec --test amd -- --ignored`.

use parties_encdec::backends::amf::{
    AMD_VENDOR_ID, MIN_QUERY_TIMEOUT_MS, amf_needs_reinit, amf_parameters, decoder_adapter,
    decoder_codecs, encoder_codecs, hevc_vbv_outside_reinit_ratio, query_timeout_ms_for_fps,
};
use parties_encdec::backends::vendor::ProfileLevel;
use parties_encdec::probe::{Adapter, GpuVendor};
use parties_encdec::{Codec, CodecSet, EncoderConfig, make_stream_cbr_rate_control};

fn stream_config(width: u32, height: u32, fps: u32, bitrate: u32) -> EncoderConfig {
    EncoderConfig {
        fps,
        bitrate,
        ..EncoderConfig::new(width, height)
    }
}

#[test]
fn amf_gets_the_settings_of_the_cpp_encoder() {
    let parameters = amf_parameters(&stream_config(1920, 1080, 60, 8_000_000), Codec::H264);
    let rate = make_stream_cbr_rate_control(8_000_000, 60);
    assert_eq!(parameters.codec, Codec::H264);
    assert_eq!((parameters.width, parameters.height), (1920, 1080));
    assert_eq!(parameters.fps, 60);
    assert_eq!(parameters.target_bitrate, 8_000_000);
    assert_eq!(parameters.peak_bitrate, 8_000_000);
    assert_eq!(parameters.vbv_buffer_bits, 266_666);
    assert_eq!(parameters.max_frame_bits, rate.max_frame_bits);
    assert_eq!(parameters.keyframe_interval, 7_200);
    assert_eq!(parameters.query_timeout_ms, 17);
    assert_eq!(parameters.profile_level, ProfileLevel::DriverChooses);

    let unset = amf_parameters(&stream_config(1280, 720, 0, 500_000), Codec::Av1);
    assert_eq!(unset.fps, 30);
    assert_eq!(unset.vbv_buffer_bits, 50_000, "the floor");
    assert_eq!(unset.query_timeout_ms, 34);
}

#[test]
fn the_query_waits_one_frame_interval_and_at_least_the_floor() {
    assert_eq!(query_timeout_ms_for_fps(30), 34);
    assert_eq!(query_timeout_ms_for_fps(60), 17);
    assert_eq!(query_timeout_ms_for_fps(240), MIN_QUERY_TIMEOUT_MS);
    assert_eq!(query_timeout_ms_for_fps(0), 34);
}

#[test]
fn hevc_is_made_anew_past_half_again_and_others_follow_when_applied() {
    assert!(!hevc_vbv_outside_reinit_ratio(1_500_000, 1_000_000));
    assert!(hevc_vbv_outside_reinit_ratio(1_500_001, 1_000_000));
    assert!(hevc_vbv_outside_reinit_ratio(600_000, 1_000_000));

    // H.265: the VBV stays sized for the bitrate of the last init.
    assert_eq!(
        amf_needs_reinit(true, true, 1_400_000, 1_000_000),
        (false, 1_000_000)
    );
    assert_eq!(
        amf_needs_reinit(true, true, 2_000_000, 1_000_000),
        (true, 1_000_000)
    );
    // H.264 and AV1: an applied VBV follows the bitrate.
    assert_eq!(
        amf_needs_reinit(false, true, 5_000_000, 1_000_000),
        (false, 5_000_000)
    );
    // Refused: the H.265 rule.
    assert_eq!(
        amf_needs_reinit(false, false, 1_200_000, 1_000_000),
        (false, 1_000_000)
    );
    assert_eq!(
        amf_needs_reinit(false, false, 5_000_000, 1_000_000),
        (true, 1_000_000)
    );
}

#[test]
fn amd_is_reported_only_with_an_amd_adapter() {
    let amd = Adapter {
        vendor: GpuVendor::Amd,
        software: false,
    };
    let nvidia = Adapter {
        vendor: GpuVendor::Nvidia,
        software: false,
    };
    assert_eq!(encoder_codecs(&[]), None);
    assert_eq!(encoder_codecs(&[nvidia]), None);
    assert_eq!(encoder_codecs(&[nvidia, amd]), Some(CodecSet::ALL));
    assert_eq!(decoder_codecs(&[nvidia]), None);
    assert_eq!(decoder_codecs(&[amd]), Some(CodecSet::ALL));
}

#[test]
fn the_decoder_device_is_on_the_render_adapter_when_it_is_amd() {
    let adapters = [
        (0x10DE, 1_u64),
        (AMD_VENDOR_ID, 2),
        (AMD_VENDOR_ID, 3),
        (0x8086, 4),
    ];
    assert_eq!(decoder_adapter(&adapters, Some(3)), Some(2));
    assert_eq!(decoder_adapter(&adapters, Some(2)), Some(1));
    // The render device is not AMD, or unknown: the first AMD adapter.
    assert_eq!(decoder_adapter(&adapters, Some(1)), Some(1));
    assert_eq!(decoder_adapter(&adapters, Some(99)), Some(1));
    assert_eq!(decoder_adapter(&adapters, None), Some(1));
    // No AMD adapter.
    assert_eq!(decoder_adapter(&[(0x10DE, 1)], Some(1)), None);
    assert_eq!(decoder_adapter(&[], None), None);
}

/// What runs on Windows without touching a GPU.
#[cfg(windows)]
mod windows_only {
    use parties_amf::{AmfResult, Error, Rate, Unavailable};
    use parties_encdec::backends::amf::{AmfEncoderFactory, amf_config, amf_parameters, classify};
    use parties_encdec::backends::vendor::Failure;
    use parties_encdec::probe::{Adapter, GpuVendor};
    use parties_encdec::{Backend, Codec, CodecSet, CreateError, EncoderConfig, Registry};

    #[test]
    fn the_amf_configuration_carries_the_parameters() {
        for (codec, amf) in [
            (Codec::H264, parties_amf::Codec::H264),
            (Codec::H265, parties_amf::Codec::Hevc),
            (Codec::Av1, parties_amf::Codec::Av1),
        ] {
            for fps in [0, 30, 60, 144] {
                let config = EncoderConfig {
                    fps,
                    bitrate: 6_000_000,
                    ..EncoderConfig::new(1280, 720)
                };
                let parameters = amf_parameters(&config, codec);
                let made = amf_config(&parameters);
                assert_eq!(made.codec, amf);
                assert_eq!((made.width, made.height), (1280, 720));
                assert_eq!(
                    (made.frame_rate.num, made.frame_rate.den),
                    (parameters.fps, 1)
                );
                assert_eq!(made.rate_control.target_bitrate, 6_000_000);
                assert_eq!(made.rate_control.peak_bitrate, 6_000_000);
                assert_eq!(
                    made.rate_control.vbv_buffer_bits,
                    parameters.vbv_buffer_bits
                );
                assert_eq!(made.rate_control.max_frame_bits, parameters.max_frame_bits);
                assert_eq!(made.keyframe_interval, parameters.keyframe_interval);
                // The rule of this crate and that of the wrapper agree.
                assert_eq!(
                    made.query_timeout_ms,
                    parties_amf::query_timeout_ms(Rate::new(parameters.fps, 1))
                );
            }
        }
    }

    #[test]
    fn amf_errors_are_classified() {
        let call = |result| Error::Call {
            call: "AMFComponent::Init",
            result,
        };
        assert_eq!(
            classify(&call(AmfResult::CodecNotSupported)),
            Failure::UnsupportedCodec
        );
        assert_eq!(
            classify(&call(AmfResult::EncoderNotPresent)),
            Failure::UnsupportedCodec
        );
        assert_eq!(
            classify(&call(AmfResult::NotSupported)),
            Failure::UnsupportedCodec
        );
        assert!(matches!(
            classify(&call(AmfResult::InvalidResolution)),
            Failure::UnsupportedFormat(_)
        ));
        assert_eq!(
            classify(&call(AmfResult::OutOfMemory)),
            Failure::Failed {
                operation: "AMFComponent::Init",
                code: 6
            }
        );
        assert_eq!(
            classify(&Error::Property {
                property: "TargetBitrate",
                result: AmfResult::Fail
            }),
            Failure::Failed {
                operation: "TargetBitrate",
                code: 1
            }
        );
        assert!(matches!(
            classify(&Error::NotAvailable(Unavailable::UnsupportedPlatform)),
            Failure::Unavailable(_)
        ));
    }

    /// The real factory, registered as on an AMD machine, fails without a
    /// device before it loads the runtime, and the selection moves on to
    /// software. Nothing here touches the GPU.
    #[cfg(feature = "software-h264")]
    #[test]
    fn without_a_device_amf_steps_aside_for_openh264() {
        let mut registry = Registry::with_software();
        registry
            .register_encoder(Box::new(AmfEncoderFactory::with_adapters(vec![Adapter {
                vendor: GpuVendor::Amd,
                software: false,
            }])))
            .expect("registered");
        let created = registry
            .create_encoder(&EncoderConfig {
                preferred_codec: Codec::H264,
                allowed_codecs: CodecSet::of(Codec::H264),
                ..EncoderConfig::new(320, 240)
            })
            .expect("an encoder");
        assert_eq!(created.candidate.backend, Backend::OpenH264);
        assert_eq!(created.failed.len(), 1);
        assert_eq!(created.failed[0].candidate.backend, Backend::Amf);
        assert!(matches!(
            created.failed[0].error,
            CreateError::Unavailable {
                backend: Backend::Amf,
                ..
            }
        ));
    }
}

#[cfg(windows)]
mod gpu_common;

/// The encoder and decoder on an AMD GPU. Every test here is ignored.
#[cfg(windows)]
mod gpu {
    use super::gpu_common::{
        STEP, bgra, check_round_trip, config, d3d12_device, device, encode_from_pool,
        encode_textures, frame, i420_of, removable_device, remove, software_decoder,
        software_h264_stream, try_texture,
    };
    use parties_encdec::backends::amf::{AmfDecoder, AmfEncoder};
    use parties_encdec::backends::vendor::MAX_REGISTERED_INPUTS;
    use parties_encdec::{
        Backend, Codec, CodecSet, DecodeError, DecoderConfig, EncodeError, EncodedFrame,
        EncoderConfig, GpuFrame, NativeHandle, Registry, Surface, VideoDecoder, VideoEncoder,
    };

    fn round_trip(codec: Codec) {
        let device = device();
        let (width, height) = (640, 360);
        let mut encoder =
            AmfEncoder::new(&config(&device, width, height, 3_000_000, codec), codec).expect("AMF");
        assert_eq!(encoder.info().codec, codec);
        let units = encode_textures(&mut encoder, &device, (width, height), 30, |i| i == 0);
        assert!(units.len() >= 20, "most frames come out: {}", units.len());
        assert!(units[0].keyframe);
        // What the runtime refused is reported, not fatal.
        eprintln!("rejected: {:?}", encoder.rejected_properties());
        let mut decoder = AmfDecoder::new(&DecoderConfig::new(codec)).expect("AMF");
        assert!(check_round_trip(&mut decoder, &units, (width, height), 28.0) >= 15);
        if let Some(mut software) = software_decoder(codec) {
            assert!(check_round_trip(software.as_mut(), &units, (width, height), 28.0) >= 15);
        }
    }

    #[test]
    #[ignore = "needs a GPU"]
    fn amf_round_trips_h264() {
        round_trip(Codec::H264);
    }

    #[test]
    #[ignore = "needs a GPU"]
    fn amf_round_trips_h265() {
        round_trip(Codec::H265);
    }

    #[test]
    #[ignore = "needs a GPU"]
    fn amf_round_trips_av1() {
        round_trip(Codec::Av1);
    }

    #[test]
    #[ignore = "needs a GPU"]
    fn amf_takes_i420_pictures() {
        let device = device();
        let (width, height) = (320, 240);
        let mut encoder = AmfEncoder::new(
            &config(&device, width, height, 2_000_000, Codec::H264),
            Codec::H264,
        )
        .expect("AMF");
        let mut units = Vec::new();
        for index in 0..20 {
            let picture = i420_of(&bgra(width, height, index), width, height);
            let frame = GpuFrame::from_i420(picture, i64::from(index) * STEP);
            units.extend(encoder.encode(&frame, index == 0).expect("encoded"));
        }
        assert!(units.len() >= 15);
        let mut decoder = software_decoder(Codec::H264).expect("OpenH264");
        assert!(check_round_trip(decoder.as_mut(), &units, (width, height), 28.0) >= 10);
    }

    #[test]
    #[ignore = "needs a GPU"]
    fn amf_changes_bitrate() {
        let device = device();
        let (width, height) = (1280, 720);
        let mut encoder = AmfEncoder::new(
            &config(&device, width, height, 6_000_000, Codec::H264),
            Codec::H264,
        )
        .expect("AMF");
        let size = |units: Vec<EncodedFrame>| -> usize {
            units.iter().skip(10).map(|unit| unit.data.len()).sum()
        };
        let high = size(encode_from_pool(
            &mut encoder,
            &device,
            (width, height),
            60,
            3,
        ));
        encoder.set_bitrate(600_000);
        let low = size(encode_from_pool(
            &mut encoder,
            &device,
            (width, height),
            60,
            3,
        ));
        assert!(low * 3 < high, "high {high} bytes, low {low} bytes");
    }

    #[test]
    #[ignore = "needs a GPU"]
    fn amf_hevc_asks_for_a_new_encoder_past_half_again() {
        let device = device();
        let mut encoder = AmfEncoder::new(
            &config(&device, 1280, 720, 4_000_000, Codec::H265),
            Codec::H265,
        )
        .expect("AMF");
        encoder.set_bitrate(5_000_000);
        assert!(!encoder.needs_reinit());
        encoder.set_bitrate(8_000_000);
        assert!(encoder.needs_reinit());
    }

    #[test]
    #[ignore = "needs a GPU"]
    fn amf_forces_keyframes() {
        let device = device();
        let (width, height) = (640, 360);
        let mut encoder = AmfEncoder::new(
            &config(&device, width, height, 2_000_000, Codec::H264),
            Codec::H264,
        )
        .expect("AMF");
        let units = encode_textures(&mut encoder, &device, (width, height), 40, |i| i == 20);
        let start = units
            .iter()
            .position(|unit| unit.keyframe && unit.timestamp >= 20 * STEP)
            .expect("the forced keyframe came out");
        let mut decoder = software_decoder(Codec::H264).expect("OpenH264");
        assert!(decoder.decode(&units[start]).expect("decodes").is_some());
    }

    #[test]
    #[ignore = "needs a GPU"]
    fn amf_wraps_a_pool_and_copies_the_rest() {
        let device = device();
        let (width, height) = (640, 360);
        let mut encoder = AmfEncoder::new(
            &config(&device, width, height, 2_000_000, Codec::H264),
            Codec::H264,
        )
        .expect("AMF");
        let _ = encode_from_pool(&mut encoder, &device, (width, height), 12, 3);
        assert_eq!(encoder.registered_inputs(), 3);
        assert!(!encoder.copies_inputs());
        let _ = encode_textures(&mut encoder, &device, (width, height), 6, |_| false);
        assert_eq!(encoder.registered_inputs(), MAX_REGISTERED_INPUTS);
        assert!(encoder.copies_inputs());
        assert_eq!(encoder.dropped_inputs(), 0);
    }

    #[test]
    #[ignore = "needs a GPU"]
    fn amf_refuses_another_size() {
        let device = device();
        let mut encoder = AmfEncoder::new(
            &config(&device, 640, 360, 2_000_000, Codec::H264),
            Codec::H264,
        )
        .expect("AMF");
        let pixels = bgra(320, 240, 0);
        let texture = try_texture(&device, 320, 240, &pixels).expect("a texture");
        assert!(matches!(
            encoder.encode(&frame(texture, 320, 240, 0), false),
            Err(EncodeError::FrameSize { .. })
        ));
    }

    #[test]
    #[ignore = "needs a GPU"]
    fn amf_reports_a_lost_device() {
        let (device12, device) = removable_device();
        let (width, height) = (640, 360);
        let mut encoder = AmfEncoder::new(
            &config(&device, width, height, 2_000_000, Codec::H264),
            Codec::H264,
        )
        .expect("AMF on Direct3D 11 on 12");
        let _ = encode_textures(&mut encoder, &device, (width, height), 5, |i| i == 0);
        remove(&device12);
        let pixels = bgra(width, height, 6);
        let mut lost = false;
        for index in 0..10 {
            let Some(texture) = try_texture(&device, width, height, &pixels) else {
                lost = true;
                break;
            };
            if let Err(EncodeError::DeviceLost { .. }) =
                encoder.encode(&frame(texture, width, height, 6 + index), false)
            {
                lost = true;
                break;
            }
        }
        assert!(lost, "the loss surfaced as DeviceLost");
    }

    #[test]
    #[ignore = "needs a GPU"]
    fn amf_decodes_into_memory_with_one_host_copy_per_picture() {
        let units = software_h264_stream(640, 360, 30);
        let mut decoder = AmfDecoder::new(&DecoderConfig::new(Codec::H264)).expect("AMF");
        let checked = check_round_trip(&mut decoder, &units, (640, 360), 30.0);
        assert!(checked >= 20);
        assert_eq!(decoder.host_copies(), checked as u64);
    }

    #[test]
    #[ignore = "needs a GPU"]
    fn amf_decoder_takes_the_render_adapter() {
        let config = DecoderConfig {
            device: Some(NativeHandle::new(d3d12_device())),
            ..DecoderConfig::new(Codec::H264)
        };
        let mut decoder = AmfDecoder::new(&config).expect("AMF");
        let picture = software_h264_stream(320, 240, 5)
            .iter()
            .find_map(|unit| decoder.decode(unit).expect("decodes"))
            .expect("a picture");
        // The Direct3D 12 interop of the C++ is not ported: memory output,
        // NV12 from the decoder's pool.
        assert!(matches!(picture.surface, Surface::Nv12(_)));
    }

    #[test]
    #[ignore = "needs a GPU"]
    fn amf_decoder_follows_a_resolution_change() {
        let mut decoder = AmfDecoder::new(&DecoderConfig::new(Codec::H264)).expect("AMF");
        let mut sizes = Vec::new();
        for (width, height) in [(320, 240), (640, 360)] {
            for unit in software_h264_stream(width, height, 5) {
                if let Some(picture) = decoder.decode(&unit).expect("decodes") {
                    sizes.push((picture.width, picture.height));
                }
            }
        }
        assert!(sizes.contains(&(320, 240)));
        assert!(sizes.contains(&(640, 360)));
    }

    #[test]
    #[ignore = "needs a GPU"]
    fn amf_decoder_survives_garbage_and_recovers_at_a_keyframe() {
        let mut decoder = AmfDecoder::new(&DecoderConfig::new(Codec::H264)).expect("AMF");
        let garbage = EncodedFrame {
            codec: Codec::H264,
            keyframe: false,
            timestamp: 0,
            data: vec![0, 0, 0, 1, 0x41, 0xff, 0x13, 0x77, 0x00, 0x42],
        };
        assert!(!matches!(
            decoder.decode(&garbage),
            Err(DecodeError::DeviceLost { .. })
        ));
        let mut recovered = false;
        for unit in software_h264_stream(320, 240, 5) {
            recovered |= decoder.decode(&unit).ok().flatten().is_some();
        }
        recovered |= decoder.flush().ok().flatten().is_some();
        assert!(recovered);
    }

    #[test]
    #[ignore = "needs a GPU"]
    fn the_builtin_registry_picks_amf_on_an_amd_machine() {
        let device = device();
        let created = Registry::with_builtin()
            .create_encoder(&EncoderConfig {
                allowed_codecs: CodecSet::of(Codec::H264),
                ..config(&device, 640, 360, 2_000_000, Codec::H264)
            })
            .expect("an encoder");
        assert_eq!(created.candidate.backend, Backend::Amf);
    }
}
