//! The NVIDIA backend (`backends::nvidia`): what it sets, which runs
//! everywhere; how it reads the errors of `parties-nvcodec` and how its
//! factory fails without a device, which run on Windows without a GPU; and
//! the encoder and decoder themselves, which need an NVIDIA GPU and are
//! ignored.
//!
//! The C++ NVENC and NVDEC backends have no tests; these are written from
//! their behaviour. The GPU tests are run with
//! `cargo test -p parties-encdec --test nvidia -- --ignored`.

use parties_encdec::backends::nvidia::{
    NVDEC_PRESENTATION_SURFACES, NvdecOutput, NvencMultiPass, NvencPreset, NvencTuning,
    decoder_codecs, encoder_codecs, falls_back_to_host, frame_timestamp, nvdec_output,
    nvenc_parameters, nvenc_rate, nvenc_timestamp,
};
use parties_encdec::backends::vendor::{Failure, ProfileLevel};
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
fn nvenc_gets_the_settings_of_the_cpp_encoder() {
    let parameters = nvenc_parameters(&stream_config(1920, 1080, 60, 8_000_000), Codec::H265);
    assert_eq!(parameters.codec, Codec::H265);
    assert_eq!((parameters.width, parameters.height), (1920, 1080));
    assert_eq!(parameters.fps, 60);
    assert_eq!(parameters.preset, NvencPreset::P4);
    assert_eq!(parameters.tuning, NvencTuning::UltraLowLatency);
    assert_eq!(parameters.fallback_tuning, NvencTuning::LowLatency);
    assert_eq!(parameters.multi_pass, NvencMultiPass::Disabled);
    assert!(parameters.spatial_aq);
    // Constant bitrate with a VBV of two frame intervals.
    assert_eq!(parameters.average_bitrate, 8_000_000);
    assert_eq!(parameters.max_bitrate, 8_000_000);
    assert_eq!(parameters.vbv_buffer_size, 266_666);
    let rate = make_stream_cbr_rate_control(8_000_000, 60);
    assert_eq!(parameters.vbv_initial_delay, rate.vbv_initial_delay);
    // A keyframe every two minutes, no B-frames, headers with each one.
    assert_eq!(parameters.gop_length, 7_200);
    assert_eq!(parameters.idr_period, 7_200);
    assert_eq!(parameters.frame_interval_p, 1);
    assert!(parameters.repeat_headers);
    assert!(!parameters.qp_limits);
    assert!(!parameters.filler_data);
    assert_eq!(parameters.profile_level, ProfileLevel::DriverChooses);
}

#[test]
fn a_low_bitrate_keeps_the_vbv_floor_and_no_rate_means_30() {
    let low = nvenc_parameters(&stream_config(1280, 720, 60, 500_000), Codec::H264);
    assert_eq!(low.vbv_buffer_size, 50_000);
    let unset = nvenc_parameters(&stream_config(1280, 720, 0, 2_000_000), Codec::Av1);
    assert_eq!(unset.fps, 30);
    assert_eq!(unset.gop_length, 3_600);
}

#[test]
fn a_bitrate_change_resizes_the_vbv_at_the_encoders_rate() {
    let (bitrate, vbv, initial) = nvenc_rate(6_000_000, 30);
    let rate = make_stream_cbr_rate_control(6_000_000, 30);
    assert_eq!(bitrate, 6_000_000);
    assert_eq!(vbv, 400_000);
    assert_eq!(vbv, rate.vbv_buffer_size);
    assert_eq!(initial, rate.vbv_initial_delay);
}

#[test]
fn timestamps_survive_the_unsigned_round_trip() {
    for timestamp in [0, 1, 333_333, -1, -333_333, i64::MIN, i64::MAX] {
        assert_eq!(frame_timestamp(nvenc_timestamp(timestamp)), timestamp);
    }
    assert_eq!(nvenc_timestamp(-1), u64::MAX);
    assert_eq!(nvenc_timestamp(42), 42);
}

#[test]
fn nvidia_is_reported_only_with_an_nvidia_adapter() {
    let nvidia = Adapter {
        vendor: GpuVendor::Nvidia,
        software: false,
    };
    let intel = Adapter {
        vendor: GpuVendor::Intel,
        software: false,
    };
    assert_eq!(encoder_codecs(&[]), None);
    assert_eq!(encoder_codecs(&[intel]), None);
    assert_eq!(encoder_codecs(&[intel, nvidia]), Some(CodecSet::ALL));
    assert_eq!(decoder_codecs(&[intel]), None);
    assert_eq!(decoder_codecs(&[nvidia]), Some(CodecSet::ALL));
}

#[test]
fn the_decoder_renders_into_d3d12_when_it_can_and_falls_back_to_memory() {
    assert_eq!(nvdec_output(true), NvdecOutput::D3d12);
    assert_eq!(nvdec_output(false), NvdecOutput::Host);
    assert_eq!(NVDEC_PRESENTATION_SURFACES, 4);
    assert!(falls_back_to_host(Failure::Unavailable("no interop")));
    assert!(falls_back_to_host(Failure::UnsupportedFormat("no RGBA")));
    assert!(falls_back_to_host(Failure::Failed {
        operation: "cuImportExternalMemory",
        code: 1
    }));
    assert!(!falls_back_to_host(Failure::DeviceLost));
}

/// What runs on Windows without touching a GPU: the configuration handed
/// to `parties-nvcodec`, the reading of its errors, and a factory that
/// fails before it loads anything.
#[cfg(windows)]
mod windows_only {
    use parties_encdec::backends::nvidia::{
        NvencEncoderFactory, classify, nvenc_config, nvenc_parameters, picture_is_keyframe,
    };
    use parties_encdec::backends::vendor::Failure;
    use parties_encdec::probe::{Adapter, GpuVendor};
    use parties_encdec::{Backend, Codec, CodecSet, CreateError, EncoderConfig, Registry};
    use parties_nvcodec::nvenc::{
        ConstantBitrate, FrameRate, MultiPass, PictureType, Preset, Refresh, Tuning,
    };
    use parties_nvcodec::{Error, NvencStatus, Unavailable};

    #[test]
    fn the_nvcodec_configuration_carries_the_parameters() {
        let config = EncoderConfig {
            fps: 60,
            bitrate: 8_000_000,
            ..EncoderConfig::new(1920, 1080)
        };
        let parameters = nvenc_parameters(&config, Codec::Av1);
        let nv = nvenc_config(&parameters);
        assert_eq!(nv.codec, parties_nvcodec::Codec::Av1);
        assert_eq!((nv.width, nv.height), (1920, 1080));
        assert_eq!(nv.frame_rate, FrameRate::fps(60));
        assert_eq!(nv.preset, Preset::P4);
        assert_eq!(nv.tuning, Tuning::UltraLowLatency);
        assert_eq!(nv.fallback_tuning, Some(Tuning::LowLatency));
        assert_eq!(nv.multi_pass, MultiPass::Disabled);
        assert!(nv.spatial_aq);
        assert_eq!(
            nv.rate_control,
            ConstantBitrate {
                bitrate: 8_000_000,
                buffer_bits: 266_666,
                initial_bits: parameters.vbv_initial_delay,
            }
        );
        assert_eq!(nv.refresh, Refresh::KeyframeInterval { frames: 7_200 });
        assert!(nv.repeat_headers);
        assert_eq!(nv.validate(), Ok(()));
    }

    #[test]
    fn idr_and_intra_pictures_are_keyframes() {
        assert!(picture_is_keyframe(PictureType::Idr));
        assert!(picture_is_keyframe(PictureType::Intra));
        assert!(!picture_is_keyframe(PictureType::Predicted));
        assert!(!picture_is_keyframe(PictureType::Bidirectional));
        assert!(!picture_is_keyframe(PictureType::IntraRefresh));
        assert!(!picture_is_keyframe(PictureType::Other(99)));
    }

    #[test]
    fn nvcodec_errors_are_classified() {
        use parties_nvcodec::sys::nvenc::{NV_ENC_ERR_DEVICE_NOT_EXIST, NV_ENC_ERR_INVALID_PARAM};

        let lost = Error::Nvenc {
            call: "NvEncEncodePicture",
            status: NvencStatus(NV_ENC_ERR_DEVICE_NOT_EXIST),
            detail: None,
        };
        assert_eq!(classify(&lost), Failure::DeviceLost);
        let refused = Error::Nvenc {
            call: "NvEncReconfigureEncoder",
            status: NvencStatus(NV_ENC_ERR_INVALID_PARAM),
            detail: Some("bad VBV".to_owned()),
        };
        assert_eq!(
            classify(&refused),
            Failure::Failed {
                operation: "NvEncReconfigureEncoder",
                code: i64::from(NV_ENC_ERR_INVALID_PARAM),
            }
        );
        // DXGI_ERROR_DEVICE_REMOVED.
        let removed = Error::Direct3D {
            call: "ID3D11Device::CreateTexture2D",
            hresult: 0x887A_0005,
        };
        assert_eq!(classify(&removed), Failure::DeviceLost);
        // E_OUTOFMEMORY: one call failed.
        let memory = Error::Direct3D {
            call: "ID3D11Device::CreateTexture2D",
            hresult: 0x8007_000E,
        };
        assert_eq!(
            classify(&memory),
            Failure::Failed {
                operation: "ID3D11Device::CreateTexture2D",
                code: i64::from(0x8007_000E_u32.cast_signed()),
            }
        );
        assert!(matches!(
            classify(&Error::NotAvailable(Unavailable::UnsupportedPlatform)),
            Failure::Unavailable(_)
        ));
        assert!(matches!(
            classify(&Error::Unsupported("AV1".to_owned())),
            Failure::Unavailable(_)
        ));
        assert_eq!(
            classify(&Error::UnsupportedStream("4:4:4")),
            Failure::UnsupportedFormat("4:4:4")
        );
        assert!(matches!(
            classify(&Error::EncoderReordered),
            Failure::SessionLost { .. }
        ));
        assert_eq!(
            classify(&Error::InvalidArgument("width")),
            Failure::Failed {
                operation: "width",
                code: -1
            }
        );
    }

    /// The real factory, registered as on an NVIDIA machine, fails without
    /// a device before it loads the driver, and the selection moves on to
    /// software. Nothing here touches the GPU.
    #[cfg(feature = "software-h264")]
    #[test]
    fn without_a_device_nvenc_steps_aside_for_openh264() {
        let mut registry = Registry::with_software();
        registry
            .register_encoder(Box::new(NvencEncoderFactory::with_adapters(vec![
                Adapter {
                    vendor: GpuVendor::Nvidia,
                    software: false,
                },
            ])))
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
        assert_eq!(created.failed[0].candidate.backend, Backend::Nvenc);
        assert!(matches!(
            created.failed[0].error,
            CreateError::Unavailable {
                backend: Backend::Nvenc,
                ..
            }
        ));
    }
}

#[cfg(windows)]
mod gpu_common;

/// The encoder and decoder on an NVIDIA GPU. Every test here is ignored.
#[cfg(windows)]
mod gpu {
    use super::gpu_common::{
        STEP, bgra, check_round_trip, config, d3d12_device, device, encode_from_pool,
        encode_textures, frame, i420_of, removable_device, remove, software_decoder,
        software_h264_stream, try_texture,
    };
    use parties_encdec::backends::d3d12::payload_of;
    use parties_encdec::backends::nvidia::{NvdecDecoder, NvdecOutput, NvencEncoder};
    use parties_encdec::backends::vendor::MAX_REGISTERED_INPUTS;
    use parties_encdec::{
        Backend, Codec, CodecSet, DecodeError, DecoderConfig, EncodeError, EncodedFrame,
        EncoderConfig, GpuFrame, NativeHandle, PixelFormat, Registry, StopToken, Surface,
        VideoDecoder, VideoEncoder,
    };

    fn host_decoder(codec: Codec) -> NvdecDecoder {
        let decoder = NvdecDecoder::new(&DecoderConfig::new(codec)).expect("NVDEC");
        assert_eq!(decoder.output(), NvdecOutput::Host);
        decoder
    }

    fn round_trip(codec: Codec) {
        let device = device();
        let (width, height) = (640, 360);
        let mut encoder =
            NvencEncoder::new(&config(&device, width, height, 3_000_000, codec), codec)
                .expect("NVENC");
        assert_eq!(encoder.info().codec, codec);
        let units = encode_textures(&mut encoder, &device, (width, height), 30, |i| i == 0);
        assert_eq!(units.len(), 30, "NVENC returns every frame at once");
        assert!(units[0].keyframe);
        assert!(units.iter().all(|unit| unit.codec == codec));
        // Every picture, against the source of its own unit. The floor
        // tells a picture that is one unit late from one that is not:
        // 26 dB against 51 dB and more on this pattern. At 28 dB it let
        // the software H.264 decoder pass while it handed out each picture
        // one unit late.
        let mut decoder = host_decoder(codec);
        assert_eq!(
            check_round_trip(&mut decoder, &units, (width, height), 40.0),
            30
        );
        if let Some(mut software) = software_decoder(codec) {
            assert_eq!(
                check_round_trip(software.as_mut(), &units, (width, height), 40.0),
                30
            );
        }
    }

    #[test]
    #[ignore = "needs a GPU"]
    fn nvenc_round_trips_h264() {
        round_trip(Codec::H264);
    }

    #[test]
    #[ignore = "needs a GPU"]
    fn nvenc_round_trips_h265() {
        round_trip(Codec::H265);
    }

    #[test]
    #[ignore = "needs a GPU"]
    fn nvenc_round_trips_av1() {
        round_trip(Codec::Av1);
    }

    #[test]
    #[ignore = "needs a GPU"]
    fn nvenc_takes_i420_pictures() {
        let device = device();
        let (width, height) = (320, 240);
        let mut encoder = NvencEncoder::new(
            &config(&device, width, height, 2_000_000, Codec::H264),
            Codec::H264,
        )
        .expect("NVENC");
        let mut units = Vec::new();
        for index in 0..20 {
            let picture = i420_of(&bgra(width, height, index), width, height);
            let frame = GpuFrame::from_i420(picture, i64::from(index) * STEP);
            units.extend(encoder.encode(&frame, index == 0).expect("encoded"));
        }
        assert_eq!(units.len(), 20);
        let mut decoder = host_decoder(Codec::H264);
        assert!(check_round_trip(&mut decoder, &units, (width, height), 28.0) >= 15);
    }

    #[test]
    #[ignore = "needs a GPU"]
    fn nvenc_changes_bitrate_in_place() {
        let device = device();
        let (width, height) = (1280, 720);
        let mut encoder = NvencEncoder::new(
            &config(&device, width, height, 6_000_000, Codec::H264),
            Codec::H264,
        )
        .expect("NVENC");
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
        assert!(!encoder.needs_reinit(), "NVENC reconfigures in place");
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
    fn nvenc_forces_keyframes() {
        let device = device();
        let (width, height) = (640, 360);
        let mut encoder = NvencEncoder::new(
            &config(&device, width, height, 2_000_000, Codec::H264),
            Codec::H264,
        )
        .expect("NVENC");
        let units = encode_textures(&mut encoder, &device, (width, height), 40, |i| i == 20);
        assert!(units[20].keyframe, "the forced frame is a keyframe");
        assert!(units[1..20].iter().all(|unit| !unit.keyframe));
        let mut decoder = host_decoder(Codec::H264);
        assert!(decoder.decode(&units[20]).expect("decodes").is_some());
    }

    #[test]
    #[ignore = "needs a GPU"]
    fn nvenc_registers_a_pool_and_copies_the_rest() {
        let device = device();
        let (width, height) = (640, 360);
        let mut encoder = NvencEncoder::new(
            &config(&device, width, height, 2_000_000, Codec::H264),
            Codec::H264,
        )
        .expect("NVENC");
        // A capture pool of three textures: registered, never copied.
        let units = encode_from_pool(&mut encoder, &device, (width, height), 12, 3);
        assert_eq!(units.len(), 12);
        assert_eq!(encoder.registered_inputs(), 3);
        assert!(!encoder.copies_inputs());
        // A new texture per frame: the bound is reached, then copies.
        let units = encode_textures(&mut encoder, &device, (width, height), 6, |_| false);
        assert_eq!(units.len(), 6);
        assert_eq!(encoder.registered_inputs(), MAX_REGISTERED_INPUTS);
        assert!(encoder.copies_inputs());
    }

    #[test]
    #[ignore = "needs a GPU"]
    fn nvenc_refuses_another_size() {
        let device = device();
        let mut encoder = NvencEncoder::new(
            &config(&device, 640, 360, 2_000_000, Codec::H264),
            Codec::H264,
        )
        .expect("NVENC");
        let pixels = bgra(320, 240, 0);
        let texture = try_texture(&device, 320, 240, &pixels).expect("a texture");
        assert!(matches!(
            encoder.encode(&frame(texture, 320, 240, 0), false),
            Err(EncodeError::FrameSize { .. })
        ));
    }

    #[test]
    #[ignore = "needs a GPU"]
    fn nvenc_reports_a_lost_device() {
        let (device12, device) = removable_device();
        let (width, height) = (640, 360);
        let mut encoder = NvencEncoder::new(
            &config(&device, width, height, 2_000_000, Codec::H264),
            Codec::H264,
        )
        .expect("NVENC on Direct3D 11 on 12");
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
    fn nvdec_decodes_into_memory() {
        let units = software_h264_stream(640, 360, 30);
        let mut decoder = host_decoder(Codec::H264);
        assert!(check_round_trip(&mut decoder, &units, (640, 360), 30.0) >= 20);
        assert_eq!(decoder.dropped(), 0);
    }

    #[test]
    #[ignore = "needs a GPU"]
    fn nvdec_decodes_into_d3d12_textures_without_a_host_copy() {
        let render = d3d12_device();
        let config = DecoderConfig {
            device: Some(NativeHandle::new(render)),
            ..DecoderConfig::new(Codec::H264)
        };
        let mut decoder = NvdecDecoder::new(&config).expect("NVDEC");
        assert_eq!(decoder.output(), NvdecOutput::D3d12);
        assert!(decoder.d3d12_path().is_some());
        let mut pictures = 0;
        for unit in software_h264_stream(640, 360, 20) {
            let Some(picture) = decoder.decode(&unit).expect("decodes") else {
                continue;
            };
            assert_eq!((picture.width, picture.height), (640, 360));
            let Surface::D3d12(texture) = picture.surface else {
                panic!("a Direct3D 12 picture");
            };
            assert!(matches!(
                texture.layout.format,
                PixelFormat::Nv12Planes | PixelFormat::Rgba8
            ));
            let payload = payload_of(&texture.texture).expect("the payload of the contract");
            assert!(payload.fence.is_some() || texture.fence_value == 0);
            pictures += 1;
        }
        assert!(pictures >= 15);
    }

    #[test]
    #[ignore = "needs a GPU"]
    fn nvdec_survives_garbage_and_recovers_at_a_keyframe() {
        let mut decoder = host_decoder(Codec::H264);
        let garbage = EncodedFrame {
            codec: Codec::H264,
            keyframe: false,
            timestamp: 0,
            data: vec![0, 0, 0, 1, 0x41, 0xff, 0x13, 0x77, 0x00, 0x42],
        };
        // An error or nothing: never a panic, and never a lost device.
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
    fn nvdec_stops_returning_pictures_after_a_stop() {
        let mut decoder = host_decoder(Codec::H264);
        let stop = StopToken::new();
        decoder.set_stop_token(stop.clone());
        let units = software_h264_stream(320, 240, 5);
        assert!(decoder.decode(&units[0]).is_ok());
        stop.request_stop();
        for unit in &units[1..] {
            assert!(matches!(decoder.decode(unit), Ok(None)));
        }
    }

    #[test]
    #[ignore = "needs a GPU"]
    fn the_builtin_registry_picks_nvenc_first() {
        let device = device();
        let created = Registry::with_builtin()
            .create_encoder(&EncoderConfig {
                allowed_codecs: CodecSet::of(Codec::H264),
                ..config(&device, 640, 360, 2_000_000, Codec::H264)
            })
            .expect("an encoder");
        assert_eq!(created.candidate.backend, Backend::Nvenc);
        let decoder = Registry::with_builtin()
            .create_decoder(&DecoderConfig::new(Codec::H264))
            .expect("a decoder");
        assert_eq!(decoder.candidate.backend, Backend::Nvdec);
    }
}
