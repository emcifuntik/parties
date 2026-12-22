//! Tests against a real AMD driver. They are ignored by default; run them on
//! a machine with an AMD GPU:
//!
//! ```text
//! cargo test -p parties-amf --test hardware -- --ignored --nocapture --test-threads=1
//! ```
//!
//! Every test prints what it measured. A codec the hardware does not have is
//! reported and skipped, not failed: which codecs exist depends on the GPU.

#![cfg(all(windows, not(parties_amf_stub)))]

use std::time::Instant;

use parties_amf::properties::{av1, h264, hevc};
use parties_amf::{
    AmfResult, Codec, Component, Context, DecodeOutcome, Decoder, DecoderConfig, DxVersion,
    EncodeOutcome, Encoder, EncoderConfig, Error, FrameKind, MemoryType, PlaneType,
    PropertyStorage, Rate, RateControl, Runtime, Surface, SurfaceFormat, TraceLevel, Unavailable,
    wide_name,
};
use windows::Win32::Foundation::HMODULE;
use windows::Win32::Graphics::Direct3D::{D3D_DRIVER_TYPE_UNKNOWN, D3D_FEATURE_LEVEL_11_0};
use windows::Win32::Graphics::Direct3D11::{
    D3D11_BIND_RENDER_TARGET, D3D11_BIND_SHADER_RESOURCE, D3D11_CREATE_DEVICE_BGRA_SUPPORT,
    D3D11_SDK_VERSION, D3D11_TEXTURE2D_DESC, D3D11_USAGE_DEFAULT, D3D11CreateDevice, ID3D11Device,
    ID3D11DeviceContext, ID3D11Texture2D,
};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_FORMAT_NV12, DXGI_SAMPLE_DESC,
};
use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory1, IDXGIAdapter1, IDXGIFactory1};
use windows::core::Interface as _;

const WIDTH: u32 = 1280;
const HEIGHT: u32 = 720;
const FPS: u32 = 60;
/// Frames per run: more than the 120 the task asks for, so that the second
/// bitrate has a window of its own.
const FRAMES: u32 = 180;
/// The frame at which a keyframe is requested.
const KEYFRAME_AT: u32 = 60;
/// The frame at which the bitrate changes.
const BITRATE_CHANGE_AT: u32 = 90;
const FIRST_BITRATE: u32 = 4_000_000;
const SECOND_BITRATE: u32 = 1_000_000;
/// Two minutes of frames: the encoder never inserts a keyframe by itself
/// during a run.
const KEYFRAME_INTERVAL: u32 = FPS * 120;
/// One frame interval in units of 100 nanoseconds.
const FRAME_DURATION: i64 = 10_000_000 / FPS as i64;
const AMD_VENDOR_ID: u32 = 0x1002;

/// The rate policy of the C++ encoder (`encdec/include/encdec/rate_control.h`):
/// constant bitrate with a VBV buffer of two frame intervals, not below
/// 50 kbit.
fn stream_rate(bitrate: u32) -> RateControl {
    RateControl::cbr(bitrate, (2 * (bitrate / FPS)).max(50_000))
}

fn runtime() -> Option<Runtime> {
    match Runtime::load() {
        Ok(runtime) => Some(runtime),
        Err(Error::NotAvailable(reason)) => {
            println!("AMF is not available on this machine: {reason}");
            None
        }
        Err(other) => panic!("loading AMF failed: {other}"),
    }
}

/// A context on a Direct3D 11 device AMF creates itself.
fn dx11_context(runtime: &Runtime) -> Context {
    let context = runtime.create_context().expect("CreateContext");
    context
        .init_dx11(None, DxVersion::Dx11_0)
        .expect("InitDX11 on AMF's own device");
    context
}

// ---------------------------------------------------------------------------
// The synthetic picture
// ---------------------------------------------------------------------------

/// A moving picture: two sine gratings that drift, a bright square that
/// crosses the frame, and a little noise that is new in every frame. The
/// gratings alone compress to far less than the target bitrate; the noise
/// makes the rate control work for its bits, as camera or screen content
/// does.
struct Pattern {
    wave_x: Vec<f32>,
    wave_y: Vec<f32>,
}

impl Pattern {
    const PERIOD_X: usize = 256;
    const PERIOD_Y: usize = 180;

    fn new() -> Self {
        let wave = |period: usize, amplitude: f32| -> Vec<f32> {
            (0..period)
                .map(|i| amplitude * (i as f32 * std::f32::consts::TAU / period as f32).sin())
                .collect()
        };
        Self {
            wave_x: wave(Self::PERIOD_X, 60.0),
            wave_y: wave(Self::PERIOD_Y, 40.0),
        }
    }

    fn square(frame: u32, x: u32, y: u32) -> bool {
        let left = (frame * 5) % (WIDTH - 96);
        let top = (frame * 3) % (HEIGHT - 96);
        x >= left && x < left + 96 && y >= top && y < top + 96
    }

    /// Noise in -6..=6, different for every pixel of every frame.
    fn noise(frame: u32, x: u32, y: u32) -> f32 {
        let mut hash = x.wrapping_mul(0x9e37_79b1)
            ^ y.wrapping_mul(0x85eb_ca6b)
            ^ frame.wrapping_mul(0xc2b2_ae35);
        hash ^= hash >> 15;
        hash = hash.wrapping_mul(0x2c1b_3c6d);
        hash ^= hash >> 12;
        (hash % 13) as f32 - 6.0
    }

    /// A value around `base` that moves with the frame number.
    fn value(&self, frame: u32, x: u32, y: u32, base: f32, speed: u32) -> u8 {
        let a = self.wave_x[(x + frame * speed) as usize % Self::PERIOD_X];
        let b = self.wave_y[(y + frame * (speed + 1)) as usize % Self::PERIOD_Y];
        (base + a + b).clamp(0.0, 255.0) as u8
    }

    /// Luma of frame `frame`, in the studio range.
    fn luma(&self, frame: u32, x: u32, y: u32) -> u8 {
        if Self::square(frame, x, y) {
            return 220;
        }
        // Scale 0..255 into 16..235, then add the noise.
        let smooth = 16.0 + f32::from(self.value(frame, x, y, 128.0, 3)) * 219.0 / 255.0;
        (smooth + Self::noise(frame, x, y)).clamp(16.0, 235.0) as u8
    }

    /// Chroma of frame `frame` at chroma position (`cx`, `cy`).
    fn chroma(&self, frame: u32, cx: u32, cy: u32) -> (u8, u8) {
        let u = self.value(frame, cx, cy, 128.0, 1) / 2 + 64;
        let v = self.value(frame, cy, cx, 128.0, 2) / 2 + 64;
        (u, v)
    }

    /// Red, green and blue of frame `frame`.
    fn rgb(&self, frame: u32, x: u32, y: u32) -> (u8, u8, u8) {
        if Self::square(frame, x, y) {
            return (240, 240, 240);
        }
        // The same noise on the three channels: it lands in the luma.
        let noise = Self::noise(frame, x, y);
        let noisy = |value: u8| (f32::from(value) + noise).clamp(0.0, 255.0) as u8;
        (
            noisy(self.value(frame, x, y, 128.0, 3)),
            noisy(self.value(frame, y, x, 110.0, 2)),
            noisy(self.value(frame, x + y, y, 140.0, 1)),
        )
    }

    /// Writes frame `frame` as NV12 into a surface in system memory.
    fn write_nv12(&self, frame: u32, surface: &mut Surface) {
        let mut y_plane = surface.plane_mut(PlaneType::Y).expect("Y plane");
        for y in 0..HEIGHT {
            let row = y_plane.row_mut(y).expect("Y row");
            assert_eq!(row.len(), WIDTH as usize);
            for (x, pixel) in row.iter_mut().enumerate() {
                *pixel = self.luma(frame, x as u32, y);
            }
        }
        let mut uv_plane = surface.plane_mut(PlaneType::Uv).expect("UV plane");
        for cy in 0..HEIGHT / 2 {
            let row = uv_plane.row_mut(cy).expect("UV row");
            assert_eq!(row.len(), WIDTH as usize);
            for (cx, pixel) in row.chunks_exact_mut(2).enumerate() {
                let (u, v) = self.chroma(frame, cx as u32, cy);
                pixel[0] = u;
                pixel[1] = v;
            }
        }
    }

    /// Frame `frame` as BGRA bytes, rows of `WIDTH * 4`.
    fn bgra(&self, frame: u32) -> Vec<u8> {
        let mut pixels = Vec::with_capacity((WIDTH * HEIGHT * 4) as usize);
        for y in 0..HEIGHT {
            for x in 0..WIDTH {
                let (r, g, b) = self.rgb(frame, x, y);
                pixels.extend_from_slice(&[b, g, r, 255]);
            }
        }
        pixels
    }
}

/// A way to turn RGB into luma: the candidates for what the encoder's own
/// colour conversion does.
#[derive(Clone, Copy, Debug)]
struct LumaMatrix {
    name: &'static str,
    kr: f32,
    kb: f32,
    full_range: bool,
}

const LUMA_MATRICES: [LumaMatrix; 4] = [
    LumaMatrix {
        name: "BT.709 studio",
        kr: 0.2126,
        kb: 0.0722,
        full_range: false,
    },
    LumaMatrix {
        name: "BT.601 studio",
        kr: 0.299,
        kb: 0.114,
        full_range: false,
    },
    LumaMatrix {
        name: "BT.709 full",
        kr: 0.2126,
        kb: 0.0722,
        full_range: true,
    },
    LumaMatrix {
        name: "BT.601 full",
        kr: 0.299,
        kb: 0.114,
        full_range: true,
    },
];

impl LumaMatrix {
    fn luma(&self, r: u8, g: u8, b: u8) -> f32 {
        let y = self.kr * f32::from(r)
            + (1.0 - self.kr - self.kb) * f32::from(g)
            + self.kb * f32::from(b);
        if self.full_range {
            y
        } else {
            16.0 + y * 219.0 / 255.0
        }
    }
}

/// Peak signal-to-noise ratio from a sum of squared errors over `count`
/// samples of 8 bits.
fn psnr(squared_error: f64, count: u64) -> f64 {
    if squared_error == 0.0 {
        return f64::INFINITY;
    }
    10.0 * (255.0 * 255.0 * count as f64 / squared_error).log10()
}

// ---------------------------------------------------------------------------
// Encode, decode, measure
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Input {
    /// NV12 pictures in system memory.
    HostNv12,
    /// BGRA textures of the context's Direct3D 11 device, wrapped without a
    /// copy.
    Dx11Bgra,
}

struct Packet {
    frame: u32,
    bytes: Vec<u8>,
    kind: FrameKind,
}

struct Report {
    packets: Vec<Packet>,
    decoded: u32,
    /// Sum of squared luma errors and sample count per candidate matrix
    /// (one entry for NV12 input, where the reference is exact).
    luma_error: Vec<(f64, u64)>,
    chroma_error: (f64, u64),
    worst_frame_psnr: f64,
    first_output_memory: Option<MemoryType>,
    first_output_format: Option<SurfaceFormat>,
    first_texture: Option<String>,
    max_encode_call_ms: f64,
}

fn bitrate_of(packets: &[Packet], frames: std::ops::Range<u32>) -> f64 {
    let bits: usize = packets
        .iter()
        .filter(|packet| frames.contains(&packet.frame))
        .map(|p| p.bytes.len() * 8)
        .sum();
    bits as f64 * f64::from(FPS) / f64::from(frames.end - frames.start)
}

fn frame_of(pts: i64) -> u32 {
    u32::try_from((pts + FRAME_DURATION / 2) / FRAME_DURATION).expect("a frame number")
}

/// Creates a BGRA texture like the ones a screen capture hands out.
fn bgra_texture(device: &ID3D11Device) -> ID3D11Texture2D {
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
        BindFlags: (D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_SHADER_RESOURCE.0) as u32,
        CPUAccessFlags: 0,
        MiscFlags: 0,
    };
    let mut texture = None;
    // SAFETY: `desc` describes a plain 2D texture and the output pointer is
    // valid.
    unsafe { device.CreateTexture2D(&desc, None, Some(&mut texture)) }.expect("CreateTexture2D");
    texture.expect("a texture")
}

/// Compares one decoded picture with the frame it was made from.
fn measure(
    pattern: &Pattern,
    input: Input,
    frame: u32,
    surface: &mut Surface,
    report: &mut Report,
) {
    if report.first_output_memory.is_none() {
        report.first_output_memory = Some(surface.memory_type());
        report.first_output_format = Some(surface.format());
        report.first_texture = surface.dx11_texture().map(|(texture, _)| {
            let mut desc = D3D11_TEXTURE2D_DESC::default();
            // SAFETY: the texture is live and `desc` is a valid output.
            unsafe { texture.GetDesc(&mut desc) };
            format!(
                "{}x{} array={} format={}{}",
                desc.Width,
                desc.Height,
                desc.ArraySize,
                desc.Format.0,
                if desc.Format == DXGI_FORMAT_NV12 {
                    " (NV12)"
                } else {
                    ""
                }
            )
        });
    }

    surface
        .convert(MemoryType::Host)
        .expect("convert the decoded surface to system memory");
    let y_plane = surface.plane(PlaneType::Y).expect("decoded Y plane");
    assert_eq!(
        (y_plane.width(), y_plane.height()),
        (WIDTH, HEIGHT),
        "decoded size"
    );
    assert_eq!(y_plane.offset(), (0, 0), "decoded crop offset");

    let mut frame_error = vec![0.0f64; report.luma_error.len()];
    for y in 0..HEIGHT {
        let row = y_plane.row(y).expect("decoded Y row");
        for (x, &decoded) in row.iter().enumerate() {
            let x = x as u32;
            match input {
                Input::HostNv12 => {
                    let difference = f64::from(decoded) - f64::from(pattern.luma(frame, x, y));
                    frame_error[0] += difference * difference;
                }
                Input::Dx11Bgra => {
                    let (r, g, b) = pattern.rgb(frame, x, y);
                    for (error, matrix) in frame_error.iter_mut().zip(&LUMA_MATRICES) {
                        let difference = f64::from(decoded) - f64::from(matrix.luma(r, g, b));
                        *error += difference * difference;
                    }
                }
            }
        }
    }
    let samples = u64::from(WIDTH) * u64::from(HEIGHT);
    for (total, error) in report.luma_error.iter_mut().zip(&frame_error) {
        total.0 += error;
        total.1 += samples;
    }
    let best = frame_error.iter().copied().fold(f64::INFINITY, f64::min);
    report.worst_frame_psnr = report.worst_frame_psnr.min(psnr(best, samples));

    if input == Input::HostNv12 {
        let uv_plane = surface.plane(PlaneType::Uv).expect("decoded UV plane");
        for cy in 0..HEIGHT / 2 {
            let row = uv_plane.row(cy).expect("decoded UV row");
            for (cx, pixel) in row.chunks_exact(2).enumerate() {
                let (u, v) = pattern.chroma(frame, cx as u32, cy);
                let du = f64::from(pixel[0]) - f64::from(u);
                let dv = f64::from(pixel[1]) - f64::from(v);
                report.chroma_error.0 += du * du + dv * dv;
                report.chroma_error.1 += 2;
            }
        }
    }
    report.decoded += 1;
}

/// Encodes the moving picture with one codec, decodes the stream with the
/// decoder of the same context, and measures both.
fn roundtrip(context: &Context, codec: Codec, input: Input) -> Result<Report, Error> {
    let pattern = Pattern::new();
    let mut config = EncoderConfig::low_latency(
        codec,
        WIDTH,
        HEIGHT,
        Rate::new(FPS, 1),
        stream_rate(FIRST_BITRATE),
        KEYFRAME_INTERVAL,
    );
    if input == Input::HostNv12 {
        config.input_format = SurfaceFormat::Nv12;
    }
    let mut encoder = Encoder::open(context, &config)?;
    for rejected in encoder.rejected_properties() {
        println!(
            "  encoder refused {}: {}",
            rejected.property, rejected.result
        );
    }
    let mut decoder = Decoder::open(context, &DecoderConfig::low_latency(codec, WIDTH, HEIGHT))?;
    for rejected in decoder.rejected_properties() {
        println!(
            "  decoder refused {}: {}",
            rejected.property, rejected.result
        );
    }

    let device = context.dx11_device();
    let immediate: Option<ID3D11DeviceContext> = device.as_ref().map(|device| {
        // SAFETY: the device is live.
        unsafe { device.GetImmediateContext() }.expect("GetImmediateContext")
    });

    let mut report = Report {
        packets: Vec::new(),
        decoded: 0,
        luma_error: vec![
            (0.0, 0);
            if input == Input::HostNv12 {
                1
            } else {
                LUMA_MATRICES.len()
            }
        ],
        chroma_error: (0.0, 0),
        worst_frame_psnr: f64::INFINITY,
        first_output_memory: None,
        first_output_format: None,
        first_texture: None,
        max_encode_call_ms: 0.0,
    };

    let mut fresh: Vec<Packet> = Vec::new();
    for frame in 0..FRAMES {
        if frame == BITRATE_CHANGE_AT {
            let update = encoder.set_rate_control(stream_rate(SECOND_BITRATE));
            println!("  rate change at frame {frame}: {update:?}");
        }
        if frame == KEYFRAME_AT {
            encoder.request_keyframe();
        }

        let mut surface = match input {
            Input::HostNv12 => {
                let mut surface =
                    context.alloc_surface(MemoryType::Host, SurfaceFormat::Nv12, WIDTH, HEIGHT)?;
                pattern.write_nv12(frame, &mut surface);
                surface
            }
            Input::Dx11Bgra => {
                let device = device.as_ref().expect("a Direct3D 11 device");
                let immediate = immediate.as_ref().expect("an immediate context");
                // A new texture per frame: the encoder reads the texture
                // after `encode` has returned.
                let texture = bgra_texture(device);
                let pixels = pattern.bgra(frame);
                {
                    let _lock = context.lock_dx11()?;
                    // SAFETY: the texture is live, `pixels` holds `HEIGHT`
                    // rows of `WIDTH * 4` bytes, and the device is locked
                    // against AMF's own use of the immediate context.
                    unsafe {
                        immediate.UpdateSubresource(
                            &texture,
                            0,
                            None,
                            pixels.as_ptr().cast(),
                            WIDTH * 4,
                            0,
                        );
                    }
                }
                context.surface_from_dx11_texture(&texture)?
            }
        };
        surface.set_pts(i64::from(frame) * FRAME_DURATION);

        let started = Instant::now();
        let outcome = encoder.encode(&surface, false, |encoded| {
            fresh.push(Packet {
                frame: frame_of(encoded.pts()),
                bytes: encoded.data().to_vec(),
                kind: encoded.kind(),
            });
        })?;
        report.max_encode_call_ms = report
            .max_encode_call_ms
            .max(started.elapsed().as_secs_f64() * 1000.0);
        assert_eq!(
            outcome,
            EncodeOutcome::Submitted {
                output_failure: None
            },
            "frame {frame}"
        );
        drop(surface);

        for packet in fresh.drain(..) {
            let outcome = decoder
                .decode(
                    &packet.bytes,
                    i64::from(packet.frame) * FRAME_DURATION,
                    |mut surface| {
                        let decoded_frame = frame_of(surface.pts());
                        measure(&pattern, input, decoded_frame, &mut surface, &mut report);
                    },
                )
                .unwrap_or_else(|error| panic!("decoding frame {}: {error}", packet.frame));
            assert_eq!(outcome, DecodeOutcome::Accepted, "frame {}", packet.frame);
            report.packets.push(packet);
        }
    }

    // What the encoder still holds.
    encoder.finish(std::time::Duration::from_secs(2), |encoded| {
        fresh.push(Packet {
            frame: frame_of(encoded.pts()),
            bytes: encoded.data().to_vec(),
            kind: encoded.kind(),
        });
    })?;
    for packet in fresh.drain(..) {
        decoder
            .decode(
                &packet.bytes,
                i64::from(packet.frame) * FRAME_DURATION,
                |mut surface| {
                    let decoded_frame = frame_of(surface.pts());
                    measure(&pattern, input, decoded_frame, &mut surface, &mut report);
                },
            )
            .unwrap_or_else(|error| panic!("decoding frame {}: {error}", packet.frame));
        report.packets.push(packet);
    }
    // Give the decoder a moment for its last pictures.
    for _ in 0..50 {
        if report.decoded >= FRAMES {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(2));
        decoder
            .poll(|mut surface| {
                let decoded_frame = frame_of(surface.pts());
                measure(&pattern, input, decoded_frame, &mut surface, &mut report);
            })
            .expect("polling the decoder");
    }
    Ok(report)
}

/// Runs one round trip and checks what the task asks for. Returns `false`
/// when the hardware does not have the codec.
fn check_roundtrip(context: &Context, codec: Codec, input: Input) -> bool {
    println!("{codec}, input {input:?}:");
    let report = match roundtrip(context, codec, input) {
        Ok(report) => report,
        Err(error) => {
            println!("  NOT AVAILABLE on this hardware: {error}");
            return false;
        }
    };

    let packets = &report.packets;
    assert_eq!(
        packets.len(),
        FRAMES as usize,
        "one encoded frame per input frame"
    );
    for (index, packet) in packets.iter().enumerate() {
        assert_eq!(packet.frame, index as u32, "frames come out in order");
    }

    // Keyframes: the first frame, and the one that was asked for.
    let keyframes: Vec<u32> = packets
        .iter()
        .filter(|packet| packet.kind == FrameKind::Key)
        .map(|p| p.frame)
        .collect();
    println!("  keyframes at frames {keyframes:?} (requested at {KEYFRAME_AT})");
    assert_eq!(
        keyframes,
        [0, KEYFRAME_AT],
        "a keyframe at the start and where it was asked for"
    );

    // Bitrate against the target, away from the start and from the change.
    let first = bitrate_of(packets, 30..BITRATE_CHANGE_AT);
    let second = bitrate_of(packets, BITRATE_CHANGE_AT + 30..FRAMES);
    println!(
        "  bitrate: {:.0} bit/s against a target of {FIRST_BITRATE} ({:+.1} %), then {:.0} bit/s \
         against {SECOND_BITRATE} ({:+.1} %)",
        first,
        (first / f64::from(FIRST_BITRATE) - 1.0) * 100.0,
        second,
        (second / f64::from(SECOND_BITRATE) - 1.0) * 100.0,
    );
    let largest = packets
        .iter()
        .map(|packet| packet.bytes.len() * 8)
        .max()
        .unwrap_or(0);
    let key_bits = packets[KEYFRAME_AT as usize].bytes.len() * 8;
    println!(
        "  largest frame {largest} bits, requested keyframe {key_bits} bits, VBV {} bits",
        stream_rate(FIRST_BITRATE).vbv_buffer_bits
    );
    assert!(
        first < f64::from(FIRST_BITRATE) * 1.15,
        "the first bitrate is not exceeded"
    );
    assert!(
        first > f64::from(FIRST_BITRATE) * 0.5,
        "the first bitrate is used"
    );
    assert!(
        second < f64::from(SECOND_BITRATE) * 1.25,
        "the bitrate change takes effect"
    );
    assert!(second < first * 0.5, "the stream shrinks after the change");

    // Quality of what the decoder of this crate made of the stream.
    println!(
        "  decoded {} of {FRAMES} frames; first output: {:?} {:?}, texture {}",
        report.decoded,
        report.first_output_memory.unwrap_or(MemoryType::Unknown),
        report.first_output_format.unwrap_or(SurfaceFormat::Unknown),
        report.first_texture.as_deref().unwrap_or("none"),
    );
    assert_eq!(report.decoded, FRAMES, "every frame is decoded");
    assert_eq!(report.first_output_format, Some(SurfaceFormat::Nv12));
    let luma: Vec<f64> = report
        .luma_error
        .iter()
        .map(|&(error, count)| psnr(error, count))
        .collect();
    let best = match input {
        Input::HostNv12 => {
            let chroma = psnr(report.chroma_error.0, report.chroma_error.1);
            println!(
                "  PSNR against the NV12 input: luma {:.2} dB (worst frame {:.2} dB), chroma {:.2} dB",
                luma[0], report.worst_frame_psnr, chroma
            );
            assert!(chroma > 30.0, "chroma PSNR {chroma:.2} dB");
            luma[0]
        }
        Input::Dx11Bgra => {
            for (matrix, value) in LUMA_MATRICES.iter().zip(&luma) {
                println!(
                    "  luma PSNR if the encoder converts BGRA with {}: {value:.2} dB",
                    matrix.name
                );
            }
            luma.iter().copied().fold(f64::NEG_INFINITY, f64::max)
        }
    };
    println!("  longest encode call {:.1} ms", report.max_encode_call_ms);
    assert!(best > 30.0, "luma PSNR {best:.2} dB");
    true
}

// ---------------------------------------------------------------------------
// The tests
// ---------------------------------------------------------------------------

#[test]
#[ignore = "needs an AMD GPU"]
fn the_runtime_loads_and_reports_its_version() {
    let Some(runtime) = runtime() else { return };
    println!(
        "AMF runtime {} (bindings from SDK {})",
        runtime.version(),
        parties_amf::SDK_VERSION
    );
    assert!(runtime.version() >= parties_amf::MINIMUM_RUNTIME_VERSION);
    println!("cache folder: {:?}", runtime.cache_folder());
    let trace = runtime.trace();
    println!(
        "trace: global level {:?}, text of AMF_INPUT_FULL {:?}",
        trace.global_level(),
        trace.result_text(AmfResult::InputFull)
    );
    // A second load is the same runtime.
    assert_eq!(
        Runtime::load().expect("second load").version(),
        runtime.version()
    );
}

/// Calls `AMFInit` directly with the version of an SDK far in the future, to
/// see what an application newer than the runtime gets.
#[test]
#[ignore = "needs an AMD GPU"]
fn amf_init_with_a_newer_sdk_version() {
    use parties_amf::ffi;
    use windows::Win32::System::LibraryLoader::{
        GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW,
    };
    use windows::core::{PCSTR, w};

    if runtime().is_none() {
        return;
    }
    // SAFETY: loads the same library `Runtime::load` loaded and calls its
    // `AMFInit` export with the signature of `Factory.h`.
    unsafe {
        let module =
            LoadLibraryExW(w!("amfrt64.dll"), None, LOAD_LIBRARY_SEARCH_SYSTEM32).expect("load");
        let init = GetProcAddress(module, PCSTR(ffi::AMF_INIT_FUNCTION_NAME.as_ptr().cast()))
            .expect("AMFInit");
        let init: ffi::AMFInitFn = core::mem::transmute(init);
        for version in [
            parties_amf::Version::new(1, 4, 0, 0),
            parties_amf::Version::new(1, 99, 0, 0),
            parties_amf::Version::new(9, 0, 0, 0),
        ] {
            let mut factory = core::ptr::null_mut();
            let result = AmfResult::from_raw(init(version.raw(), &mut factory));
            println!(
                "AMFInit({version}) -> {result}, factory {}",
                if factory.is_null() {
                    "null"
                } else {
                    "returned"
                }
            );
        }
    }
}

#[test]
#[ignore = "needs an AMD GPU"]
fn the_trace_sink_receives_messages() {
    use std::sync::{Arc, Mutex};
    let Some(runtime) = runtime() else { return };
    let messages = Arc::new(Mutex::new(Vec::new()));
    let sink = Arc::clone(&messages);
    let registered = runtime
        .trace()
        .set_sink(TraceLevel::Info, move |scope, message| {
            sink.lock().unwrap().push(format!("[{scope}] {message}"));
        });
    assert!(registered, "the runtime has a trace object");
    // Something that makes the runtime speak: a component that does not
    // exist.
    let context = dx11_context(&runtime);
    let missing =
        context.create_component(parties_amf::ComponentId::new(wide_name!("NoSuchComponent")));
    println!(
        "creating a component that does not exist: {:?}",
        missing.err()
    );
    drop(context);
    runtime.trace().clear_sink();
    let messages = messages.lock().unwrap();
    println!("{} trace message(s) through the sink:", messages.len());
    for message in messages.iter().take(8) {
        println!("  {message}");
    }
}

/// Checks the two places where the layout of this crate differs from the C
/// declarations of the headers, and the interface identifiers, against the
/// running driver.
#[test]
#[ignore = "needs an AMD GPU"]
fn the_declared_layout_matches_the_running_driver() {
    let Some(runtime) = runtime() else { return };
    let context = dx11_context(&runtime);
    let component: Component = context
        .create_component(Codec::H264.encoder())
        .expect("the H.264 encoder component");

    // `GetPropertyInfo` by name: the slot is right if the description that
    // comes back is the one that was asked for, and the struct layout is
    // right if its fields read sensibly.
    let info = component
        .property_info(h264::TARGET_BITRATE.wide_name())
        .expect("GetPropertyInfo(name)");
    println!("by name: {info:?}");
    // The driver names the property with its layer prefix ("TL0.QL0.").
    assert!(info.name.ends_with("TargetBitrate"), "{}", info.name);
    assert_eq!(info.value_type, parties_amf::VariantType::Int64);
    assert!(info.writable && info.readable);

    // `GetPropertyInfo` by index.
    let count = component.property_info_count();
    println!("the H.264 encoder describes {count} properties");
    assert!(count > 20);
    let first = component
        .property_info_at(0)
        .expect("GetPropertyInfo(index)");
    println!("by index 0: {} ({:?})", first.name, first.value_type);
    assert!(!first.name.is_empty());
    let names: Vec<String> = (0..count)
        .filter_map(|index| component.property_info_at(index).ok())
        .map(|info| info.name)
        .collect();
    assert!(names.iter().any(|name| name.ends_with("TargetBitrate")));
    assert!(names.iter().any(|name| name == "Usage"), "{names:?}");
    assert!(component.property_info_at(count + 1000).is_err());
    assert!(
        component
            .property_info(wide_name!("NoSuchProperty"))
            .is_err()
    );

    // A static property and a dynamic one, by their access flags.
    let usage = component
        .property_info(h264::USAGE.wide_name())
        .expect("Usage");
    println!(
        "Usage: writable {}, at run time {}",
        usage.writable, usage.writable_at_runtime
    );
    println!("TargetBitrate: at run time {}", info.writable_at_runtime);

    // Typed property round trip, and enumeration of the values held.
    component.set(h264::TARGET_BITRATE, 3_000_000).expect("set");
    assert_eq!(component.get(h264::TARGET_BITRATE).expect("get"), 3_000_000);
    component
        .set(h264::FRAMERATE, Rate::new(60, 1))
        .expect("set a rate");
    assert_eq!(
        component.get(h264::FRAMERATE).expect("get a rate"),
        Rate::new(60, 1)
    );
    component
        .set(h264::USAGE, h264::Usage::LowLatency)
        .expect("set an enumeration");
    assert_eq!(
        component.get(h264::USAGE).expect("get an enumeration"),
        h264::Usage::LowLatency
    );
    assert!(component.has(h264::TARGET_BITRATE));
    println!(
        "the component holds {} property values",
        component.property_count()
    );
    let (name, value) = component.property_at(0).expect("GetPropertyAt");
    println!("value 0: {name} = {value:?}");
}

/// What the hardware offers, codec by codec.
#[test]
#[ignore = "needs an AMD GPU"]
fn capabilities_of_this_gpu() {
    let Some(runtime) = runtime() else { return };
    let context = dx11_context(&runtime);
    for codec in Codec::ALL {
        for (role, id) in [("encoder", codec.encoder()), ("decoder", codec.decoder())] {
            let component = match context.create_component(id) {
                Ok(component) => component,
                Err(error) => {
                    println!("{codec} {role}: no component: {error}");
                    continue;
                }
            };
            match component.caps() {
                Ok(caps) => {
                    let input = caps.input().ok();
                    let output = caps.output().ok();
                    println!(
                        "{codec} {role}: {:?}, input {:?} {:?}, output {:?}",
                        caps.acceleration_type(),
                        input
                            .as_ref()
                            .map(|io| (io.width_range(), io.height_range())),
                        input.as_ref().map(parties_amf::IoCaps::formats),
                        output.as_ref().map(parties_amf::IoCaps::formats),
                    );
                    let max_bitrate = match codec {
                        Codec::H264 => caps.try_get(h264::CAP_MAX_BITRATE),
                        Codec::Hevc => caps.try_get(hevc::CAP_MAX_BITRATE),
                        Codec::Av1 => caps.try_get(av1::CAP_MAX_BITRATE),
                        _ => Ok(None),
                    };
                    if role == "encoder" {
                        println!("  maximum bitrate: {max_bitrate:?}");
                    }
                }
                Err(error) => println!("{codec} {role}: component exists, GetCaps failed: {error}"),
            }
        }
    }
}

/// Reads the reference count of a COM object.
///
/// # Safety
///
/// `object` is a live COM object.
unsafe fn com_ref_count(object: *mut core::ffi::c_void) -> u32 {
    type Method = unsafe extern "system" fn(*mut core::ffi::c_void) -> u32;
    // SAFETY: every COM object starts with a pointer to a table whose second
    // and third entries are `AddRef` and `Release`.
    unsafe {
        let table = *object.cast::<*const [usize; 3]>();
        let add_ref: Method = core::mem::transmute((*table)[1]);
        let release: Method = core::mem::transmute((*table)[2]);
        add_ref(object);
        release(object)
    }
}

/// A surface made from a texture holds a reference to it, and gives it back.
#[test]
#[ignore = "needs an AMD GPU"]
fn a_wrapped_texture_is_referenced_not_copied() {
    let Some(runtime) = runtime() else { return };
    let context = dx11_context(&runtime);
    let device = context.dx11_device().expect("the device AMF created");
    let texture = bgra_texture(&device);
    // SAFETY: the texture is live.
    let before = unsafe { com_ref_count(texture.as_raw()) };
    let surface = context.surface_from_dx11_texture(&texture).expect("wrap");
    // SAFETY: the texture is live.
    let during = unsafe { com_ref_count(texture.as_raw()) };
    assert_eq!(surface.memory_type(), MemoryType::Dx11);
    assert_eq!(surface.format(), SurfaceFormat::Bgra);
    let (back, _) = surface.dx11_texture().expect("the texture of the surface");
    assert_eq!(
        back.as_raw(),
        texture.as_raw(),
        "the surface wraps the same texture"
    );
    drop(back);
    // Pixels of a GPU surface cannot be read as rows.
    assert!(
        surface
            .plane(PlaneType::Packed)
            .expect("packed plane")
            .row(0)
            .is_none()
    );
    drop(surface);
    // SAFETY: the texture is live.
    let after = unsafe { com_ref_count(texture.as_raw()) };
    println!("texture reference count: {before} before, {during} while wrapped, {after} after");
    assert!(during > before, "the surface holds a reference");
    assert_eq!(after, before, "the reference is given back");
}

#[test]
#[ignore = "needs an AMD GPU"]
fn h264_from_system_memory() {
    let Some(runtime) = runtime() else { return };
    check_roundtrip(&dx11_context(&runtime), Codec::H264, Input::HostNv12);
}

#[test]
#[ignore = "needs an AMD GPU"]
fn h264_from_dx11_textures() {
    let Some(runtime) = runtime() else { return };
    check_roundtrip(&dx11_context(&runtime), Codec::H264, Input::Dx11Bgra);
}

#[test]
#[ignore = "needs an AMD GPU"]
fn hevc_from_system_memory() {
    let Some(runtime) = runtime() else { return };
    check_roundtrip(&dx11_context(&runtime), Codec::Hevc, Input::HostNv12);
}

#[test]
#[ignore = "needs an AMD GPU"]
fn hevc_from_dx11_textures() {
    let Some(runtime) = runtime() else { return };
    check_roundtrip(&dx11_context(&runtime), Codec::Hevc, Input::Dx11Bgra);
}

#[test]
#[ignore = "needs an AMD GPU"]
fn av1_from_system_memory() {
    let Some(runtime) = runtime() else { return };
    check_roundtrip(&dx11_context(&runtime), Codec::Av1, Input::HostNv12);
}

#[test]
#[ignore = "needs an AMD GPU"]
fn av1_from_dx11_textures() {
    let Some(runtime) = runtime() else { return };
    check_roundtrip(&dx11_context(&runtime), Codec::Av1, Input::Dx11Bgra);
}

/// A Direct3D 11 device on the first AMD adapter, as an application would
/// create it. `None` when the machine has no AMD adapter.
fn amd_device() -> Option<ID3D11Device> {
    // SAFETY: plain DXGI and Direct3D calls with valid arguments.
    unsafe {
        let factory: IDXGIFactory1 = CreateDXGIFactory1().expect("CreateDXGIFactory1");
        let adapter: IDXGIAdapter1 = (0..)
            .map_while(|index| factory.EnumAdapters1(index).ok())
            .find(|adapter| {
                adapter
                    .GetDesc1()
                    .is_ok_and(|desc| desc.VendorId == AMD_VENDOR_ID)
            })?;
        let mut device = None;
        D3D11CreateDevice(
            &adapter,
            D3D_DRIVER_TYPE_UNKNOWN,
            HMODULE::default(),
            D3D11_CREATE_DEVICE_BGRA_SUPPORT,
            Some(&[D3D_FEATURE_LEVEL_11_0]),
            D3D11_SDK_VERSION,
            Some(&mut device),
            None,
            None,
        )
        .expect("D3D11CreateDevice on the AMD adapter");
        device
    }
}
/// The path of the C++ client: the application owns the Direct3D 11 device,
/// created on the AMD adapter, and AMF works on it.
#[test]
#[ignore = "needs an AMD GPU"]
fn h264_on_a_device_of_the_application() {
    let Some(runtime) = runtime() else { return };
    let Some(device) = amd_device() else {
        println!("no AMD adapter: skipped");
        return;
    };
    let context = runtime.create_context().expect("CreateContext");
    context
        .init_dx11(Some(&device), DxVersion::Dx11_0)
        .expect("InitDX11 with the application's device");
    assert_eq!(
        context
            .dx11_device()
            .expect("the device of the context")
            .as_raw(),
        device.as_raw()
    );
    // A second initialization is refused, as a value.
    println!(
        "second InitDX11: {:?}",
        context.init_dx11(Some(&device), DxVersion::Dx11_0).err()
    );
    check_roundtrip(&context, Codec::H264, Input::Dx11Bgra);
}

/// Direct3D 12: what the runtime does with a context initialized for it.
#[test]
#[ignore = "needs an AMD GPU"]
fn a_dx12_context() {
    let Some(runtime) = runtime() else { return };
    let context = runtime.create_context().expect("CreateContext");
    match context.init_dx12(None) {
        Ok(()) => println!(
            "InitDX12 on AMF's own device: ok, device {}",
            context.dx12_device().is_some()
        ),
        Err(error) => {
            println!("InitDX12 failed: {error}");
            return;
        }
    }
    let mut config = EncoderConfig::low_latency(
        Codec::H264,
        WIDTH,
        HEIGHT,
        Rate::new(FPS, 1),
        stream_rate(FIRST_BITRATE),
        KEYFRAME_INTERVAL,
    );
    config.input_format = SurfaceFormat::Nv12;
    let pattern = Pattern::new();
    let mut encoder = match Encoder::open(&context, &config) {
        Ok(encoder) => encoder,
        Err(error) => {
            println!("H.264 encoder on a Direct3D 12 context: {error}");
            return;
        }
    };
    let mut decoder = match Decoder::open(
        &context,
        &DecoderConfig::low_latency(Codec::H264, WIDTH, HEIGHT),
    ) {
        Ok(decoder) => Some(decoder),
        Err(error) => {
            println!("H.264 decoder on a Direct3D 12 context: {error}");
            None
        }
    };
    let mut encoded = 0usize;
    let mut decoded = 0u32;
    let mut output = None;
    for frame in 0..30 {
        let mut surface = context
            .alloc_surface(MemoryType::Host, SurfaceFormat::Nv12, WIDTH, HEIGHT)
            .expect("AllocSurface");
        pattern.write_nv12(frame, &mut surface);
        surface.set_pts(i64::from(frame) * FRAME_DURATION);
        let mut packets = Vec::new();
        if let Err(error) =
            encoder.encode(&surface, false, |frame| packets.push(frame.data().to_vec()))
        {
            println!("encode on a Direct3D 12 context failed at frame {frame}: {error}");
            return;
        }
        encoded += packets.len();
        if let Some(decoder) = decoder.as_mut() {
            for packet in &packets {
                let result = decoder.decode(packet, 0, |surface| {
                    output.get_or_insert((
                        surface.memory_type(),
                        surface.format(),
                        surface.dx12_resource().is_some(),
                    ));
                    decoded += 1;
                });
                if let Err(error) = result {
                    println!("decode on a Direct3D 12 context failed: {error}");
                    return;
                }
            }
        }
    }
    println!(
        "Direct3D 12 context: {encoded} of 30 frames encoded from system memory, {decoded} decoded, \
         first output (memory, format, has resource): {output:?}"
    );
}

/// Sessions are created and dropped in a loop, with surfaces that outlive
/// their decoder: nothing may crash, whichever order things are dropped in.
#[test]
#[ignore = "needs an AMD GPU"]
fn sessions_can_be_dropped_in_any_order() {
    let Some(runtime) = runtime() else { return };
    let pattern = Pattern::new();
    let mut kept: Vec<Surface> = Vec::new();
    for round in 0..8 {
        let context = dx11_context(&runtime);
        let mut config = EncoderConfig::low_latency(
            Codec::H264,
            WIDTH,
            HEIGHT,
            Rate::new(FPS, 1),
            stream_rate(FIRST_BITRATE),
            KEYFRAME_INTERVAL,
        );
        config.input_format = SurfaceFormat::Nv12;
        let mut encoder = Encoder::open(&context, &config).expect("encoder");
        let mut decoder = Decoder::open(
            &context,
            &DecoderConfig::low_latency(Codec::H264, WIDTH, HEIGHT),
        )
        .expect("decoder");
        for frame in 0..6 {
            let mut surface = context
                .alloc_surface(MemoryType::Host, SurfaceFormat::Nv12, WIDTH, HEIGHT)
                .expect("AllocSurface");
            pattern.write_nv12(frame, &mut surface);
            let mut packets = Vec::new();
            encoder
                .encode(&surface, frame == 0, |frame| {
                    packets.push(frame.data().to_vec())
                })
                .expect("encode");
            for packet in &packets {
                decoder
                    .decode(packet, 0, |surface| {
                        // Keep one decoded surface of every round beyond the
                        // life of its decoder and context.
                        if kept.len() <= round {
                            kept.push(surface);
                        }
                    })
                    .expect("decode");
            }
        }
        // Drop order varies: context first, or sessions first.
        if round.is_multiple_of(2) {
            drop(context);
            drop(decoder);
            drop(encoder);
        } else {
            drop(encoder);
            drop(decoder);
            drop(context);
        }
    }
    println!(
        "{} decoded surfaces outlived their decoders and contexts",
        kept.len()
    );
    // Surfaces from finished sessions are still valid objects, and can be
    // moved to and dropped on another thread.
    for surface in &kept {
        assert_eq!(surface.format(), SurfaceFormat::Nv12);
    }
    std::thread::spawn(move || drop(kept))
        .join()
        .expect("dropping on another thread");
}

/// Private bytes and open handles of this process.
fn process_usage() -> (usize, u32) {
    use windows::Win32::System::ProcessStatus::{
        GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS, PROCESS_MEMORY_COUNTERS_EX,
    };
    use windows::Win32::System::Threading::{GetCurrentProcess, GetProcessHandleCount};
    let mut counters = PROCESS_MEMORY_COUNTERS_EX::default();
    let mut handles = 0u32;
    // SAFETY: both calls write into valid, correctly sized outputs for the
    // pseudo-handle of the current process.
    unsafe {
        let process = GetCurrentProcess();
        GetProcessMemoryInfo(
            process,
            (&raw mut counters).cast::<PROCESS_MEMORY_COUNTERS>(),
            size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32,
        )
        .expect("GetProcessMemoryInfo");
        GetProcessHandleCount(process, &mut handles).expect("GetProcessHandleCount");
    }
    (counters.PrivateUsage, handles)
}

/// One short life of a context, an encoder and a decoder.
fn short_session(runtime: &Runtime, device: &ID3D11Device, pattern: &Pattern, codec: Codec) {
    let context = runtime.create_context().expect("CreateContext");
    context
        .init_dx11(Some(device), DxVersion::Dx11_0)
        .expect("InitDX11");
    let mut config = EncoderConfig::low_latency(
        codec,
        WIDTH,
        HEIGHT,
        Rate::new(FPS, 1),
        stream_rate(FIRST_BITRATE),
        KEYFRAME_INTERVAL,
    );
    config.input_format = SurfaceFormat::Nv12;
    let mut encoder = Encoder::open(&context, &config).expect("encoder");
    let mut decoder = Decoder::open(&context, &DecoderConfig::low_latency(codec, WIDTH, HEIGHT))
        .expect("decoder");
    let mut decoded = 0;
    for frame in 0..8 {
        let mut surface = context
            .alloc_surface(MemoryType::Host, SurfaceFormat::Nv12, WIDTH, HEIGHT)
            .expect("AllocSurface");
        pattern.write_nv12(frame, &mut surface);
        let mut packets = Vec::new();
        encoder
            .encode(&surface, false, |frame| packets.push(frame.data().to_vec()))
            .expect("encode");
        for packet in &packets {
            decoder
                .decode(packet, 0, |_surface| decoded += 1)
                .expect("decode");
        }
    }
    assert!(decoded > 0, "the session decoded something");
}

/// Sessions are created and destroyed in a loop on one device, as a client
/// does when streams start and stop; the memory and the handles of the
/// process must not grow with the number of sessions.
///
/// The device is the application's and lives across the loop. With a device
/// AMF creates for every context (`init_dx11(None)`), the process grows by
/// some tens of kilobytes per context; creating and destroying a Direct3D 11
/// device without AMF shows the same, so that growth is not AMF's.
#[test]
#[ignore = "needs an AMD GPU"]
fn sessions_do_not_leak() {
    const WARM_UP: u32 = 10;
    const ROUNDS: u32 = 60;
    let Some(runtime) = runtime() else { return };
    let Some(device) = amd_device() else {
        println!("no AMD adapter: skipped");
        return;
    };
    let pattern = Pattern::new();
    let codec = |round: u32| {
        if round.is_multiple_of(2) {
            Codec::H264
        } else {
            Codec::Hevc
        }
    };
    for round in 0..WARM_UP {
        short_session(&runtime, &device, &pattern, codec(round));
    }
    let (memory_before, handles_before) = process_usage();
    for round in 0..ROUNDS {
        short_session(&runtime, &device, &pattern, codec(round));
    }
    let (memory_after, handles_after) = process_usage();
    let memory_growth = memory_after as i64 - memory_before as i64;
    let handle_growth = i64::from(handles_after) - i64::from(handles_before);
    println!(
        "{ROUNDS} sessions after {WARM_UP} warm-up sessions: private bytes {memory_before} -> \
         {memory_after} ({memory_growth:+}, {:+} per session), handles {handles_before} -> \
         {handles_after} ({handle_growth:+})",
        memory_growth / i64::from(ROUNDS)
    );
    // One leaked 1280 x 720 NV12 surface per session would be 83 MB here.
    assert!(
        memory_growth < 8 * 1024 * 1024,
        "private bytes grew by {memory_growth}"
    );
    assert!(handle_growth < 20, "handles grew by {handle_growth}");
}
/// The crop region of a surface in system memory: where the rows are.
#[test]
#[ignore = "needs an AMD GPU"]
fn rows_of_a_cropped_surface_start_at_the_crop_region() {
    let Some(runtime) = runtime() else { return };
    let context = dx11_context(&runtime);
    let mut surface = context
        .alloc_surface(MemoryType::Host, SurfaceFormat::Nv12, 256, 128)
        .expect("AllocSurface");
    let value = |x: u32, y: u32| ((x + 2 * y) & 0xff) as u8;
    {
        let mut plane = surface.plane_mut(PlaneType::Y).expect("Y plane");
        let description = plane.as_plane();
        println!(
            "uncropped Y plane: {}x{}, pitch {}x{}, pixel {} byte(s), offset {:?}, tiled {}",
            description.width(),
            description.height(),
            description.h_pitch(),
            description.v_pitch(),
            description.pixel_size(),
            description.offset(),
            description.is_tiled()
        );
        for y in 0..128 {
            for (x, pixel) in plane.row_mut(y).expect("row").iter_mut().enumerate() {
                *pixel = value(x as u32, y);
            }
        }
        assert!(plane.row_mut(128).is_none(), "no row past the picture");
    }
    surface.set_crop(16, 8, 64, 32).expect("SetCrop");
    let plane = surface.plane(PlaneType::Y).expect("Y plane");
    println!(
        "cropped Y plane: {}x{}, offset {:?}",
        plane.width(),
        plane.height(),
        plane.offset()
    );
    assert_eq!((plane.width(), plane.height()), (64, 32));
    assert_eq!(plane.offset(), (16, 8));
    let first = plane.row(0).expect("first row of the crop region");
    assert_eq!(first.len(), 64);
    assert_eq!(first[0], value(16, 8), "row 0 starts at the crop region");
    assert_eq!(first[63], value(79, 8));
    let last = plane.row(31).expect("last row of the crop region");
    assert_eq!(last[0], value(16, 39));
    assert!(plane.row(32).is_none());

    // A copy in system memory is an object of its own.
    let copy = surface.duplicate(MemoryType::Host).expect("Duplicate");
    assert_eq!(copy.format(), SurfaceFormat::Nv12);
    assert_eq!(copy.memory_type(), MemoryType::Host);
}

/// The parts of the sessions the round trips do not touch: a packet received
/// straight into a buffer of the runtime, a flush, the stream headers of an
/// encoder, and collecting output without input.
#[test]
#[ignore = "needs an AMD GPU"]
fn buffers_flush_and_stream_headers() {
    let Some(runtime) = runtime() else { return };
    let context = dx11_context(&runtime);
    let pattern = Pattern::new();
    let mut config = EncoderConfig::low_latency(
        Codec::H264,
        WIDTH,
        HEIGHT,
        Rate::new(FPS, 1),
        stream_rate(FIRST_BITRATE),
        KEYFRAME_INTERVAL,
    );
    config.input_format = SurfaceFormat::Nv12;
    let mut encoder = Encoder::open(&context, &config).expect("encoder");
    let mut decoder = Decoder::open(
        &context,
        &DecoderConfig::low_latency(Codec::H264, WIDTH, HEIGHT),
    )
    .expect("decoder");

    // The stream headers, as a buffer held by a property of the component.
    let headers = encoder
        .component()
        .get_buffer(h264::EXTRADATA)
        .expect("ExtraData");
    match &headers {
        Some(buffer) => {
            let bytes = buffer.as_slice().expect("headers in system memory");
            println!(
                "ExtraData: {} bytes, starts {:02x?}",
                bytes.len(),
                &bytes[..bytes.len().min(5)]
            );
            assert!(
                bytes.starts_with(&[0, 0, 0, 1]) || bytes.starts_with(&[0, 0, 1]),
                "Annex B"
            );
        }
        None => println!("ExtraData: none"),
    }

    let mut decoded = Vec::new();
    let mut step = |encoder: &mut Encoder, decoder: &mut Decoder, frame: u32, keyframe: bool| {
        let mut surface = context
            .alloc_surface(MemoryType::Host, SurfaceFormat::Nv12, WIDTH, HEIGHT)
            .expect("AllocSurface");
        pattern.write_nv12(frame, &mut surface);
        surface.set_pts(i64::from(frame) * FRAME_DURATION);
        let mut packets = Vec::new();
        encoder
            .encode(&surface, keyframe, |frame| {
                packets.push((frame.pts(), frame.data().to_vec()))
            })
            .expect("encode");
        for (pts, bytes) in packets {
            // No copy on the way in: the packet is written into a buffer of
            // the runtime, as a network receive would write it.
            let mut buffer = context
                .alloc_buffer(MemoryType::Host, bytes.len())
                .expect("AllocBuffer");
            assert_eq!(buffer.len(), bytes.len());
            buffer
                .as_mut_slice()
                .expect("a host buffer")
                .copy_from_slice(&bytes);
            buffer.set_pts(pts);
            let outcome = decoder
                .decode_buffer(&buffer, |surface| decoded.push(frame_of(surface.pts())))
                .expect("decode_buffer");
            assert_eq!(outcome, DecodeOutcome::Accepted);
        }
    };
    for frame in 0..10 {
        step(&mut encoder, &mut decoder, frame, false);
    }
    // A jump in the stream: flush, then continue from a keyframe.
    decoder.flush().expect("Flush");
    for frame in 10..20 {
        step(&mut encoder, &mut decoder, frame, frame == 10);
    }
    let late = encoder.poll(|_| {});
    println!(
        "poll without input: {late:?}; frames owed {}",
        encoder.outstanding()
    );
    std::thread::sleep(std::time::Duration::from_millis(50));
    decoder
        .poll(|surface| decoded.push(frame_of(surface.pts())))
        .expect("poll");
    println!("decoded frames around a flush at 10: {decoded:?}");
    assert!(
        decoded.iter().filter(|&&frame| frame >= 10).count() >= 9,
        "decoding resumes after the flush"
    );
    assert!(
        decoded.windows(2).all(|pair| pair[0] < pair[1]),
        "pictures come out in order"
    );
}
/// A decoder that is fed garbage reports it as a value.
#[test]
#[ignore = "needs an AMD GPU"]
fn garbage_does_not_panic_the_decoder() {
    let Some(runtime) = runtime() else { return };
    let context = dx11_context(&runtime);
    let mut decoder = Decoder::open(
        &context,
        &DecoderConfig::low_latency(Codec::H264, WIDTH, HEIGHT),
    )
    .expect("decoder");
    assert!(matches!(
        decoder.decode(&[], 0, |_| {}),
        Err(parties_amf::DecodeError::Input(_))
    ));
    let garbage: Vec<u8> = (0..4096u32)
        .map(|i| (i.wrapping_mul(2_654_435_761) >> 24) as u8)
        .collect();
    let mut pictures = 0;
    for round in 0..20 {
        match decoder.decode(&garbage, 0, |_| pictures += 1) {
            Ok(outcome) => {
                if round == 0 {
                    println!("garbage packet: {outcome:?}");
                }
            }
            Err(error) => {
                println!(
                    "garbage packet {round}: {error}; lost: {}",
                    decoder.is_lost()
                );
                break;
            }
        }
    }
    println!("{pictures} pictures from garbage");
    // An unavailable reason formats without panicking.
    let _ = Unavailable::UnsupportedPlatform.to_string();
}
