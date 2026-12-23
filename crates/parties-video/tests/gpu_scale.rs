//! The Direct3D 11 scaler on a real device: a known BGRA pattern of
//! 3840x2160 scaled to 1920x1080 (2:1) and to a quarter, 960x540 (4:1),
//! read back and checked: size, orientation, colours kept at full range,
//! and filtering, which a single bilinear tap would not pass at 4:1.
//!
//! Ignored: it needs a Direct3D 11 device. By default that is the
//! hardware adapter (the GPU); with `PARTIES_SCALE_TEST_ADAPTER=warp` it is
//! WARP, Windows' software rasteriser, which touches no GPU:
//!
//! ```text
//! cargo test -p parties-video --test gpu_scale -- --ignored --nocapture
//! PARTIES_SCALE_TEST_ADAPTER=warp cargo test -p parties-video --test gpu_scale -- --ignored
//! ```
//!
//! No window is opened.

#![cfg(windows)]

use parties_encdec::backends::d3d11::Readback;
use parties_encdec::{D3d11Texture, GpuFrame, NativeHandle, PixelFormat, Surface, SurfaceLayout};
use parties_video::GpuScaler;
use parties_video::source::windows::create_d3d11_device;
use parties_video::source::windows::scaler::D3d11Scaler;
use windows::Win32::Foundation::HMODULE;
use windows::Win32::Graphics::Direct3D::D3D_DRIVER_TYPE_WARP;
use windows::Win32::Graphics::Direct3D11::{
    D3D11_BIND_RENDER_TARGET, D3D11_BIND_SHADER_RESOURCE, D3D11_CREATE_DEVICE_BGRA_SUPPORT,
    D3D11_SDK_VERSION, D3D11_SUBRESOURCE_DATA, D3D11_TEXTURE2D_DESC, D3D11_USAGE_DEFAULT,
    D3D11CreateDevice, ID3D11Device, ID3D11Texture2D,
};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC};

const WIDTH: u32 = 3840;
const HEIGHT: u32 = 2160;

/// The device the test runs on, and its name for the messages.
fn device() -> (ID3D11Device, &'static str) {
    let wanted = std::env::var("PARTIES_SCALE_TEST_ADAPTER").unwrap_or_default();
    if wanted.eq_ignore_ascii_case("warp") {
        let mut device = None;
        // SAFETY: no adapter and no software module are passed, which the
        // API allows with the WARP driver type; `device` is valid to write
        // to; the feature level and context outputs are not asked for.
        #[allow(unsafe_code)]
        unsafe {
            D3D11CreateDevice(
                None,
                D3D_DRIVER_TYPE_WARP,
                HMODULE::default(),
                D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                None,
                D3D11_SDK_VERSION,
                Some(&mut device),
                None,
                None,
            )
        }
        .unwrap_or_else(|error| panic!("no WARP device: {error}"));
        (device.expect("WARP gave no device"), "WARP")
    } else {
        let device = create_d3d11_device()
            .unwrap_or_else(|error| panic!("no hardware Direct3D 11 device: {error}"));
        (device, "the hardware adapter")
    }
}

/// The pattern, as BGRA bytes: blue in every fourth column (thin vertical
/// lines, a quarter of the columns lit), green in the top half, red in the
/// left half, opaque.
fn pattern() -> Vec<u8> {
    let mut pixels = Vec::with_capacity((WIDTH * HEIGHT * 4) as usize);
    for y in 0..HEIGHT {
        for x in 0..WIDTH {
            let lit = |on: bool| if on { 255 } else { 0 };
            pixels.extend_from_slice(&[
                lit(x % 4 == 0),
                lit(y < HEIGHT / 2),
                lit(x < WIDTH / 2),
                255,
            ]);
        }
    }
    pixels
}

/// The pattern as a texture of the kind the capture ring holds.
fn source_texture(device: &ID3D11Device) -> ID3D11Texture2D {
    let pixels = pattern();
    let desc = D3D11_TEXTURE2D_DESC {
        Width: WIDTH,
        Height: HEIGHT,
        MipLevels: 1,
        ArraySize: 1,
        Format: DXGI_FORMAT_B8G8R8A8_UNORM,
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        Usage: D3D11_USAGE_DEFAULT,
        BindFlags: (D3D11_BIND_SHADER_RESOURCE.0 | D3D11_BIND_RENDER_TARGET.0).cast_unsigned(),
        CPUAccessFlags: 0,
        MiscFlags: 0,
    };
    let data = D3D11_SUBRESOURCE_DATA {
        pSysMem: pixels.as_ptr().cast(),
        SysMemPitch: WIDTH * 4,
        SysMemSlicePitch: 0,
    };
    let mut texture = None;
    // SAFETY: a complete description; `data` points to `HEIGHT` rows of
    // `WIDTH * 4` bytes, which `pixels` holds until after the call;
    // `texture` is valid to write to.
    #[allow(unsafe_code)]
    unsafe { device.CreateTexture2D(&desc, Some(&data), Some(&mut texture)) }
        .unwrap_or_else(|error| panic!("the source texture: {error}"));
    texture.expect("no source texture")
}

/// A pixel of a read-back picture: (blue, green, red, alpha).
fn pixel(rows: &[u8], pitch: usize, x: u32, y: u32) -> [u8; 4] {
    let at = y as usize * pitch + x as usize * 4;
    [rows[at], rows[at + 1], rows[at + 2], rows[at + 3]]
}

/// Scales the pattern to `width` x `height` and checks the result.
fn check(
    scaler: &mut D3d11Scaler,
    device: &ID3D11Device,
    frame: &GpuFrame,
    width: u32,
    height: u32,
) {
    let scaled = scaler
        .scale(frame, width, height)
        .unwrap_or_else(|error| panic!("scaling to {width}x{height} failed: {error}"));
    assert_eq!((scaled.width, scaled.height), (width, height));
    assert_eq!(scaled.timestamp, frame.timestamp);
    let Surface::D3d11(texture) = &scaled.surface else {
        panic!("the scaled frame is not a Direct3D 11 texture");
    };
    assert_eq!(
        texture.layout,
        SurfaceLayout::uncropped(width, height, PixelFormat::Bgra8)
    );
    let target = texture
        .texture
        .downcast_ref::<ID3D11Texture2D>()
        .expect("the scaled frame holds a texture")
        .clone();
    let mut readback = Readback::new(device, width, height)
        .unwrap_or_else(|error| panic!("the staging texture: {error}"));
    readback
        .read(&target, |rows, pitch| {
            // Orientation and range: the quadrants keep their colours, and
            // 255 stays 255 (a limited-range conversion would give 235).
            let top_left = pixel(rows, pitch, width / 4, height / 4);
            let bottom_right = pixel(rows, pitch, width * 3 / 4, height * 3 / 4);
            assert!(
                top_left[1] >= 250 && top_left[2] >= 250,
                "{width}x{height}: the top left is green and red: {top_left:?}"
            );
            assert!(
                bottom_right[1] <= 5 && bottom_right[2] <= 5,
                "{width}x{height}: the bottom right is neither: {bottom_right:?}"
            );
            assert!(top_left[3] >= 250, "opaque: {top_left:?}");
            // The thin lines: a quarter of the columns lit, so a filtered
            // picture has a mean blue of a quarter of 255 over any run of
            // columns, and at 4:1 every pixel is about that. One bilinear
            // tap at 4:1 falls between two dark columns: 0.
            let row = height / 3;
            let blues: Vec<u8> = (width / 8..width / 8 + 64)
                .map(|x| pixel(rows, pitch, x, row)[0])
                .collect();
            let mean = blues.iter().map(|&b| u32::from(b)).sum::<u32>() / 64;
            assert!(
                (44..=84).contains(&mean),
                "{width}x{height}: mean blue of the lines {mean}, about 64 expected: {blues:?}"
            );
            if WIDTH / width >= 4 {
                assert!(
                    blues.iter().all(|&b| (24..=104).contains(&b)),
                    "{width}x{height}: at 4:1 every pixel averages its four columns: {blues:?}"
                );
            }
            println!(
                "{width}x{height}: top left {top_left:?}, bottom right {bottom_right:?}, \
                 blue {:?}",
                &blues[..8]
            );
        })
        .unwrap_or_else(|error| panic!("reading back {width}x{height}: {error}"));
}

#[test]
#[ignore = "needs a Direct3D 11 device: the GPU, or WARP with PARTIES_SCALE_TEST_ADAPTER=warp"]
fn the_shader_scales_4k_to_1080p_and_to_a_quarter() {
    let (device, name) = device();
    println!("running on {name}");
    let source = source_texture(&device);
    let frame = GpuFrame {
        timestamp: 1234,
        width: WIDTH,
        height: HEIGHT,
        surface: Surface::D3d11(D3d11Texture {
            texture: NativeHandle::new(source),
            layout: SurfaceLayout::uncropped(WIDTH, HEIGHT, PixelFormat::Bgra8),
        }),
    };
    let mut scaler = D3d11Scaler::new(device.clone())
        .unwrap_or_else(|error| panic!("no scaler on {name}: {error}"));
    check(&mut scaler, &device, &frame, 1920, 1080);
    assert_eq!(scaler.memory_bytes(), 1920 * 1080 * 4);
    check(&mut scaler, &device, &frame, 960, 540);
    // A new size emptied the pool.
    assert_eq!(scaler.memory_bytes(), 960 * 540 * 4);
    // The pool is a ring of four.
    for _ in 0..6 {
        scaler.scale(&frame, 960, 540).expect("scales again");
    }
    assert_eq!(scaler.memory_bytes(), 4 * 960 * 540 * 4);
}
