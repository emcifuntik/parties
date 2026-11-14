//! The paths that share surfaces with Direct3D: textures as encoder input,
//! Direct3D 12 textures as decoder output, and the leak loop over all of
//! it.
//!
//! Run with `cargo test -p parties-nvcodec --test d3d -- --ignored
//! --nocapture --test-threads 1` on a machine with an NVIDIA GPU.

#![cfg(windows)]

mod common;

use std::time::{Duration, Instant};

use common::gpu::{self, Pixels, Readback};
use common::{
    MovingPicture, Quality, bgra_to_yuv_601, bgra_to_yuv_709, encode_stream, psnr, squared_error,
    yuv_to_rgb_601,
};
use parties_nvcodec::Codec;
use parties_nvcodec::cuda::Cuda;
use parties_nvcodec::nvdec::{
    Cuvid, D3d12Decoder, D3d12Frame, D3d12Options, D3d12Planes, HostDecoder, OutputPath,
};
use parties_nvcodec::nvenc::{
    BufferFormat, ConstantBitrate, EncoderConfig, FrameRate, Input, Nvenc, Picture,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;

fn config(codec: Codec, width: u32, height: u32, bitrate: u32) -> EncoderConfig {
    let frame_rate = FrameRate::fps(60);
    EncoderConfig::low_latency(
        codec,
        width,
        height,
        frame_rate,
        ConstantBitrate::with_buffer_of_frames(bitrate, frame_rate, 2, 50_000),
        60 * 120,
    )
}

/// A smooth moving picture in BGRA.
fn draw_bgra(pixels: &mut [u8], width: usize, height: usize, frame: usize) {
    let wave = |position: usize, period: usize| {
        let phase = position % period;
        let half = period / 2;
        ((if phase < half { phase } else { period - phase }) * 200 / half + 28) as u8
    };
    for y in 0..height {
        let green = wave(y + frame * 2, 240);
        let row = &mut pixels[y * width * 4..][..width * 4];
        for (x, pixel) in row.chunks_exact_mut(4).enumerate() {
            pixel[0] = wave(x + y + frame * 3, 400);
            pixel[1] = green;
            pixel[2] = wave(x + frame * 5, 320);
            pixel[3] = 255;
        }
    }
}

/// The NV12 picture a conversion of `pixels` gives: every luma sample
/// converted, chroma averaged over each 2 x 2 block.
fn bgra_to_nv12(
    pixels: &[u8],
    width: usize,
    height: usize,
    convert: fn(u8, u8, u8) -> (u8, u8, u8),
) -> (Vec<u8>, Vec<u8>) {
    let mut luma = vec![0u8; width * height];
    let mut chroma = vec![0u8; width * height / 2];
    let mut u_sum = vec![0u32; width / 2];
    let mut v_sum = vec![0u32; width / 2];
    for y in 0..height {
        if y % 2 == 0 {
            u_sum.fill(0);
            v_sum.fill(0);
        }
        for x in 0..width {
            let pixel = &pixels[(y * width + x) * 4..][..4];
            let (y_value, u, v) = convert(pixel[0], pixel[1], pixel[2]);
            luma[y * width + x] = y_value;
            u_sum[x / 2] += u32::from(u);
            v_sum[x / 2] += u32::from(v);
        }
        if y % 2 == 1 {
            let row = &mut chroma[(y / 2) * width..][..width];
            for x in 0..width / 2 {
                row[x * 2] = ((u_sum[x] + 2) / 4) as u8;
                row[x * 2 + 1] = ((v_sum[x] + 2) / 4) as u8;
            }
        }
    }
    (luma, chroma)
}

#[test]
#[ignore = "needs an NVIDIA GPU"]
fn encodes_from_a_direct3d_11_texture_without_a_copy() {
    const WIDTH: u32 = 1280;
    const HEIGHT: u32 = 720;
    const FRAMES: usize = 60;
    let (w, h) = (WIDTH as usize, HEIGHT as usize);

    let (device, device_context) = gpu::d3d11_device();
    let texture = gpu::d3d11_texture(&device, WIDTH, HEIGHT, DXGI_FORMAT_B8G8R8A8_UNORM);
    let nvenc = Nvenc::load().expect("NVENC");
    let cuda = Cuda::load().expect("the CUDA driver");
    let context = cuda
        .create_context(&cuda.device(0).expect("a device"))
        .expect("a context");
    let cuvid = Cuvid::load(&cuda).expect("cuvid");

    for codec in Codec::ALL {
        let mut encoder = nvenc
            .open_session_d3d11(&device)
            .expect("a session")
            .into_encoder(&config(codec, WIDTH, HEIGHT, 6_000_000))
            .expect("an encoder");
        // Registered once, encoded from many times.
        let registered = encoder
            .register_d3d11_texture(&texture, BufferFormat::Argb)
            .expect("a registration");
        let mut output = encoder
            .create_bitstream_buffer()
            .expect("a bitstream buffer");
        let mut decoder = HostDecoder::new(&cuvid, &context, codec).expect("a decoder");

        let mut pixels = vec![0u8; w * h * 4];
        let mut bt601 = Quality::default();
        let mut bt709 = Quality::default();
        let mut bytes = 0u64;
        for frame in 0..FRAMES {
            draw_bgra(&mut pixels, w, h, frame);
            // SAFETY: `pixels` holds `HEIGHT` rows of `WIDTH * 4` bytes,
            // which is the whole texture.
            unsafe {
                device_context.UpdateSubresource(
                    &texture,
                    0,
                    None,
                    pixels.as_ptr().cast(),
                    WIDTH * 4,
                    0,
                );
            }
            let bitstream = encoder
                .encode(
                    Input::Resource(&registered),
                    &mut output,
                    &Picture {
                        timestamp: frame as u64,
                        force_keyframe: frame == 30,
                    },
                )
                .expect("a frame");
            assert_eq!(
                bitstream.is_keyframe(),
                frame == 0 || frame == 30,
                "{codec} frame {frame}"
            );
            bytes += bitstream.len() as u64;
            let access_unit = bitstream.to_vec();
            drop(bitstream);

            let mut delivered = 0;
            decoder
                .decode(&access_unit, frame as i64, |decoded| {
                    delivered += 1;
                    for (quality, convert) in [
                        (
                            &mut bt601,
                            bgra_to_yuv_601 as fn(u8, u8, u8) -> (u8, u8, u8),
                        ),
                        (&mut bt709, bgra_to_yuv_709),
                    ] {
                        let (luma, chroma) = bgra_to_nv12(&pixels, w, h, convert);
                        quality.add(
                            squared_error(decoded.luma, w, &luma, w, w, h),
                            (w * h) as u64,
                            squared_error(
                                decoded.chroma,
                                decoded.chroma_stride,
                                &chroma,
                                w,
                                w,
                                h / 2,
                            ),
                            (w * h / 2) as u64,
                        );
                    }
                })
                .expect("decodes");
            assert_eq!(delivered, 1, "{codec} frame {frame}");
        }
        println!(
            "{codec} from a BGRA texture, {WIDTH}x{HEIGHT}: against BT.601 PSNR Y {:.2} dB, UV \
             {:.2} dB; against BT.709 PSNR Y {:.2} dB, UV {:.2} dB; {:.0} kbit/s of 6000",
            bt601.luma(),
            bt601.chroma(),
            bt709.luma(),
            bt709.chroma(),
            common::bitrate(bytes, FRAMES as u64, 60) / 1000.0,
        );
        // The picture that comes out is the texture that went in, under
        // one of the two matrices.
        assert!(bt601.luma().max(bt709.luma()) > 32.0, "{codec}");
        assert!(bt601.chroma().max(bt709.chroma()) > 32.0, "{codec}");

        // A system-memory picture goes into the same session too.
        let mut input = encoder
            .create_input_buffer(BufferFormat::Argb)
            .expect("an input buffer");
        {
            let mut lock = input.lock().expect("a lock");
            let pitch = lock.pitch();
            assert!(pitch >= w * 4);
            let data = lock.data();
            assert_eq!(data.len(), pitch * h);
            for y in 0..h {
                data[y * pitch..][..w * 4].copy_from_slice(&pixels[y * w * 4..][..w * 4]);
            }
        }
        let bitstream = encoder
            .encode(
                Input::Buffer(&input),
                &mut output,
                &Picture {
                    timestamp: 999,
                    force_keyframe: false,
                },
            )
            .expect("a frame from system memory");
        assert!(!bitstream.is_empty());
    }
}

/// The part of a texture that is the visible picture, compared with a
/// reference plane.
fn plane_error(
    pixels: &Pixels,
    crop_x: usize,
    crop_y: usize,
    reference: &[u8],
    reference_stride: usize,
    row_bytes: usize,
    rows: usize,
) -> u64 {
    let start = crop_y * pixels.row_bytes + crop_x;
    squared_error(
        &pixels.bytes[start..],
        pixels.row_bytes,
        reference,
        reference_stride,
        row_bytes,
        rows,
    )
}

struct Reference {
    luma: Vec<u8>,
    chroma: Vec<u8>,
}

/// Decodes `stream` to system memory: what the textures must hold.
fn host_reference(cuvid: &Cuvid, cuda: &Cuda, codec: Codec, stream: &[Vec<u8>]) -> Vec<Reference> {
    let context = cuda
        .create_context(&cuda.device(0).expect("a device"))
        .expect("a context");
    let mut decoder = HostDecoder::new(cuvid, &context, codec).expect("a decoder");
    let mut frames = Vec::new();
    for (index, access_unit) in stream.iter().enumerate() {
        decoder
            .decode(access_unit, index as i64, |frame| {
                frames.push(Reference {
                    luma: frame.luma.to_vec(),
                    chroma: frame.chroma.to_vec(),
                });
            })
            .expect("decodes");
    }
    frames
}

fn decode_to_textures(options: D3d12Options, expected_path: OutputPath) {
    const WIDTH: u32 = 1920;
    const HEIGHT: u32 = 1080;
    const FRAMES: usize = 24;
    let (w, h) = (WIDTH as usize, HEIGHT as usize);

    let device = gpu::d3d12_device();
    let readback = Readback::new(&device);
    let cuda = Cuda::load().expect("the CUDA driver");
    let nvenc = Nvenc::load().expect("NVENC");
    let cuvid = Cuvid::load(&cuda).expect("cuvid");
    let encode_context = cuda
        .create_context(&cuda.device(0).expect("a device"))
        .expect("a context");

    for codec in Codec::ALL {
        let stream = encode_stream(
            &nvenc,
            &encode_context,
            codec,
            WIDTH,
            HEIGHT,
            FRAMES,
            8_000_000,
        )
        .expect("a stream");
        let reference = host_reference(&cuvid, &cuda, codec, &stream);
        assert_eq!(reference.len(), FRAMES);

        let mut decoder = D3d12Decoder::new(&cuvid, &device, codec, options).expect("a decoder");
        let mut luma_error = 0u64;
        let mut chroma_error = 0u64;
        let mut worst_channel = 0u8;
        let mut texture_size = (0, 0);
        let mut input = MovingPicture::new(w, h);
        let mut against_input = Quality::default();
        let mut decode_time = Duration::ZERO;
        for (index, access_unit) in stream.iter().enumerate() {
            let mut frames: Vec<D3d12Frame> = Vec::new();
            let started = Instant::now();
            decoder
                .decode(access_unit, index as i64, |frame| frames.push(frame))
                .expect("decodes");
            decode_time += started.elapsed();
            assert_eq!(frames.len(), 1, "{codec} frame {index}");
            let frame = frames.pop().expect("a frame");
            assert_eq!((frame.width, frame.height), (WIDTH, HEIGHT));
            assert_eq!(frame.timestamp, index as i64);
            assert_eq!(frame.fence_value, index as u64 + 1);
            texture_size = (frame.texture_width, frame.texture_height);
            let (crop_x, crop_y) = (frame.crop_x as usize, frame.crop_y as usize);
            let expected = &reference[index];
            match frame.planes() {
                D3d12Planes::Nv12 { luma, chroma } => {
                    let luma = readback.read(luma, frame.fence(), frame.fence_value);
                    let chroma = readback.read(chroma, frame.fence(), frame.fence_value);
                    assert_eq!(luma.width, frame.texture_width as usize);
                    assert_eq!(luma.height, frame.texture_height as usize);
                    assert_eq!(
                        chroma.row_bytes,
                        frame.texture_width.div_ceil(2) as usize * 2
                    );
                    luma_error += plane_error(&luma, crop_x, crop_y, &expected.luma, w, w, h);
                    chroma_error += plane_error(
                        &chroma,
                        crop_x & !1,
                        crop_y / 2,
                        &expected.chroma,
                        w,
                        w,
                        h / 2,
                    );
                    input.draw(index);
                    against_input.add(
                        plane_error(&luma, crop_x, crop_y, &input.luma, w, w, h),
                        (w * h) as u64,
                        plane_error(&chroma, crop_x & !1, crop_y / 2, &input.chroma, w, w, h / 2),
                        (w * h / 2) as u64,
                    );
                }
                D3d12Planes::Rgba(texture) => {
                    let rgba = readback.read(texture, frame.fence(), frame.fence_value);
                    assert_eq!((rgba.width, rgba.height), (w, h));
                    for y in 0..h {
                        let row = &rgba.bytes[y * rgba.row_bytes..][..w * 4];
                        let luma = &expected.luma[y * w..][..w];
                        let chroma = &expected.chroma[(y / 2) * w..][..w];
                        for x in 0..w {
                            let (r, g, b) =
                                yuv_to_rgb_601(luma[x], chroma[x & !1], chroma[(x & !1) + 1]);
                            let pixel = &row[x * 4..][..4];
                            let difference = pixel[0]
                                .abs_diff(r)
                                .max(pixel[1].abs_diff(g))
                                .max(pixel[2].abs_diff(b))
                                .max(pixel[3].abs_diff(255));
                            worst_channel = worst_channel.max(difference);
                        }
                    }
                }
            }
        }
        let path = decoder.output_path().expect("a path");
        let stats = decoder.stats();
        let detail = match path {
            OutputPath::OpaqueNv12 => format!(
                "against the system-memory decode PSNR Y {:.2} dB, UV {:.2} dB; against the \
                 input PSNR Y {:.2} dB, UV {:.2} dB",
                psnr(luma_error, (w * h * FRAMES) as u64),
                psnr(chroma_error, (w * h / 2 * FRAMES) as u64),
                against_input.luma(),
                against_input.chroma(),
            ),
            OutputPath::Rgba => format!(
                "largest difference of a channel from the BT.601 conversion of the \
                 system-memory decode: {worst_channel}"
            ),
        };
        println!(
            "{codec} {WIDTH}x{HEIGHT} into Direct3D 12, path {path:?}, textures {}x{}: {detail}; \
             {} frames, {} skipped, decoder created {}; {:.2} ms per frame; opaque refusal: {:?}",
            texture_size.0,
            texture_size.1,
            stats.frames,
            stats.frames_skipped,
            stats.decoder_creations,
            decode_time.as_secs_f64() * 1000.0 / FRAMES as f64,
            decoder.opaque_refusal().map(ToString::to_string),
        );
        assert_eq!(path, expected_path, "{codec}");
        assert_eq!(stats.frames, FRAMES as u64, "{codec}");
        assert_eq!(
            stats.host_copies, 0,
            "{codec}: a frame went through host memory"
        );
        assert_eq!(
            stats.gpu_copies, FRAMES as u64,
            "{codec}: one copy on the GPU for every frame"
        );
        assert_eq!(stats.decoder_creations, 1, "{codec}");
        match path {
            // The same decoder output, copied on the GPU: identical.
            OutputPath::OpaqueNv12 => {
                assert_eq!((luma_error, chroma_error), (0, 0), "{codec}")
            }
            OutputPath::Rgba => assert!(worst_channel <= 1, "{codec}: {worst_channel}"),
        }
    }
}

#[test]
#[ignore = "needs an NVIDIA GPU"]
fn decodes_into_direct3d_12_textures_through_the_opaque_path() {
    decode_to_textures(D3d12Options::default(), OutputPath::OpaqueNv12);
}

#[test]
#[ignore = "needs an NVIDIA GPU"]
fn decodes_into_direct3d_12_textures_through_the_conversion_path() {
    let options = D3d12Options {
        allow_opaque: false,
        ..D3d12Options::default()
    };
    decode_to_textures(options, OutputPath::Rgba);
}

fn held_frames(options: D3d12Options) {
    const FRAMES: usize = 40;
    let device = gpu::d3d12_device();
    let readback = Readback::new(&device);
    let cuda = Cuda::load().expect("the CUDA driver");
    let nvenc = Nvenc::load().expect("NVENC");
    let cuvid = Cuvid::load(&cuda).expect("cuvid");
    let stream = {
        let context = cuda
            .create_context(&cuda.device(0).expect("a device"))
            .expect("a context");
        encode_stream(&nvenc, &context, Codec::H264, 1280, 720, FRAMES, 4_000_000)
            .expect("a stream")
    };
    let first_plane = |frame: &D3d12Frame| match frame.planes() {
        D3d12Planes::Nv12 { luma, .. } => readback.read(luma, frame.fence(), frame.fence_value),
        D3d12Planes::Rgba(texture) => readback.read(texture, frame.fence(), frame.fence_value),
    };

    let mut decoder = D3d12Decoder::new(&cuvid, &device, Codec::H264, options).expect("a decoder");
    // A renderer that stopped: it keeps every frame it was given.
    let mut held: Vec<D3d12Frame> = Vec::new();
    let mut snapshot = None;
    let mut slowest = Duration::ZERO;
    for (index, access_unit) in stream[..FRAMES / 2].iter().enumerate() {
        let started = Instant::now();
        decoder
            .decode(access_unit, index as i64, |frame| held.push(frame))
            .expect("decodes");
        slowest = slowest.max(started.elapsed());
        if index == 0 {
            snapshot = Some(first_plane(&held[0]).bytes);
        }
    }
    let surfaces = options.presentation_surfaces as usize;
    assert_eq!(
        held.len(),
        surfaces,
        "only as many frames as there are textures came out"
    );
    let skipped = decoder.stats().frames_skipped;
    assert_eq!(skipped, (FRAMES / 2 - surfaces) as u64);
    // Decoding went on meanwhile, and wrote nothing into a held texture.
    assert_eq!(decoder.stats().pictures, (FRAMES / 2) as u64);
    assert_eq!(
        Some(first_plane(&held[0]).bytes),
        snapshot,
        "a held texture was overwritten"
    );

    // The renderer comes back: frames flow again, without a keyframe.
    held.clear();
    let mut resumed = 0;
    for (index, access_unit) in stream[FRAMES / 2..].iter().enumerate() {
        let started = Instant::now();
        decoder
            .decode(access_unit, (FRAMES / 2 + index) as i64, |frame| {
                resumed += 1;
                drop(frame);
            })
            .expect("decodes");
        slowest = slowest.max(started.elapsed());
    }
    assert_eq!(resumed, FRAMES / 2);
    assert!(
        slowest < Duration::from_secs(1),
        "a decode call took {slowest:?}"
    );

    // A frame outlives the decoder that made it, and stays readable.
    let mut last = None;
    decoder
        .decode(&stream[0], 1000, |frame| last = Some(frame))
        .expect("decodes");
    let last = last.expect("a frame");
    let path = decoder.output_path();
    drop(decoder);
    let pixels = first_plane(&last);
    assert!(
        pixels.bytes.iter().any(|&byte| byte != 0),
        "the texture is empty"
    );
    drop(last);
    println!(
        "path {path:?}: {surfaces} textures held for {} access units, {skipped} frames skipped, \
         decoding continued (slowest call {:.2} ms), {resumed} frames after release",
        FRAMES / 2,
        slowest.as_secs_f64() * 1000.0
    );
}

#[test]
#[ignore = "needs an NVIDIA GPU"]
fn frames_that_are_held_do_not_stall_decoding() {
    held_frames(D3d12Options::default());
    held_frames(D3d12Options {
        allow_opaque: false,
        presentation_surfaces: 2,
    });
}

/// The three libraries, loaded once: what an application keeps for as long
/// as it may encode or decode.
struct Libraries {
    cuda: Cuda,
    nvenc: Nvenc,
    cuvid: Cuvid,
}

impl Libraries {
    fn load() -> Self {
        let cuda = Cuda::load().expect("the CUDA driver");
        let nvenc = Nvenc::load().expect("NVENC");
        let cuvid = Cuvid::load(&cuda).expect("cuvid");
        Self { cuda, nvenc, cuvid }
    }
}

/// One round of everything the crate creates, dropped again.
fn one_round(
    libraries: &Libraries,
    d3d11: &windows::Win32::Graphics::Direct3D11::ID3D11Device,
    texture: &windows::Win32::Graphics::Direct3D11::ID3D11Texture2D,
    d3d12: &windows::Win32::Graphics::Direct3D12::ID3D12Device,
    codec: Codec,
) {
    let Libraries { cuda, nvenc, cuvid } = libraries;
    let context = cuda
        .create_context(&cuda.device(0).expect("a device"))
        .expect("a context");

    // System memory in, bitstream out, and back to system memory.
    let stream = encode_stream(nvenc, &context, codec, 1280, 720, 4, 3_000_000).expect("a stream");
    let mut host = HostDecoder::new(cuvid, &context, codec).expect("a decoder");
    let mut frames = 0;
    for (index, access_unit) in stream.iter().enumerate() {
        host.decode(access_unit, index as i64, |_| frames += 1)
            .expect("decodes");
    }
    assert_eq!(frames, stream.len());

    // A texture in.
    let mut encoder = nvenc
        .open_session_d3d11(d3d11)
        .expect("a session")
        .into_encoder(&config(codec, 1280, 720, 3_000_000))
        .expect("an encoder");
    let registered = encoder
        .register_d3d11_texture(texture, BufferFormat::Argb)
        .expect("a registration");
    let mut output = encoder
        .create_bitstream_buffer()
        .expect("a bitstream buffer");
    for timestamp in 0..2 {
        let bitstream = encoder
            .encode(
                Input::Resource(&registered),
                &mut output,
                &Picture {
                    timestamp,
                    force_keyframe: false,
                },
            )
            .expect("a frame");
        assert!(!bitstream.is_empty());
    }

    // Textures out, through both paths; the frames outlive the decoder.
    for allow_opaque in [true, false] {
        let options = D3d12Options {
            allow_opaque,
            ..D3d12Options::default()
        };
        let mut decoder = D3d12Decoder::new(cuvid, d3d12, codec, options).expect("a decoder");
        let mut held = Vec::new();
        for (index, access_unit) in stream.iter().enumerate() {
            decoder
                .decode(access_unit, index as i64, |frame| held.push(frame))
                .expect("decodes");
        }
        assert_eq!(held.len(), stream.len());
        drop(decoder);
        for frame in &held {
            gpu::wait_for_fence(frame.fence(), frame.fence_value);
        }
    }

    // An error path: a session that is refused its configuration.
    let refused = nvenc
        .open_session_cuda(&context)
        .expect("a session")
        .into_encoder(&config(codec, 16_384, 16_384, 3_000_000));
    assert!(refused.is_err());
}

/// Creates and drops everything in blocks of rounds and watches what the
/// operating system and the driver report about the process. The libraries
/// stay loaded, as they do in an application; loading and unloading them is
/// measured by the test below.
///
/// Dedicated video memory and the handle count are exact, and must not grow
/// from one block to the next. Private bytes are not exact: the driver and
/// Direct3D keep caches in the process that fill over the first rounds and
/// then stay. A leak grows by the same amount in every block; a cache
/// stops. So the test passes at the first block in which nothing grew, and
/// fails if none of `MAX_BLOCKS` is such a block.
#[test]
#[ignore = "needs an NVIDIA GPU"]
fn creating_and_dropping_everything_in_a_loop_leaks_nothing() {
    const ROUNDS_PER_BLOCK: usize = 30;
    const MAX_BLOCKS: usize = 10;
    /// What a round may add to the private bytes, averaged over a block,
    /// for the block to count as flat. One leaked 720p surface a round
    /// would be 1.3 MiB, one leaked encoder session several.
    const PRIVATE_BYTES_PER_ROUND: u64 = 32 << 10;

    let adapter = gpu::nvidia_adapter();
    let (d3d11, _d3d11_context) = gpu::d3d11_device();
    let texture = gpu::d3d11_texture(&d3d11, 1280, 720, DXGI_FORMAT_B8G8R8A8_UNORM);
    let d3d12 = gpu::d3d12_device();
    let libraries = Libraries::load();

    let mut rounds = 0;
    let mut block = || {
        for _ in 0..ROUNDS_PER_BLOCK {
            one_round(&libraries, &d3d11, &texture, &d3d12, Codec::ALL[rounds % 3]);
            rounds += 1;
        }
        gpu::process_counters(&adapter)
    };

    let mut previous = block();
    let mut flat = false;
    for index in 1..MAX_BLOCKS {
        let now = block();
        let private = now.private_bytes as i64 - previous.private_bytes as i64;
        println!(
            "rounds {} to {}: dedicated video memory {} -> {} KiB, private bytes {} -> {} KiB ({:+} KiB a round), handles {} -> {}",
            index * ROUNDS_PER_BLOCK,
            (index + 1) * ROUNDS_PER_BLOCK,
            previous.video_memory >> 10,
            now.video_memory >> 10,
            previous.private_bytes >> 10,
            now.private_bytes >> 10,
            private / 1024 / ROUNDS_PER_BLOCK as i64,
            previous.handles,
            now.handles,
        );
        flat = now.video_memory <= previous.video_memory
            && now.handles <= previous.handles
            && private <= (PRIVATE_BYTES_PER_ROUND * ROUNDS_PER_BLOCK as u64) as i64;
        if flat {
            break;
        }
        previous = now;
    }
    assert!(
        flat,
        "the process kept growing through {MAX_BLOCKS} blocks of {ROUNDS_PER_BLOCK} rounds"
    );
}

/// Loads and unloads the three libraries, with a context and a session in
/// between, and reports what a cycle leaves behind in the process.
///
/// What a library keeps after it is unloaded is the driver's, not this
/// crate's, which holds nothing of a library once the last handle is
/// dropped. The test therefore bounds the residue instead of asking for
/// none. Measured: nothing for the three libraries cycled together, as
/// here; about two handles and 10 KiB a cycle, in one run, for
/// `nvEncodeAPI64.dll` cycled alone.
#[test]
#[ignore = "needs an NVIDIA GPU"]
fn loading_and_unloading_the_libraries_in_a_loop_stays_within_bounds() {
    const WARM_UP: usize = 10;
    const CYCLES: usize = 100;
    const PRIVATE_BYTES_PER_CYCLE: u64 = 256 << 10;
    const HANDLES_PER_CYCLE: i64 = 4;

    let adapter = gpu::nvidia_adapter();
    let cycle = || {
        let libraries = Libraries::load();
        let device = libraries.cuda.device(0).expect("a device");
        let context = libraries.cuda.create_context(&device).expect("a context");
        let session = libraries
            .nvenc
            .open_session_cuda(&context)
            .expect("a session");
        assert!(!session.codecs().expect("codecs").is_empty());
        let caps = libraries
            .cuvid
            .all_decode_capabilities(&context)
            .expect("capabilities");
        assert!(!caps.is_empty());
    };
    for _ in 0..WARM_UP {
        cycle();
    }
    let before = gpu::process_counters(&adapter);
    for _ in 0..CYCLES {
        cycle();
    }
    let after = gpu::process_counters(&adapter);
    let private = after.private_bytes as i64 - before.private_bytes as i64;
    let handles = i64::from(after.handles) - i64::from(before.handles);
    println!(
        "{CYCLES} cycles of loading and unloading the libraries: private bytes {:+} KiB ({:+} KiB a cycle), handles {handles:+}, dedicated video memory {} -> {} KiB",
        private / 1024,
        private / 1024 / CYCLES as i64,
        before.video_memory >> 10,
        after.video_memory >> 10,
    );
    assert!(private <= (PRIVATE_BYTES_PER_CYCLE * CYCLES as u64) as i64);
    assert!(handles <= HANDLES_PER_CYCLE * CYCLES as i64);
    assert!(after.video_memory <= before.video_memory + (1 << 20));
}
