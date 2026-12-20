//! The Direct3D 11 preview reader on a real device: a known BGRA pattern
//! of 3840x2160 read back as an NV12 picture of 1280x720 and checked:
//! size, orientation, the BT.709 limited-range colours of each quadrant,
//! the order of submissions, the ring's bound, and a cropped frame.
//!
//! Ignored: it needs a Direct3D 11 device. By default that is the
//! hardware adapter (the GPU); with `PARTIES_SCALE_TEST_ADAPTER=warp` it is
//! WARP, Windows' software rasteriser, which touches no GPU:
//!
//! ```text
//! cargo test -p parties-video --test gpu_preview -- --ignored --nocapture
//! PARTIES_SCALE_TEST_ADAPTER=warp cargo test -p parties-video --test gpu_preview -- --ignored --nocapture
//! ```
//!
//! No window is opened.

#![cfg(windows)]

use std::time::{Duration, Instant};

use parties_encdec::{
    D3d11Texture, GpuFrame, NativeHandle, Nv12Frame, Nv12Pool, PixelFormat, Surface, SurfaceLayout,
};
use parties_video::preview::{
    Collected, PREVIEW_POOL_BUFFERS, PREVIEW_READBACK_SLOTS, bt709_limited, preview_size,
};
use parties_video::source::windows::create_d3d11_device;
use parties_video::source::windows::preview::D3d11PreviewReader;
use parties_video::{GpuPreview, PreviewReader, PreviewReaderFactory};
use windows::Win32::Foundation::HMODULE;
use windows::Win32::Graphics::Direct3D::D3D_DRIVER_TYPE_WARP;
use windows::Win32::Graphics::Direct3D11::{
    D3D11_BIND_RENDER_TARGET, D3D11_BIND_SHADER_RESOURCE, D3D11_CREATE_DEVICE_BGRA_SUPPORT,
    D3D11_SDK_VERSION, D3D11_SUBRESOURCE_DATA, D3D11_TEXTURE2D_DESC, D3D11_USAGE_DEFAULT,
    D3D11CreateDevice, ID3D11Device, ID3D11Texture2D,
};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC};
use windows::Win32::Graphics::Dxgi::IDXGIDevice;
use windows::core::Interface;

const WIDTH: u32 = 3840;
const HEIGHT: u32 = 2160;

/// The colours of the quadrants, as (red, green, blue): top left, top
/// right, bottom left, bottom right. Pure primaries and two mixed colours,
/// so that a wrong matrix or a swapped channel shows.
const QUADRANTS: [(u8, u8, u8); 4] = [(255, 0, 0), (0, 255, 0), (40, 60, 230), (180, 120, 60)];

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

/// The name of the adapter `device` runs on, for the messages.
fn adapter_name(device: &ID3D11Device) -> String {
    let Ok(dxgi) = device.cast::<IDXGIDevice>() else {
        return "an unknown adapter".to_owned();
    };
    // SAFETY: a live DXGI device; the calls return its adapter and fill a
    // description by value.
    #[allow(unsafe_code)]
    let desc = unsafe { dxgi.GetAdapter().and_then(|adapter| adapter.GetDesc()) };
    desc.map_or_else(
        |_| "an unknown adapter".to_owned(),
        |desc| {
            let end = desc
                .Description
                .iter()
                .position(|&c| c == 0)
                .unwrap_or(desc.Description.len());
            String::from_utf16_lossy(&desc.Description[..end])
        },
    )
}

/// The quadrant of a pixel of the pattern.
const fn quadrant(x: u32, y: u32) -> usize {
    (x >= WIDTH / 2) as usize + 2 * (y >= HEIGHT / 2) as usize
}

/// The pattern as a texture of the kind the capture ring holds.
fn source_texture(device: &ID3D11Device) -> ID3D11Texture2D {
    let mut pixels = Vec::with_capacity((WIDTH * HEIGHT * 4) as usize);
    for y in 0..HEIGHT {
        for x in 0..WIDTH {
            let (r, g, b) = QUADRANTS[quadrant(x, y)];
            pixels.extend_from_slice(&[b, g, r, 255]);
        }
    }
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

/// `(Y, U, V)` of a picture at `(x, y)`.
fn yuv(picture: &Nv12Frame, x: u32, y: u32) -> (u8, u8, u8) {
    let stride = picture.stride();
    let luma = picture.y()[y as usize * stride + x as usize];
    let at = (y / 2) as usize * stride + (x / 2 * 2) as usize;
    (luma, picture.uv()[at], picture.uv()[at + 1])
}

fn close(got: (u8, u8, u8), want: (u8, u8, u8)) -> bool {
    let near = |a: u8, b: u8| a.abs_diff(b) <= 2;
    near(got.0, want.0) && near(got.1, want.1) && near(got.2, want.2)
}

/// Collects until a picture comes, without ever blocking in the reader.
fn picture(reader: &mut D3d11PreviewReader, pool: &Nv12Pool) -> (GpuFrame, i64, u32) {
    let started = Instant::now();
    let mut not_ready = 0;
    loop {
        match reader.collect(pool).expect("collects") {
            Collected::Picture { frame, tag } => return (frame, tag, not_ready),
            Collected::NotReady => not_ready += 1,
            other => panic!("expected a picture, got {other:?}"),
        }
        assert!(
            started.elapsed() < Duration::from_secs(10),
            "no picture in 10 s"
        );
        std::thread::sleep(Duration::from_millis(1));
    }
}

#[test]
#[ignore = "needs a Direct3D 11 device: the GPU, or WARP with PARTIES_SCALE_TEST_ADAPTER=warp"]
fn a_4k_capture_is_read_back_as_a_small_nv12_picture() {
    let (device, name) = device();
    println!("running on {name}: {}", adapter_name(&device));
    let source = source_texture(&device);
    let handle = NativeHandle::new(source);
    let frame = GpuFrame {
        timestamp: 1234,
        width: WIDTH,
        height: HEIGHT,
        surface: Surface::D3d11(D3d11Texture {
            texture: handle.clone(),
            layout: SurfaceLayout::uncropped(WIDTH, HEIGHT, PixelFormat::Bgra8),
        }),
    };
    let size = preview_size(WIDTH, HEIGHT).expect("a preview size");
    assert_eq!(size, (1280, 720));
    let mut reader = D3d11PreviewReader::new(device.clone())
        .unwrap_or_else(|error| panic!("no reader on {name}: {error}"));
    let pool = Nv12Pool::new(PREVIEW_POOL_BUFFERS);
    assert!(matches!(reader.collect(&pool), Ok(Collected::Idle)));

    // As many submissions as the ring is long fill it; one more waits for
    // a collect.
    let started = Instant::now();
    assert!(reader.submit(&frame, size, 1).expect("submits"));
    let submit_time = started.elapsed();
    let ring = PREVIEW_READBACK_SLOTS as i64;
    for tag in 2..=ring {
        assert!(reader.submit(&frame, size, tag).expect("submits"));
    }
    assert!(
        !reader
            .submit(&frame, size, ring + 1)
            .expect("refuses, not fails")
    );
    // The targets, and a staging pair for each slot of the ring.
    assert_eq!(
        reader.memory_bytes(),
        (PREVIEW_READBACK_SLOTS as u64 + 1) * (1280 * 720 * 3 / 2)
    );

    let (first, tag, not_ready) = picture(&mut reader, &pool);
    assert_eq!(tag, 1, "collected in the order submitted");
    for expected in 2..=ring {
        let (next, tag, _) = picture(&mut reader, &pool);
        assert_eq!(tag, expected);
        drop(next);
    }
    assert!(matches!(reader.collect(&pool), Ok(Collected::Idle)));

    assert_eq!(first.timestamp, 1234);
    let picture_nv12 = first.as_nv12().expect("NV12 in memory");
    assert_eq!((picture_nv12.width(), picture_nv12.height()), size);
    let (w, h) = size;
    let centres = [
        (w / 4, h / 4),
        (w * 3 / 4, h / 4),
        (w / 4, h * 3 / 4),
        (w * 3 / 4, h * 3 / 4),
    ];
    for (index, &(x, y)) in centres.iter().enumerate() {
        let (r, g, b) = QUADRANTS[index];
        let want = bt709_limited(r, g, b);
        let got = yuv(picture_nv12, x, y);
        println!("quadrant {index} ({r}, {g}, {b}): got {got:?}, want {want:?}");
        assert!(
            close(got, want),
            "quadrant {index}: got {got:?}, want {want:?}"
        );
    }
    println!("submit {submit_time:?}; {not_ready} collects found the first picture not ready");

    // The right half's top quadrant alone, cropped: the whole picture is
    // that green, at the preview size of 1920x1080.
    let cropped = GpuFrame {
        timestamp: 99,
        width: WIDTH / 2,
        height: HEIGHT / 2,
        surface: Surface::D3d11(D3d11Texture {
            texture: handle,
            layout: SurfaceLayout {
                crop_x: WIDTH / 2,
                ..SurfaceLayout::uncropped(WIDTH, HEIGHT, PixelFormat::Bgra8)
            },
        }),
    };
    let size = preview_size(WIDTH / 2, HEIGHT / 2).expect("a preview size");
    assert!(reader.submit(&cropped, size, 7).expect("submits"));
    let (green, tag, _) = picture(&mut reader, &pool);
    assert_eq!((tag, green.timestamp), (7, 99));
    let green = green.as_nv12().expect("NV12 in memory");
    let (r, g, b) = QUADRANTS[1];
    let want = bt709_limited(r, g, b);
    for (x, y) in [
        (0, 0),
        (size.0 - 1, 0),
        (size.0 / 2, size.1 / 2),
        (size.0 - 1, size.1 - 1),
    ] {
        let got = yuv(green, x, y);
        assert!(close(got, want), "({x}, {y}): got {got:?}, want {want:?}");
    }
    println!("cropped: {:?} at {size:?}", yuv(green, 0, 0));
}

/// The measurement behind "the user's own preview is as smooth as the
/// share": a 4K capture offered at the rate of a share, on the clock, to
/// the preview with the real reader. Prints how many of the frames came
/// back as pictures, and what a turn of the capture thread cost.
#[test]
#[ignore = "needs a Direct3D 11 device: the GPU, or WARP with PARTIES_SCALE_TEST_ADAPTER=warp"]
fn the_preview_keeps_the_rate_of_the_share_on_a_real_device() {
    let (device, name) = device();
    println!("running on {name}: {}", adapter_name(&device));
    let frame = GpuFrame {
        timestamp: 0,
        width: WIDTH,
        height: HEIGHT,
        surface: Surface::D3d11(D3d11Texture {
            texture: NativeHandle::new(source_texture(&device)),
            layout: SurfaceLayout::uncropped(WIDTH, HEIGHT, PixelFormat::Bgra8),
        }),
    };
    for fps in [30_u32, 60] {
        let reader_device = device.clone();
        let mut preview = GpuPreview::new(Some(PreviewReaderFactory::new(move || {
            D3d11PreviewReader::new(reader_device.clone())
                .map(|reader| Box::new(reader) as Box<dyn PreviewReader>)
        })));
        preview.set_fps(fps);
        let frames = 2 * i64::from(fps);
        let interval = Duration::from_micros(1_000_000 / u64::from(fps));
        let started = Instant::now();
        let mut pictures = 0_u32;
        let mut longest = Duration::ZERO;
        let mut spent = Duration::ZERO;
        for n in 0..frames {
            let due = interval * u32::try_from(n).expect("a small count");
            if let Some(wait) = due.checked_sub(started.elapsed()) {
                std::thread::sleep(wait);
            }
            let turn = Instant::now();
            // The picture is let go at once, as the slot's next replaces it.
            pictures += u32::from(
                preview
                    .offer(&frame, n * 1_000_000 / i64::from(fps))
                    .is_some(),
            );
            let took = turn.elapsed();
            longest = longest.max(took);
            spent += took;
        }
        let stats = preview.stats();
        println!(
            "{fps} fps for 2 s on {name}: {pictures} of {frames} frames came back; {} submitted, {} not ready, {} pool exhausted; a turn took {:?} on average, {longest:?} at most",
            stats.submitted,
            stats.not_ready,
            stats.pool_exhausted,
            spent / u32::try_from(frames).expect("a small count"),
        );
        assert!(!stats.given_up, "{stats:?}");
        // On a GPU every frame but the last comes back. WARP draws on the
        // CPU and may fall behind on a busy machine: it must still show
        // far more than the 15 a second the preview was held to before.
        let floor = if name == "WARP" {
            frames * 2 / 3
        } else {
            frames - 4
        };
        assert!(
            i64::from(pictures) >= floor,
            "{pictures} of {frames} at {fps} fps: {stats:?}"
        );
    }
}
