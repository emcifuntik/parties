//! The Media Foundation backend (`backends::media_foundation`): its
//! policies and bookkeeping, which run everywhere, and the encoder and
//! decoder themselves, which need a GPU and are ignored.
//!
//! The C++ Media Foundation backend has no tests; these are written from
//! its behaviour and from the requirements its comments state. The GPU
//! tests are run with
//! `cargo test -p parties-encdec --test media_foundation -- --ignored`.

use std::time::Duration;

use parties_encdec::backends::media_foundation::{
    AsyncFeed, MAX_PENDING_INPUT_REQUESTS, MAX_QUEUED_INPUTS, MAX_QUEUED_OUTPUTS, OutputQueue,
    aperture_from_blob, encoder_codecs, frame_duration_100ns, needs_reinit_after_rate_update,
    nv12_output_layout, output_wait, pack_pair, unpack_pair, vbv_bytes, visible_size,
};
use parties_encdec::probe::{Adapter, GpuVendor, has_hardware, has_vendor};
use parties_encdec::{Codec, CodecSet, EncodedFrame, make_stream_cbr_rate_control};

#[test]
fn the_vbv_goes_to_media_foundation_in_bytes() {
    let rate_control = make_stream_cbr_rate_control(2_000_000, 30);
    assert_eq!(vbv_bytes(&rate_control), rate_control.vbv_buffer_size / 8);
}

#[test]
fn a_frame_lasts_one_interval_and_encode_waits_for_one() {
    assert_eq!(frame_duration_100ns(30), 333_333);
    assert_eq!(frame_duration_100ns(60), 166_666);
    assert_eq!(frame_duration_100ns(0), 333_333, "0 is taken as 30");
    assert_eq!(output_wait(30), Duration::from_millis(34));
    assert_eq!(output_wait(240), Duration::from_millis(8), "at least 8 ms");
    assert_eq!(output_wait(0), Duration::from_millis(34));
}

#[test]
fn sizes_and_ratios_pack_high_then_low() {
    assert_eq!(pack_pair(1920, 1080), (1920_u64 << 32) | 1080);
    assert_eq!(unpack_pair(pack_pair(1920, 1080)), (1920, 1080));
    assert_eq!(unpack_pair(pack_pair(u32::MAX, 0)), (u32::MAX, 0));
}

#[test]
fn a_refused_vbv_asks_for_a_new_encoder_only_past_half_again() {
    // Applied: never.
    assert!(!needs_reinit_after_rate_update(true, 10_000_000, 1_000_000));
    // Refused, within 3/2 either way: carry on.
    assert!(!needs_reinit_after_rate_update(false, 1_500_000, 1_000_000));
    assert!(!needs_reinit_after_rate_update(false, 1_000_000, 1_500_000));
    // Refused, beyond: make it anew.
    assert!(needs_reinit_after_rate_update(false, 1_500_001, 1_000_000));
    assert!(needs_reinit_after_rate_update(false, 600_000, 1_000_000));
}

#[test]
fn the_nv12_layout_follows_the_cpp_inference() {
    // A tight picture with no reported stride.
    assert_eq!(
        nv12_output_layout(None, 64, 32, 64 * 32 * 3 / 2),
        Some((64, 64 * 32))
    );
    // The type's stride wins.
    assert_eq!(
        nv12_output_layout(Some(128), 64, 32, 128 * 32 * 3 / 2),
        Some((128, 128 * 32))
    );
    // A padded buffer without a stride: derived from the length.
    assert_eq!(
        nv12_output_layout(None, 1920, 1080, 2048 * 1080 * 3 / 2),
        Some((2048, 2048 * 1080))
    );
    // A stride of 0 is no stride.
    assert_eq!(
        nv12_output_layout(Some(0), 64, 32, 64 * 48),
        Some((64, 64 * 32))
    );
    // Nonsense: an empty picture, a stride below the width.
    assert_eq!(nv12_output_layout(None, 0, 32, 100), None);
    assert_eq!(nv12_output_layout(Some(32), 64, 32, 64 * 48), None);
}

#[test]
fn the_display_aperture_crops_the_coded_size() {
    assert_eq!(visible_size((1920, 1088), Some((1920, 1080))), (1920, 1080));
    assert_eq!(visible_size((1920, 1088), None), (1920, 1088));
    // An aperture that does not fit, or is empty, is ignored.
    assert_eq!(visible_size((1920, 1088), Some((2000, 1080))), (1920, 1088));
    assert_eq!(visible_size((1920, 1088), Some((0, 1080))), (1920, 1088));

    let mut blob = [0_u8; 16];
    blob[8..12].copy_from_slice(&1920_i32.to_le_bytes());
    blob[12..16].copy_from_slice(&1080_i32.to_le_bytes());
    assert_eq!(aperture_from_blob(&blob), Some((1920, 1080)));
    assert_eq!(aperture_from_blob(&blob[..15]), None, "short");
    blob[8..12].copy_from_slice(&(-4_i32).to_le_bytes());
    assert_eq!(aperture_from_blob(&blob), None, "negative");
}

#[test]
fn the_feed_pairs_requests_with_frames() {
    let mut feed = AsyncFeed::new();
    // A frame with no request waits.
    assert_eq!(feed.push(1), None);
    assert!(feed.begin_feeding());
    assert_eq!(feed.take_next(), None);
    feed.end_feeding();
    // The request comes: the frame goes, the request is used up.
    feed.request();
    assert!(feed.begin_feeding());
    assert_eq!(feed.take_next(), Some(1));
    assert_eq!(feed.take_next(), None);
    feed.end_feeding();
    assert_eq!(feed.requests(), 0);
    // A request with no frame waits for one.
    feed.request();
    assert_eq!(feed.requests(), 1);
    assert_eq!(feed.push(2), None);
    assert!(feed.begin_feeding());
    assert_eq!(feed.take_next(), Some(2));
    feed.end_feeding();
}

#[test]
fn only_one_thread_feeds_and_it_takes_what_the_other_added() {
    let mut feed = AsyncFeed::new();
    assert!(feed.begin_feeding());
    // The other thread arrives while this one feeds: it leaves its work.
    assert!(!feed.begin_feeding());
    feed.request();
    assert_eq!(feed.push(7), None);
    // The feeder sees it before it stops.
    assert_eq!(feed.take_next(), Some(7));
    assert_eq!(feed.take_next(), None);
    feed.end_feeding();
    assert!(feed.begin_feeding());
    feed.end_feeding();
}

#[test]
fn a_late_encoder_loses_the_oldest_frames() {
    let mut feed = AsyncFeed::new();
    for frame in 0..MAX_QUEUED_INPUTS {
        assert_eq!(feed.push(frame), None);
    }
    assert_eq!(feed.push(100), Some(0), "the oldest is dropped");
    assert_eq!(feed.queued(), MAX_QUEUED_INPUTS);
    feed.request();
    assert!(feed.begin_feeding());
    assert_eq!(feed.take_next(), Some(1));
    feed.end_feeding();
    feed.clear();
    assert_eq!(feed.queued(), 0);
}

#[test]
fn requests_are_counted_up_to_a_bound() {
    let mut feed = AsyncFeed::<u8>::new();
    for _ in 0..MAX_PENDING_INPUT_REQUESTS * 2 {
        feed.request();
    }
    assert_eq!(feed.requests(), MAX_PENDING_INPUT_REQUESTS);
}

fn access_unit(index: i64) -> EncodedFrame {
    EncodedFrame {
        codec: Codec::H264,
        keyframe: index == 0,
        timestamp: index,
        data: vec![0, 0, 0, 1, 0x41],
    }
}

#[test]
fn a_full_output_queue_drops_the_oldest_and_owes_a_keyframe() {
    let mut queue = OutputQueue::new();
    assert!(queue.is_empty());
    for index in 0..MAX_QUEUED_OUTPUTS as i64 {
        queue.push(access_unit(index));
    }
    assert!(!queue.take_keyframe_needed());
    queue.push(access_unit(100));
    assert_eq!(queue.len(), MAX_QUEUED_OUTPUTS);
    assert_eq!(queue.dropped(), 1);
    assert!(queue.take_keyframe_needed());
    assert!(!queue.take_keyframe_needed(), "owed once");
    assert_eq!(queue.pop().map(|frame| frame.timestamp), Some(1));
}

#[test]
fn vendors_come_from_the_pci_id() {
    assert_eq!(GpuVendor::from_pci_id(0x10DE), GpuVendor::Nvidia);
    assert_eq!(GpuVendor::from_pci_id(0x1002), GpuVendor::Amd);
    assert_eq!(GpuVendor::from_pci_id(0x8086), GpuVendor::Intel);
    assert_eq!(GpuVendor::from_pci_id(0x1414), GpuVendor::Other(0x1414));
}

#[test]
fn the_encoder_is_reported_only_with_a_hardware_adapter() {
    let warp = Adapter {
        vendor: GpuVendor::Other(0x1414),
        software: true,
    };
    let intel = Adapter {
        vendor: GpuVendor::Intel,
        software: false,
    };
    assert_eq!(encoder_codecs(&[]), None);
    assert_eq!(encoder_codecs(&[warp]), None);
    assert_eq!(encoder_codecs(&[warp, intel]), Some(CodecSet::ALL));
    assert!(has_hardware(&[intel]));
    assert!(has_vendor(&[warp, intel], GpuVendor::Intel));
    assert!(!has_vendor(&[warp, intel], GpuVendor::Nvidia));
}

/// Listing the adapters makes no device: it is allowed while the GPU is
/// in use, and returns at most the bound.
#[test]
fn adapters_are_listed_without_a_device() {
    let adapters = parties_encdec::probe::adapters();
    assert!(adapters.len() <= parties_encdec::probe::MAX_ADAPTERS);
    if cfg!(not(windows)) {
        assert!(adapters.is_empty());
    }
}

/// The encoder and decoder on a real GPU. Every test here is ignored.
#[cfg(windows)]
mod gpu {
    use parties_encdec::backends::media_foundation::{MftDecoder, MftEncoder};
    use parties_encdec::convert::{bgra_to_i420, i420_len};
    use parties_encdec::{
        Codec, D3d11Texture, DecoderConfig, EncodeError, EncodedFrame, EncoderConfig, GpuFrame,
        I420Frame, NativeHandle, PixelFormat, Surface, SurfaceLayout, VideoDecoder, VideoEncoder,
    };
    use windows::Win32::Foundation::HMODULE;
    use windows::Win32::Graphics::Direct3D::{D3D_DRIVER_TYPE_HARDWARE, D3D_FEATURE_LEVEL_11_0};
    use windows::Win32::Graphics::Direct3D11::{
        D3D11_BIND_RENDER_TARGET, D3D11_BIND_SHADER_RESOURCE, D3D11_CREATE_DEVICE_BGRA_SUPPORT,
        D3D11_CREATE_DEVICE_VIDEO_SUPPORT, D3D11_SDK_VERSION, D3D11_SUBRESOURCE_DATA,
        D3D11_TEXTURE2D_DESC, D3D11_USAGE_DEFAULT, D3D11CreateDevice, ID3D11Device,
        ID3D11Texture2D,
    };
    use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC};

    fn device() -> ID3D11Device {
        let mut device = None;
        // SAFETY: the out pointer is valid; no adapter means the default.
        #[allow(unsafe_code)]
        unsafe {
            D3D11CreateDevice(
                None,
                D3D_DRIVER_TYPE_HARDWARE,
                HMODULE::default(),
                D3D11_CREATE_DEVICE_VIDEO_SUPPORT | D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                Some(&[D3D_FEATURE_LEVEL_11_0]),
                D3D11_SDK_VERSION,
                Some(&raw mut device),
                None,
                None,
            )
        }
        .expect("a Direct3D 11 device");
        device.expect("a Direct3D 11 device")
    }

    /// A BGRA picture: a moving gradient and a sliding box.
    fn bgra(width: u32, height: u32, t: u32) -> Vec<u8> {
        let (w, h) = (width as usize, height as usize);
        let mut pixels = vec![0_u8; w * h * 4];
        for row in 0..h {
            for col in 0..w {
                let base = (col + row + 3 * t as usize) % 256;
                let in_box = (col + 4 * t as usize) % w < w / 5 && row > h / 3 && row < h / 2;
                let p = &mut pixels[(row * w + col) * 4..][..4];
                if in_box {
                    p.copy_from_slice(&[240, 240, 240, 255]);
                } else {
                    p.copy_from_slice(&[base as u8, (255 - base) as u8, (base / 2) as u8, 255]);
                }
            }
        }
        pixels
    }

    fn texture(device: &ID3D11Device, width: u32, height: u32, pixels: &[u8]) -> ID3D11Texture2D {
        try_texture(device, width, height, pixels).expect("a texture")
    }

    fn try_texture(
        device: &ID3D11Device,
        width: u32,
        height: u32,
        pixels: &[u8],
    ) -> Option<ID3D11Texture2D> {
        let desc = D3D11_TEXTURE2D_DESC {
            Width: width,
            Height: height,
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: (D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_SHADER_RESOURCE.0) as u32,
            CPUAccessFlags: 0,
            MiscFlags: 0,
        };
        let data = D3D11_SUBRESOURCE_DATA {
            pSysMem: pixels.as_ptr().cast(),
            SysMemPitch: width * 4,
            SysMemSlicePitch: 0,
        };
        let mut texture = None;
        // SAFETY: the description and data are valid for the call; the
        // data holds `height` rows of `width * 4` bytes.
        #[allow(unsafe_code)]
        unsafe { device.CreateTexture2D(&desc, Some(&data), Some(&raw mut texture)) }.ok()?;
        texture
    }

    fn frame(texture: ID3D11Texture2D, width: u32, height: u32, index: u32) -> GpuFrame {
        GpuFrame {
            timestamp: i64::from(index) * 333_333,
            width,
            height,
            surface: Surface::D3d11(D3d11Texture {
                texture: NativeHandle::new(texture),
                layout: SurfaceLayout {
                    surface_width: width,
                    surface_height: height,
                    crop_x: 0,
                    crop_y: 0,
                    format: PixelFormat::Bgra8,
                },
            }),
        }
    }

    fn config(device: &ID3D11Device, width: u32, height: u32, bitrate: u32) -> EncoderConfig {
        EncoderConfig {
            fps: 30,
            bitrate,
            preferred_codec: Codec::H264,
            device: Some(NativeHandle::new(device.clone())),
            ..EncoderConfig::new(width, height)
        }
    }

    fn i420_of(pixels: &[u8], width: u32, height: u32) -> I420Frame {
        let mut out = vec![0; i420_len(width, height)];
        bgra_to_i420(pixels, width as usize * 4, width, height, &mut out).expect("converted");
        let luma = (width * height) as usize;
        let chroma = luma / 4;
        I420Frame::from_planes(
            width,
            height,
            &out[..luma],
            width as usize,
            &out[luma..luma + chroma],
            &out[luma + chroma..],
            width as usize / 2,
        )
        .expect("a picture")
    }

    fn psnr(source: &I420Frame, decoded: &I420Frame) -> f64 {
        let (w, h) = (source.width() as usize, source.height() as usize);
        let dw = decoded.width() as usize;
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
            99.0
        } else {
            10.0 * (255.0 * 255.0 / mse).log10()
        }
    }

    fn software_decoder() -> Box<dyn VideoDecoder> {
        parties_encdec::Registry::with_software()
            .create_decoder(&DecoderConfig::new(Codec::H264))
            .expect("OpenH264")
            .instance
    }

    /// Encodes `count` texture frames; returns the access units.
    fn encode_textures(
        encoder: &mut MftEncoder,
        device: &ID3D11Device,
        (width, height): (u32, u32),
        count: u32,
        force: impl Fn(u32) -> bool,
    ) -> Vec<EncodedFrame> {
        let mut out = Vec::new();
        for index in 0..count {
            let pixels = bgra(width, height, index);
            let frame = frame(
                texture(device, width, height, &pixels),
                width,
                height,
                index,
            );
            if let Some(unit) = encoder.encode(&frame, force(index)).expect("encoded") {
                out.push(unit);
            }
        }
        out
    }

    #[test]
    #[ignore = "needs a GPU"]
    fn mf_encoder_round_trips_textures_through_a_software_decoder() {
        let device = device();
        let (width, height) = (640, 360);
        let mut encoder =
            MftEncoder::new(&config(&device, width, height, 3_000_000), Codec::H264).expect("MFT");
        let units = encode_textures(&mut encoder, &device, (width, height), 30, |i| i == 0);
        assert!(units.len() >= 20, "most frames come out: {}", units.len());
        assert!(units[0].keyframe);
        let mut decoder = software_decoder();
        let mut checked = 0;
        for unit in &units {
            if let Some(picture) = decoder.decode(unit).expect("decodes") {
                let Surface::I420(picture) = picture.surface else {
                    panic!("software output");
                };
                let index = (unit.timestamp / 333_333) as u32;
                let source = i420_of(&bgra(width, height, index), width, height);
                assert!(psnr(&source, &picture) > 28.0, "frame {index}");
                checked += 1;
            }
        }
        assert!(checked >= 20);
    }

    #[test]
    #[ignore = "needs a GPU"]
    fn mf_encoder_takes_i420_pictures() {
        let device = device();
        let (width, height) = (320, 240);
        let mut encoder =
            MftEncoder::new(&config(&device, width, height, 2_000_000), Codec::H264).expect("MFT");
        let mut units = 0;
        for index in 0..20 {
            let picture = i420_of(&bgra(width, height, index), width, height);
            let frame = GpuFrame::from_i420(picture, i64::from(index) * 333_333);
            units += usize::from(
                encoder
                    .encode(&frame, index == 0)
                    .expect("encoded")
                    .is_some(),
            );
        }
        assert!(units >= 10);
    }

    #[test]
    #[ignore = "needs a GPU"]
    fn mf_encoder_changes_bitrate_in_place() {
        let device = device();
        let (width, height) = (1280, 720);
        let mut encoder =
            MftEncoder::new(&config(&device, width, height, 6_000_000), Codec::H264).expect("MFT");
        let high: usize = encode_textures(&mut encoder, &device, (width, height), 60, |_| false)
            .iter()
            .skip(5)
            .map(|unit| unit.data.len())
            .sum();
        encoder.set_bitrate(600_000);
        let low: usize = encode_textures(&mut encoder, &device, (width, height), 60, |_| false)
            .iter()
            .skip(10)
            .map(|unit| unit.data.len())
            .sum();
        assert!(low * 3 < high, "high {high} bytes, low {low} bytes");
    }

    #[test]
    #[ignore = "needs a GPU"]
    fn mf_encoder_forces_keyframes() {
        let device = device();
        let (width, height) = (640, 360);
        let mut encoder =
            MftEncoder::new(&config(&device, width, height, 2_000_000), Codec::H264).expect("MFT");
        let units = encode_textures(&mut encoder, &device, (width, height), 40, |i| i == 20);
        let late_keyframes = units
            .iter()
            .filter(|unit| unit.keyframe && unit.timestamp >= 20 * 333_333)
            .count();
        assert!(late_keyframes >= 1, "the forced keyframe came out");
        // A fresh decoder starts from it.
        let mut decoder = software_decoder();
        let start = units
            .iter()
            .position(|unit| unit.keyframe && unit.timestamp >= 20 * 333_333)
            .expect("found");
        assert!(decoder.decode(&units[start]).expect("decodes").is_some());
    }

    #[test]
    #[ignore = "needs a GPU"]
    fn mf_encoder_scales_and_refuses_other_sizes() {
        let device = device();
        // Input 1280x720 scaled to 640x360 by the video processor.
        let config = EncoderConfig {
            input_width: 1280,
            input_height: 720,
            ..config(&device, 640, 360, 2_000_000)
        };
        let mut encoder = MftEncoder::new(&config, Codec::H264).expect("MFT");
        let units = encode_textures(&mut encoder, &device, (1280, 720), 10, |i| i == 0);
        let mut decoder = software_decoder();
        let picture = units
            .iter()
            .find_map(|unit| decoder.decode(unit).expect("decodes"))
            .expect("a picture");
        assert_eq!((picture.width, picture.height), (640, 360));
        // A frame of the wrong size is refused; a new size needs a new
        // encoder.
        let pixels = bgra(640, 360, 0);
        let wrong = frame(texture(&device, 640, 360, &pixels), 640, 360, 0);
        assert!(matches!(
            encoder.encode(&wrong, false),
            Err(EncodeError::FrameSize { .. })
        ));
    }

    #[test]
    #[ignore = "needs a GPU"]
    fn mf_encoder_reports_a_lost_device() {
        use windows::Win32::Graphics::Direct3D11on12::D3D11On12CreateDevice;
        use windows::Win32::Graphics::Direct3D12::{
            D3D12_COMMAND_LIST_TYPE_DIRECT, D3D12_COMMAND_QUEUE_DESC, D3D12CreateDevice,
            ID3D12CommandQueue, ID3D12Device, ID3D12Device5,
        };
        use windows::core::Interface;

        let mut device12: Option<ID3D12Device> = None;
        // SAFETY: the out pointer is valid.
        #[allow(unsafe_code)]
        unsafe { D3D12CreateDevice(None, D3D_FEATURE_LEVEL_11_0, &raw mut device12) }
            .expect("a Direct3D 12 device");
        let device12 = device12.expect("a Direct3D 12 device");
        let desc = D3D12_COMMAND_QUEUE_DESC {
            Type: D3D12_COMMAND_LIST_TYPE_DIRECT,
            ..Default::default()
        };
        // SAFETY: a live device and a valid description.
        #[allow(unsafe_code)]
        let queue: ID3D12CommandQueue =
            unsafe { device12.CreateCommandQueue(&raw const desc) }.expect("a queue");
        let mut device = None;
        // SAFETY: live device and queue; the out pointer is valid.
        #[allow(unsafe_code)]
        unsafe {
            D3D11On12CreateDevice(
                &device12,
                (D3D11_CREATE_DEVICE_VIDEO_SUPPORT | D3D11_CREATE_DEVICE_BGRA_SUPPORT).0,
                None,
                Some(&[Some(queue.cast().expect("IUnknown"))]),
                0,
                Some(&raw mut device),
                None,
                None,
            )
        }
        .expect("Direct3D 11 on 12");
        let device: ID3D11Device = device.expect("a device");
        let (width, height) = (640, 360);
        let mut encoder =
            MftEncoder::new(&config(&device, width, height, 2_000_000), Codec::H264).expect("MFT");
        let _ = encode_textures(&mut encoder, &device, (width, height), 5, |i| i == 0);
        // SAFETY: a live device; removing it is the point of the test.
        #[allow(unsafe_code)]
        unsafe {
            device12
                .cast::<ID3D12Device5>()
                .expect("ID3D12Device5")
                .RemoveDevice();
        }
        let pixels = bgra(width, height, 6);
        let mut lost = false;
        for index in 0..10 {
            // Texture creation itself may fail on a removed device.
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
    fn mf_decoder_round_trips_an_openh264_stream() {
        let mut encoder = parties_encdec::Registry::with_software()
            .create_encoder(&EncoderConfig {
                preferred_codec: Codec::H264,
                bitrate: 3_000_000,
                allowed_codecs: parties_encdec::CodecSet::of(Codec::H264),
                ..EncoderConfig::new(640, 360)
            })
            .expect("OpenH264")
            .instance;
        let mut decoder = MftDecoder::new(&DecoderConfig::new(Codec::H264)).expect("MFT");
        let mut checked = 0;
        for index in 0..30 {
            let source = i420_of(&bgra(640, 360, index), 640, 360);
            let frame = GpuFrame::from_i420(source.clone(), i64::from(index) * 333_333);
            let Some(unit) = encoder.encode(&frame, index == 0).expect("encoded") else {
                continue;
            };
            if let Some(picture) = decoder.decode(&unit).expect("decodes") {
                let Surface::Nv12(picture) = picture.surface else {
                    panic!("system memory output");
                };
                let picture = picture.to_i420().expect("an NV12 picture converts");
                assert_eq!((picture.width(), picture.height()), (640, 360));
                let at = (unit.timestamp / 333_333) as u32;
                let expected = i420_of(&bgra(640, 360, at), 640, 360);
                assert!(psnr(&expected, &picture) > 30.0, "frame {at}");
                checked += 1;
            }
        }
        assert!(checked >= 20);
    }

    #[test]
    #[ignore = "needs a GPU"]
    fn mf_decoder_decodes_h265_from_the_mf_encoder() {
        let device = device();
        let (width, height) = (1280, 720);
        let mut encoder =
            MftEncoder::new(&config(&device, width, height, 4_000_000), Codec::H265).expect("MFT");
        let units = encode_textures(&mut encoder, &device, (width, height), 20, |i| i == 0);
        let mut decoder = MftDecoder::new(&DecoderConfig::new(Codec::H265)).expect("MFT");
        let mut pictures = 0;
        for unit in &units {
            if let Some(picture) = decoder.decode(unit).expect("decodes") {
                assert_eq!(
                    (picture.width, picture.height),
                    (1280, 720),
                    "cropped to 720"
                );
                pictures += 1;
            }
        }
        assert!(pictures >= 10);
    }

    #[test]
    #[ignore = "needs a GPU"]
    fn mf_decoder_survives_garbage_and_recovers_at_a_keyframe() {
        let mut encoder = parties_encdec::Registry::with_software()
            .create_encoder(&EncoderConfig {
                preferred_codec: Codec::H264,
                allowed_codecs: parties_encdec::CodecSet::of(Codec::H264),
                ..EncoderConfig::new(320, 240)
            })
            .expect("OpenH264")
            .instance;
        let mut decoder = MftDecoder::new(&DecoderConfig::new(Codec::H264)).expect("MFT");
        let garbage = EncodedFrame {
            codec: Codec::H264,
            keyframe: false,
            timestamp: 0,
            data: vec![0, 0, 0, 1, 0x41, 0xff, 0x13, 0x77, 0x00, 0x42],
        };
        // An error or nothing: never a panic.
        let _ = decoder.decode(&garbage);
        let source = i420_of(&bgra(320, 240, 0), 320, 240);
        let key = encoder
            .encode(&GpuFrame::from_i420(source, 0), true)
            .expect("encoded")
            .expect("a keyframe");
        let mut recovered = decoder.decode(&key).ok().flatten().is_some();
        for index in 1..5 {
            let source = i420_of(&bgra(320, 240, index), 320, 240);
            if let Some(unit) = encoder
                .encode(&GpuFrame::from_i420(source, i64::from(index)), false)
                .expect("encoded")
            {
                recovered |= decoder.decode(&unit).ok().flatten().is_some();
            }
        }
        assert!(recovered);
    }
}
