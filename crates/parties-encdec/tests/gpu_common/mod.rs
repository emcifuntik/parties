//! What the GPU tests of the vendor backends (`tests/nvidia.rs`,
//! `tests/amd.rs`) share: devices, synthetic pictures, textures, the PSNR
//! measure and the software decoders to cross-check with. Nothing here runs
//! unless an ignored test calls it.
#![allow(dead_code)]

use parties_encdec::convert::{bgra_to_i420, i420_len};
use parties_encdec::{
    Codec, CodecSet, D3d11Texture, DecoderConfig, EncodedFrame, EncoderConfig, GpuFrame, I420Frame,
    NativeHandle, PixelFormat, Surface, SurfaceLayout, VideoDecoder, VideoEncoder,
};
use windows::Win32::Foundation::HMODULE;
use windows::Win32::Graphics::Direct3D::{D3D_DRIVER_TYPE_HARDWARE, D3D_FEATURE_LEVEL_11_0};
use windows::Win32::Graphics::Direct3D11::{
    D3D11_BIND_RENDER_TARGET, D3D11_BIND_SHADER_RESOURCE, D3D11_CREATE_DEVICE_BGRA_SUPPORT,
    D3D11_CREATE_DEVICE_VIDEO_SUPPORT, D3D11_SDK_VERSION, D3D11_SUBRESOURCE_DATA,
    D3D11_TEXTURE2D_DESC, D3D11_USAGE_DEFAULT, D3D11CreateDevice, ID3D11Device, ID3D11Texture2D,
};
use windows::Win32::Graphics::Direct3D12::{D3D12CreateDevice, ID3D12Device};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC};

/// The timestamp step of the synthetic frames: 30 frames per second in
/// units of 100 ns.
pub const STEP: i64 = 333_333;

/// A Direct3D 11 device on the default adapter.
pub fn device() -> ID3D11Device {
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

/// A Direct3D 12 device on the default adapter: the render device of the
/// decoder tests.
pub fn d3d12_device() -> ID3D12Device {
    let mut device: Option<ID3D12Device> = None;
    // SAFETY: the out pointer is valid; no adapter means the default.
    #[allow(unsafe_code)]
    unsafe { D3D12CreateDevice(None, D3D_FEATURE_LEVEL_11_0, &raw mut device) }
        .expect("a Direct3D 12 device");
    device.expect("a Direct3D 12 device")
}

/// A Direct3D 11 device on top of a Direct3D 12 device, so that the test
/// can remove the device (`ID3D12Device5::RemoveDevice`) and watch the
/// loss surface.
pub fn removable_device() -> (ID3D12Device, ID3D11Device) {
    use windows::Win32::Graphics::Direct3D11on12::D3D11On12CreateDevice;
    use windows::Win32::Graphics::Direct3D12::{
        D3D12_COMMAND_LIST_TYPE_DIRECT, D3D12_COMMAND_QUEUE_DESC, ID3D12CommandQueue,
    };
    use windows::core::Interface;

    let device12 = d3d12_device();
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
    (device12, device.expect("a device"))
}

/// Removes a Direct3D 12 device.
pub fn remove(device12: &ID3D12Device) {
    use windows::Win32::Graphics::Direct3D12::ID3D12Device5;
    use windows::core::Interface;
    // SAFETY: a live device; removing it is the point of the test.
    #[allow(unsafe_code)]
    unsafe {
        device12
            .cast::<ID3D12Device5>()
            .expect("ID3D12Device5")
            .RemoveDevice();
    }
}

/// A BGRA picture: a moving gradient and a sliding box.
pub fn bgra(width: u32, height: u32, t: u32) -> Vec<u8> {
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

/// A BGRA texture with `pixels`.
pub fn texture(device: &ID3D11Device, width: u32, height: u32, pixels: &[u8]) -> ID3D11Texture2D {
    try_texture(device, width, height, pixels).expect("a texture")
}

/// A BGRA texture with `pixels`, or `None` when the device refuses (a
/// removed device does).
pub fn try_texture(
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
    // SAFETY: the description and data are valid for the call; the data
    // holds `height` rows of `width * 4` bytes.
    #[allow(unsafe_code)]
    unsafe { device.CreateTexture2D(&desc, Some(&data), Some(&raw mut texture)) }.ok()?;
    texture
}

/// The frame of a texture, with the timestamp of frame `index`.
pub fn frame(texture: ID3D11Texture2D, width: u32, height: u32, index: u32) -> GpuFrame {
    GpuFrame {
        timestamp: i64::from(index) * STEP,
        width,
        height,
        surface: Surface::D3d11(D3d11Texture {
            texture: NativeHandle::new(texture),
            layout: SurfaceLayout::uncropped(width, height, PixelFormat::Bgra8),
        }),
    }
}

/// An encoder configuration on `device`.
pub fn config(
    device: &ID3D11Device,
    width: u32,
    height: u32,
    bitrate: u32,
    codec: Codec,
) -> EncoderConfig {
    EncoderConfig {
        fps: 30,
        bitrate,
        preferred_codec: codec,
        device: Some(NativeHandle::new(device.clone())),
        ..EncoderConfig::new(width, height)
    }
    .normalized()
    .expect("a valid configuration")
}

/// The I420 picture of BGRA pixels, as the reference of the PSNR.
pub fn i420_of(pixels: &[u8], width: u32, height: u32) -> I420Frame {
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

/// The PSNR of the luma planes, in dB.
pub fn psnr(source: &I420Frame, decoded: &I420Frame) -> f64 {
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

/// The software decoder of `codec`, when this build has one (OpenH264 for
/// H.264, the AV1 decoder for AV1; none for H.265).
pub fn software_decoder(codec: Codec) -> Option<Box<dyn VideoDecoder>> {
    parties_encdec::Registry::with_software()
        .create_decoder(&DecoderConfig::new(codec))
        .ok()
        .map(|created| created.instance)
}

/// An H.264 stream made in software, for the decoder tests.
pub fn software_h264_stream(width: u32, height: u32, count: u32) -> Vec<EncodedFrame> {
    let mut encoder = parties_encdec::Registry::with_software()
        .create_encoder(&EncoderConfig {
            preferred_codec: Codec::H264,
            bitrate: 3_000_000,
            allowed_codecs: CodecSet::of(Codec::H264),
            ..EncoderConfig::new(width, height)
        })
        .expect("OpenH264")
        .instance;
    (0..count)
        .filter_map(|index| {
            let picture = i420_of(&bgra(width, height, index), width, height);
            let frame = GpuFrame::from_i420(picture, i64::from(index) * STEP);
            encoder.encode(&frame, index == 0).expect("encoded")
        })
        .collect()
}

/// Encodes `count` frames, each in a texture of its own; returns the
/// access units.
pub fn encode_textures(
    encoder: &mut dyn VideoEncoder,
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

/// Encodes `count` frames from a pool of `pool` textures, rewritten for
/// each frame as a capture pool is.
pub fn encode_from_pool(
    encoder: &mut dyn VideoEncoder,
    device: &ID3D11Device,
    (width, height): (u32, u32),
    count: u32,
    pool: u32,
) -> Vec<EncodedFrame> {
    let textures: Vec<ID3D11Texture2D> = (0..pool)
        .map(|index| texture(device, width, height, &bgra(width, height, index)))
        .collect();
    let handles: Vec<NativeHandle> = textures.iter().cloned().map(NativeHandle::new).collect();
    let mut out = Vec::new();
    for index in 0..count {
        let slot = (index % pool) as usize;
        let frame = GpuFrame {
            timestamp: i64::from(index) * STEP,
            width,
            height,
            surface: Surface::D3d11(D3d11Texture {
                texture: handles[slot].clone(),
                layout: SurfaceLayout::uncropped(width, height, PixelFormat::Bgra8),
            }),
        };
        if let Some(unit) = encoder.encode(&frame, index == 0).expect("encoded") {
            out.push(unit);
        }
    }
    out
}

/// A picture in system memory as I420: the software decoders hand out I420,
/// the hardware decoders' host paths NV12 from their pool.
pub fn in_memory(surface: &Surface) -> I420Frame {
    match surface {
        Surface::I420(picture) => picture.clone(),
        Surface::Nv12(picture) => picture.to_i420().expect("an NV12 picture converts"),
        other => panic!("a picture in memory, not {}", other.kind()),
    }
}

/// Decodes `units` and checks every picture against its source; returns
/// how many were checked.
pub fn check_round_trip(
    decoder: &mut dyn VideoDecoder,
    units: &[EncodedFrame],
    (width, height): (u32, u32),
    floor_db: f64,
) -> usize {
    let mut checked = 0;
    for unit in units {
        if let Some(picture) = decoder.decode(unit).expect("decodes") {
            let picture = in_memory(&picture.surface);
            let index = (unit.timestamp / STEP) as u32;
            let source = i420_of(&bgra(width, height, index), width, height);
            let db = psnr(&source, &picture);
            assert!(db > floor_db, "frame {index}: {db:.1} dB");
            checked += 1;
        }
    }
    checked
}
