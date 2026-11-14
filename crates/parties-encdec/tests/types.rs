//! The public types: codec identifiers against the wire schema, frames,
//! configuration and errors.

use parties_encdec::config::{DEFAULT_BITRATE, DEFAULT_FPS, even_dimension};
use parties_encdec::limits::{
    MAX_CANDIDATES, MAX_ENCODED_FRAME_BYTES, MAX_FRAME_DIMENSION, MAX_FRAME_PIXELS,
    MAX_PENDING_FRAMES,
};
use parties_encdec::{
    Backend, BackendFailure, BackendKind, Codec, CodecSet, ConfigError, CreateError, D3d12Texture,
    DecodeError, DecodeRecovery, DecoderConfig, EncodeError, EncodedFrame, EncoderConfig,
    FrameError, GpuFrame, HardwareDecode, I420Frame, NativeHandle, PixelFormat, Surface,
    SurfaceKind, SurfaceLayout, UnknownCodec, VideoDecoder, VideoEncoder,
};
use parties_proto::media::VideoCodecId;
use parties_proto::v2;

// ── Codec identifiers ────────────────────────────────────────────────────

/// The numbers of [`Codec`] are the `codec` byte of the video frame header
/// and the values of the control-plane enumeration. If the wire schema
/// gains or renumbers a codec, this fails.
#[test]
fn codec_numbers_are_the_wire_numbers() {
    assert_eq!(VideoCodecId::from(Codec::Av1), VideoCodecId::AV1);
    assert_eq!(VideoCodecId::from(Codec::H265), VideoCodecId::H265);
    assert_eq!(VideoCodecId::from(Codec::H264), VideoCodecId::H264);

    for codec in Codec::ALL {
        let control: v2::VideoCodec = codec.into();
        assert_eq!(control as i32, i32::from(codec.wire()), "{codec}");
        assert_eq!(Codec::try_from(control), Ok(codec));
        assert_eq!(Codec::try_from(VideoCodecId(codec.wire())), Ok(codec));
        assert_eq!(Codec::from_wire(codec.wire()), Some(codec));
        // The wire's own conversions agree.
        assert_eq!(VideoCodecId::from(codec).known(), Some(control));
    }
}

/// Every codec the wire schema knows is a [`Codec`], and nothing else is.
#[test]
fn every_wire_codec_is_known_and_nothing_else() {
    for byte in 0..=u8::MAX {
        let on_the_wire = VideoCodecId(byte).known();
        let here = Codec::try_from(VideoCodecId(byte));
        match on_the_wire {
            Some(control) => assert_eq!(here.map(v2::VideoCodec::from), Ok(control), "{byte}"),
            None => assert_eq!(here, Err(UnknownCodec(byte)), "{byte}"),
        }
    }
    assert_eq!(
        Codec::try_from(v2::VideoCodec::Unspecified),
        Err(UnknownCodec(0))
    );
    assert_eq!(UnknownCodec(9).to_string(), "unknown video codec 9");
}

/// `codec_name` and `backend_name` of `codec.h`.
#[test]
fn names_are_the_cpp_names() {
    assert_eq!(Codec::Av1.name(), "AV1");
    assert_eq!(Codec::H265.name(), "H.265");
    assert_eq!(Codec::H264.name(), "H.264");
    assert_eq!(Backend::Nvenc.name(), "NVENC");
    assert_eq!(Backend::Nvdec.name(), "NVDEC");
    assert_eq!(Backend::Amf.name(), "AMF");
    assert_eq!(Backend::MediaFoundation.name(), "MFT");
    assert_eq!(Backend::OpenH264.name(), "OpenH264");
    assert_eq!(Backend::SoftwareAv1.name(), "Software");
    assert_eq!(Backend::VideoToolbox.to_string(), "VideoToolbox");
    assert_eq!(Codec::H265.to_string(), "H.265");
}

#[test]
fn backends_are_indexed_in_declaration_order() {
    assert_eq!(Backend::ALL.len(), Backend::COUNT);
    for (index, backend) in Backend::ALL.into_iter().enumerate() {
        assert_eq!(backend.index(), index);
    }
    assert_eq!(MAX_CANDIDATES, Backend::COUNT * 3);
}

#[test]
fn backend_kinds() {
    for backend in [Backend::Nvenc, Backend::Nvdec, Backend::Amf] {
        assert_eq!(backend.kind(), BackendKind::VendorGpu);
    }
    for backend in [Backend::MediaFoundation, Backend::VideoToolbox] {
        assert_eq!(backend.kind(), BackendKind::OsFramework);
    }
    for backend in [Backend::OpenH264, Backend::SoftwareAv1] {
        assert_eq!(backend.kind(), BackendKind::Software);
    }
}

#[test]
fn codec_set_operations() {
    assert!(CodecSet::EMPTY.is_empty());
    assert_eq!(CodecSet::default(), CodecSet::EMPTY);
    assert_eq!(CodecSet::ALL.iter().collect::<Vec<_>>(), Codec::ALL);
    assert_eq!(Codec::ALL.into_iter().collect::<CodecSet>(), CodecSet::ALL);

    let set = CodecSet::of(Codec::H264).with(Codec::Av1);
    assert!(set.contains(Codec::H264) && set.contains(Codec::Av1) && !set.contains(Codec::H265));
    // Best first, whatever the order of insertion.
    assert_eq!(set.iter().collect::<Vec<_>>(), [Codec::Av1, Codec::H264]);
    assert_eq!(set.without(Codec::Av1), CodecSet::from(Codec::H264));
    assert_eq!(set.without(Codec::H265), set);
    assert_eq!(set.with(Codec::H264), set);
    assert_eq!(
        set.intersection(CodecSet::of(Codec::Av1).with(Codec::H265)),
        Codec::Av1.into()
    );
    assert_eq!(format!("{set:?}"), "{Av1, H264}");
}

// ── Frames ───────────────────────────────────────────────────────────────

/// A frame with a known value at every sample: Y counts columns, U and V
/// count rows.
fn patterned(width: u32, height: u32, stride_padding: usize) -> I420Frame {
    let (chroma_width, chroma_height) = (width.div_ceil(2) as usize, height.div_ceil(2) as usize);
    let y_stride = width as usize + stride_padding;
    let uv_stride = chroma_width + stride_padding;
    let mut y = vec![0xee; y_stride * height as usize];
    let mut u = vec![0xee; uv_stride * chroma_height];
    let mut v = vec![0xee; uv_stride * chroma_height];
    for row in 0..height as usize {
        for column in 0..width as usize {
            y[row * y_stride + column] = column as u8;
        }
    }
    for row in 0..chroma_height {
        for column in 0..chroma_width {
            u[row * uv_stride + column] = row as u8;
            v[row * uv_stride + column] = 100 + row as u8;
        }
    }
    I420Frame::from_planes(width, height, &y, y_stride, &u, &v, uv_stride).expect("a valid frame")
}

#[test]
fn i420_frame_copies_planes_without_their_padding() {
    for padding in [0, 1, 13] {
        let frame = patterned(6, 4, padding);
        assert_eq!((frame.width(), frame.height()), (6, 4));
        assert_eq!((frame.chroma_width(), frame.chroma_height()), (3, 2));
        assert_eq!(frame.y(), [0, 1, 2, 3, 4, 5].repeat(4));
        assert_eq!(frame.u(), [0, 0, 0, 1, 1, 1]);
        assert_eq!(frame.v(), [100, 100, 100, 101, 101, 101]);
    }
    // The stride does not change the frame.
    assert_eq!(patterned(6, 4, 0), patterned(6, 4, 9));
}

#[test]
fn i420_frame_rounds_chroma_up_for_odd_sizes() {
    let frame = patterned(5, 3, 2);
    assert_eq!((frame.chroma_width(), frame.chroma_height()), (3, 2));
    assert_eq!(frame.y().len(), 15);
    assert_eq!(frame.u().len(), 6);
    assert_eq!(frame.v().len(), 6);
    let frame = patterned(1, 1, 0);
    assert_eq!(
        (frame.y().len(), frame.u().len(), frame.v().len()),
        (1, 1, 1)
    );
}

#[test]
fn i420_frame_refuses_sizes_outside_the_bounds() {
    let empty: &[u8] = &[];
    for (width, height) in [
        (0, 4),
        (4, 0),
        (MAX_FRAME_DIMENSION + 1, 1),
        (1, MAX_FRAME_DIMENSION + 1),
        (MAX_FRAME_DIMENSION, MAX_FRAME_DIMENSION),
        (u32::MAX, u32::MAX),
    ] {
        assert_eq!(
            I420Frame::from_planes(width, height, empty, 0, empty, empty, 0),
            Err(FrameError::Size { width, height }),
            "{width}x{height}"
        );
    }
    assert_eq!(u64::from(MAX_FRAME_PIXELS), 8192 * 4320);
}

#[test]
fn i420_frame_refuses_planes_that_are_too_short() {
    let y = [0_u8; 6 * 4];
    let chroma = [0_u8; 3 * 2];
    let too_short = |result| assert!(matches!(result, Err(FrameError::PlaneTooShort { .. })));
    assert!(I420Frame::from_planes(6, 4, &y, 6, &chroma, &chroma, 3).is_ok());
    assert_eq!(
        I420Frame::from_planes(6, 4, &y[..23], 6, &chroma, &chroma, 3),
        Err(FrameError::PlaneTooShort { plane: "Y" })
    );
    assert_eq!(
        I420Frame::from_planes(6, 4, &y, 6, &chroma[..5], &chroma, 3),
        Err(FrameError::PlaneTooShort { plane: "U" })
    );
    assert_eq!(
        I420Frame::from_planes(6, 4, &y, 6, &chroma, &chroma[..5], 3),
        Err(FrameError::PlaneTooShort { plane: "V" })
    );
    // A stride shorter than a row, a stride the plane does not have.
    too_short(I420Frame::from_planes(6, 4, &y, 5, &chroma, &chroma, 3));
    too_short(I420Frame::from_planes(6, 4, &y, 6, &chroma, &chroma, 2));
    too_short(I420Frame::from_planes(6, 4, &y, 7, &chroma, &chroma, 3));
    too_short(I420Frame::from_planes(
        6,
        4,
        &y,
        usize::MAX,
        &chroma,
        &chroma,
        3,
    ));
    // The last row needs only a row of bytes, not a whole stride.
    let padded = [0_u8; 8 * 3 + 6];
    assert!(I420Frame::from_planes(6, 4, &padded, 8, &chroma, &chroma, 3).is_ok());
}

#[test]
fn gpu_frame_from_memory() {
    let frame = GpuFrame::from_i420(patterned(6, 4, 0), 1234);
    assert_eq!((frame.timestamp, frame.width, frame.height), (1234, 6, 4));
    assert_eq!(frame.surface.kind(), SurfaceKind::I420);
    assert_eq!(frame.as_i420().map(I420Frame::width), Some(6));
}

/// What a native surface carries: a decoder puts its own struct into the
/// handle, the consumer takes it out, and dropping the last clone releases
/// it (the `native_owner` of the C++ `DecodedFrame`).
#[test]
fn native_handle_owns_its_payload_until_the_last_clone_is_dropped() {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    /// Stands for a decoder slot leased to a frame.
    struct Lease {
        slot: usize,
        released: Arc<AtomicUsize>,
    }
    impl Drop for Lease {
        fn drop(&mut self) {
            self.released.fetch_add(1, Ordering::SeqCst);
        }
    }

    let released = Arc::new(AtomicUsize::new(0));
    let handle = NativeHandle::new(Lease {
        slot: 3,
        released: Arc::clone(&released),
    });
    let frame = GpuFrame {
        timestamp: 7,
        width: 1920,
        height: 1080,
        surface: Surface::D3d12(D3d12Texture {
            texture: handle.clone(),
            layout: SurfaceLayout {
                surface_width: 1920,
                surface_height: 1088,
                crop_x: 0,
                crop_y: 0,
                format: PixelFormat::Nv12Planes,
            },
            fence_value: 42,
            resource_state: 0,
        }),
    };
    assert_eq!(frame.surface.kind(), SurfaceKind::D3d12);
    assert!(frame.as_i420().is_none());

    let Surface::D3d12(texture) = &frame.surface else {
        panic!("a D3D12 frame")
    };
    assert!(texture.texture.ptr_eq(&handle));
    assert!(!texture.texture.ptr_eq(&NativeHandle::new(0_u8)));
    assert_eq!(
        texture
            .texture
            .downcast_ref::<Lease>()
            .map(|lease| lease.slot),
        Some(3)
    );
    assert!(texture.texture.downcast_ref::<String>().is_none());

    let copy = frame.clone();
    drop(frame);
    drop(handle);
    assert_eq!(
        released.load(Ordering::SeqCst),
        0,
        "a clone of the frame still holds the slot"
    );
    drop(copy);
    assert_eq!(
        released.load(Ordering::SeqCst),
        1,
        "the slot is released exactly once"
    );
}

#[test]
fn surface_layout_uncropped() {
    assert_eq!(
        SurfaceLayout::uncropped(640, 360, PixelFormat::Bgra8),
        SurfaceLayout {
            surface_width: 640,
            surface_height: 360,
            crop_x: 0,
            crop_y: 0,
            format: PixelFormat::Bgra8
        }
    );
}

/// Frames and the trait objects cross threads: the pipelines own them on
/// their own threads.
#[test]
fn frames_and_codecs_are_send() {
    fn assert_send<T: Send + ?Sized>() {}
    fn assert_sync<T: Sync + ?Sized>() {}
    assert_send::<GpuFrame>();
    assert_sync::<GpuFrame>();
    assert_send::<EncodedFrame>();
    assert_send::<NativeHandle>();
    assert_send::<Box<dyn VideoEncoder>>();
    assert_send::<Box<dyn VideoDecoder>>();
    assert_send::<parties_encdec::Registry>();
    assert_sync::<parties_encdec::Registry>();
}

// ── Configuration ────────────────────────────────────────────────────────

/// The default arguments of the C++ `create_encoder`.
#[test]
fn encoder_config_defaults_are_the_cpp_defaults() {
    let config = EncoderConfig::new(1920, 1080);
    assert_eq!((config.fps, config.bitrate), (30, 2_000_000));
    assert_eq!((DEFAULT_FPS, DEFAULT_BITRATE), (30, 2_000_000));
    assert_eq!((config.input_width, config.input_height), (0, 0));
    assert_eq!(config.preferred_codec, Codec::Av1);
    assert_eq!(config.allowed_codecs, CodecSet::ALL);
    assert!(config.device.is_none());
}

/// `create_encoder`: "Even dimensions for NV12", and `MftEncoder::init`:
/// an input size of 0 means the output size.
#[test]
fn encoder_config_normalization() {
    let config = EncoderConfig::new(1365, 767).normalized().expect("valid");
    assert_eq!((config.width, config.height), (1366, 768));
    assert_eq!((config.input_width, config.input_height), (1366, 768));

    // An even size and a given input size stay as they are.
    let config = EncoderConfig {
        input_width: 2560,
        input_height: 1440,
        ..EncoderConfig::new(1280, 720)
    }
    .normalized()
    .expect("valid");
    assert_eq!((config.width, config.height), (1280, 720));
    assert_eq!((config.input_width, config.input_height), (2560, 1440));

    // 0 frames per second is the default rate; the bitrate is kept.
    let config = EncoderConfig {
        fps: 0,
        bitrate: 123,
        ..EncoderConfig::new(2, 2)
    }
    .normalized()
    .expect("valid");
    assert_eq!((config.fps, config.bitrate), (DEFAULT_FPS, 123));

    // The longest side is even, so rounding cannot push it over the bound.
    let config = EncoderConfig::new(MAX_FRAME_DIMENSION - 1, 1)
        .normalized()
        .expect("valid");
    assert_eq!((config.width, config.height), (MAX_FRAME_DIMENSION, 2));
}

#[test]
fn encoder_config_refuses_what_no_backend_can_do() {
    for (width, height) in [(0, 0), (0, 720), (1280, 0), (MAX_FRAME_DIMENSION + 1, 720)] {
        assert_eq!(
            EncoderConfig::new(width, height).normalized().map(|_| ()),
            Err(ConfigError::Size { width, height })
        );
    }
    let config = EncoderConfig {
        preferred_codec: Codec::H265,
        allowed_codecs: CodecSet::of(Codec::H264),
        ..EncoderConfig::new(1280, 720)
    };
    assert_eq!(
        config.normalized().map(|_| ()),
        Err(ConfigError::PreferredNotAllowed(Codec::H265))
    );
}

#[test]
fn even_dimension_rounds_up() {
    assert_eq!(even_dimension(0), 0);
    assert_eq!(even_dimension(1), 2);
    assert_eq!(even_dimension(2), 2);
    assert_eq!(even_dimension(1079), 1080);
    assert_eq!(even_dimension(u32::MAX - 1), u32::MAX - 1);
    assert_eq!(even_dimension(u32::MAX), u32::MAX - 1);
}

/// The default arguments of the C++ `create_decoder`.
#[test]
fn decoder_config_defaults_and_validation() {
    let config = DecoderConfig::new(Codec::H264);
    assert_eq!((config.width, config.height), (0, 0));
    assert_eq!(config.hardware, HardwareDecode::Allowed);
    assert_eq!(HardwareDecode::default(), HardwareDecode::Allowed);
    assert!(config.device.is_none());
    assert_eq!(config.validate(), Ok(()));

    let sized = |width, height| DecoderConfig {
        width,
        height,
        ..DecoderConfig::new(Codec::Av1)
    };
    assert_eq!(sized(3840, 2160).validate(), Ok(()));
    assert_eq!(sized(MAX_FRAME_DIMENSION, 4320).validate(), Ok(()));
    for (width, height) in [(0, 1080), (1920, 0), (MAX_FRAME_DIMENSION + 1, 1080)] {
        assert_eq!(
            sized(width, height).validate(),
            Err(ConfigError::Size { width, height })
        );
    }
}

// ── Errors and limits ────────────────────────────────────────────────────

/// What the C++ `Decoder::decode` contract says after `false`: a lost
/// context means a new decoder without the hardware; anything else means
/// a keyframe request.
#[test]
fn decode_errors_say_how_to_recover() {
    let failure = BackendFailure {
        backend: Backend::Nvdec,
        operation: "cuvidParseVideoData",
        code: 999,
    };
    let lost = DecodeError::DeviceLost {
        backend: Backend::Nvdec,
    };
    assert_eq!(lost.recovery(), DecodeRecovery::RecreateWithoutHardware);
    assert!(lost.is_device_lost());

    let others = [
        DecodeError::Corrupt(failure),
        DecodeError::UnsupportedFormat {
            backend: Backend::SoftwareAv1,
            reason: "10 bits",
        },
        DecodeError::WrongCodec {
            expected: Codec::Av1,
            got: Codec::H264,
        },
        DecodeError::FrameTooLarge {
            len: MAX_ENCODED_FRAME_BYTES + 1,
            max: MAX_ENCODED_FRAME_BYTES,
        },
    ];
    for error in others {
        assert_eq!(error.recovery(), DecodeRecovery::RequestKeyframe, "{error}");
        assert!(!error.is_device_lost());
    }
}

#[test]
fn errors_name_the_backend_the_call_and_the_code() {
    let failure = BackendFailure {
        backend: Backend::Nvenc,
        operation: "nvEncEncodePicture",
        code: 8,
    };
    assert_eq!(
        failure.to_string(),
        "NVENC: nvEncEncodePicture failed with code 8"
    );
    assert_eq!(EncodeError::from(failure).to_string(), failure.to_string());
    assert_eq!(CreateError::from(failure).to_string(), failure.to_string());
    assert_eq!(
        DecodeError::Corrupt(failure).to_string(),
        "the access unit could not be decoded: NVENC: nvEncEncodePicture failed with code 8"
    );
    assert_eq!(
        DecodeError::DeviceLost {
            backend: Backend::Amf
        }
        .to_string(),
        "AMF: the device is lost"
    );
    assert_eq!(
        DecodeError::WrongCodec {
            expected: Codec::Av1,
            got: Codec::H264
        }
        .to_string(),
        "the frame is H.264 but the decoder decodes AV1"
    );
    assert_eq!(
        EncodeError::UnsupportedSurface {
            backend: Backend::Nvenc,
            kind: SurfaceKind::I420
        }
        .to_string(),
        "NVENC cannot encode this kind of surface: I420 frame in memory"
    );
    assert_eq!(
        CreateError::from(ConfigError::Size {
            width: 0,
            height: 9
        })
        .to_string(),
        "invalid configuration: a 0x9 frame is outside the supported sizes"
    );
    assert_eq!(
        CreateError::Unavailable {
            backend: Backend::Amf,
            reason: "no AMD device"
        }
        .to_string(),
        "AMF is not available: no AMD device"
    );
    assert!(
        EncodeError::DeviceLost {
            backend: Backend::Amf
        }
        .is_device_lost()
    );
    assert!(!EncodeError::from(failure).is_device_lost());
}

/// The limit on an encoded frame is the limit of a video frame stream on
/// the wire, so nothing a peer may send is refused for its length.
#[test]
fn limits_follow_the_wire() {
    assert_eq!(
        MAX_ENCODED_FRAME_BYTES as u64,
        parties_proto::limits::MAX_VIDEO_FRAME_STREAM_LEN
    );
    assert_eq!(MAX_ENCODED_FRAME_BYTES, 4 * 1024 * 1024);
    assert_eq!(MAX_FRAME_DIMENSION, 8192);
    assert_eq!(MAX_PENDING_FRAMES, 4);
}
