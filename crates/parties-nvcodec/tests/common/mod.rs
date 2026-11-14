//! Shared by the test binaries: a synthetic moving picture, and the measure
//! of how close a decoded picture is to it.

#![allow(dead_code)]

#[cfg(windows)]
pub mod gpu;

/// The reason every hardware test is ignored by default.
pub const NEEDS_GPU: &str = "needs an NVIDIA GPU";

/// A deterministic moving picture in NV12.
///
/// A detailed still (gradients, a mid-frequency pattern, a little noise)
/// pans across the frame, which an encoder predicts well, and a band of
/// blocks changes at random in every frame, which it cannot predict. The
/// band is what makes the bitrate target bind: without it the encoder would
/// spend almost nothing after the first frame, and "bitrate against the
/// target" would measure nothing.
pub struct MovingPicture {
    pub width: usize,
    pub height: usize,
    still: Vec<u8>,
    pub luma: Vec<u8>,
    pub chroma: Vec<u8>,
}

fn hash(mut value: u32) -> u32 {
    value ^= value >> 16;
    value = value.wrapping_mul(0x7feb_352d);
    value ^= value >> 15;
    value = value.wrapping_mul(0x846c_a68b);
    value ^ (value >> 16)
}

/// A triangle wave of the given period, between 0 and `amplitude`.
fn triangle(position: usize, period: usize, amplitude: usize) -> usize {
    let phase = position % period;
    let half = period / 2;
    let rising = if phase < half { phase } else { period - phase };
    rising * amplitude / half
}

impl MovingPicture {
    pub fn new(width: usize, height: usize) -> Self {
        assert!(width.is_multiple_of(2) && height.is_multiple_of(2));
        let mut still = vec![0u8; width * height];
        for y in 0..height {
            for x in 0..width {
                let gradient = x * 110 / width + y * 30 / height;
                let pattern = triangle(x, 32, 24) + triangle(y, 48, 24);
                let noise = (hash((y * width + x) as u32) % 9) as usize;
                still[y * width + x] = (36 + gradient + pattern + noise).min(235) as u8;
            }
        }
        Self {
            width,
            height,
            still,
            luma: vec![0; width * height],
            chroma: vec![0; width * height / 2],
        }
    }

    /// Draws frame number `frame` into `luma` and `chroma`.
    pub fn draw(&mut self, frame: usize) {
        let (width, height) = (self.width, self.height);
        let shift_x = (frame * 3) % width;
        let shift_y = (frame * 2) % height;
        for y in 0..height {
            let source = &self.still[((y + shift_y) % height) * width..][..width];
            let row = &mut self.luma[y * width..][..width];
            row[..width - shift_x].copy_from_slice(&source[shift_x..]);
            row[width - shift_x..].copy_from_slice(&source[..shift_x]);
        }
        // The band nothing can predict: an eighth of the picture, in 8 x 8
        // blocks of a new random level every frame.
        let band_top = height / 2;
        let band_rows = height / 8;
        for y in band_top..band_top + band_rows {
            let block_row = (y - band_top) / 8;
            let row = &mut self.luma[y * width..][..width];
            for (block, pixels) in row.chunks_mut(8).enumerate() {
                let seed = (frame as u32) << 20 ^ (block_row as u32) << 10 ^ block as u32;
                pixels.fill(60 + (hash(seed) % 120) as u8);
            }
        }
        for y in 0..height / 2 {
            let v = (108 + triangle(y + frame, 96, 40)) as u8;
            let row = &mut self.chroma[y * width..][..width];
            for (x, pair) in row.chunks_exact_mut(2).enumerate() {
                pair[0] = (108 + triangle(x + frame, 128, 40)) as u8;
                pair[1] = v;
            }
        }
    }
}

/// The sum of squared differences of two planes, row by row: `rows` rows of
/// `row_bytes` bytes, each plane with its own stride.
pub fn squared_error(
    a: &[u8],
    a_stride: usize,
    b: &[u8],
    b_stride: usize,
    row_bytes: usize,
    rows: usize,
) -> u64 {
    let mut total = 0u64;
    for row in 0..rows {
        let a = &a[row * a_stride..][..row_bytes];
        let b = &b[row * b_stride..][..row_bytes];
        total += a
            .iter()
            .zip(b)
            .map(|(&a, &b)| {
                let difference = i32::from(a) - i32::from(b);
                (difference * difference) as u64
            })
            .sum::<u64>();
    }
    total
}

/// Peak signal-to-noise ratio, in decibels, of 8-bit samples.
pub fn psnr(squared_error: u64, samples: u64) -> f64 {
    if squared_error == 0 {
        return f64::INFINITY;
    }
    let mse = squared_error as f64 / samples as f64;
    10.0 * (255.0 * 255.0 / mse).log10()
}

/// Accumulates the error of a sequence of pictures.
#[derive(Default)]
pub struct Quality {
    luma_error: u64,
    luma_samples: u64,
    chroma_error: u64,
    chroma_samples: u64,
    worst_luma: f64,
    frames: u64,
}

impl Quality {
    pub fn add(
        &mut self,
        luma_error: u64,
        luma_samples: u64,
        chroma_error: u64,
        chroma_samples: u64,
    ) {
        self.luma_error += luma_error;
        self.luma_samples += luma_samples;
        self.chroma_error += chroma_error;
        self.chroma_samples += chroma_samples;
        let frame = psnr(luma_error, luma_samples);
        if self.frames == 0 || frame < self.worst_luma {
            self.worst_luma = frame;
        }
        self.frames += 1;
    }

    pub fn frames(&self) -> u64 {
        self.frames
    }

    /// PSNR of the luma plane over all pictures.
    pub fn luma(&self) -> f64 {
        psnr(self.luma_error, self.luma_samples)
    }

    /// PSNR of the chroma plane over all pictures.
    pub fn chroma(&self) -> f64 {
        psnr(self.chroma_error, self.chroma_samples)
    }

    /// PSNR of the luma plane of the worst picture.
    pub fn worst_luma(&self) -> f64 {
        self.worst_luma
    }
}

/// Bits per second of `bytes` bytes spread over `frames` frames at `fps`.
pub fn bitrate(bytes: u64, frames: u64, fps: u32) -> f64 {
    bytes as f64 * 8.0 * f64::from(fps) / frames as f64
}

/// BT.601 limited-range conversion of one BGRA pixel to Y, U, V, in the
/// usual 8-bit fixed point.
pub fn bgra_to_yuv_601(b: u8, g: u8, r: u8) -> (u8, u8, u8) {
    let (r, g, b) = (i32::from(r), i32::from(g), i32::from(b));
    let y = ((66 * r + 129 * g + 25 * b + 128) >> 8) + 16;
    let u = ((-38 * r - 74 * g + 112 * b + 128) >> 8) + 128;
    let v = ((112 * r - 94 * g - 18 * b + 128) >> 8) + 128;
    (
        y.clamp(0, 255) as u8,
        u.clamp(0, 255) as u8,
        v.clamp(0, 255) as u8,
    )
}

/// BT.709 limited-range conversion of one BGRA pixel to Y, U, V.
pub fn bgra_to_yuv_709(b: u8, g: u8, r: u8) -> (u8, u8, u8) {
    let (r, g, b) = (i32::from(r), i32::from(g), i32::from(b));
    let y = ((47 * r + 157 * g + 16 * b + 128) >> 8) + 16;
    let u = ((-26 * r - 87 * g + 112 * b + 128) >> 8) + 128;
    let v = ((112 * r - 102 * g - 10 * b + 128) >> 8) + 128;
    (
        y.clamp(0, 255) as u8,
        u.clamp(0, 255) as u8,
        v.clamp(0, 255) as u8,
    )
}

/// The conversion of the CUDA kernel of the RGBA output path: BT.601
/// limited range to RGB, in its fixed point.
pub fn yuv_to_rgb_601(y: u8, u: u8, v: u8) -> (u8, u8, u8) {
    let c = (i32::from(y) - 16).max(0);
    let (u, v) = (i32::from(u) - 128, i32::from(v) - 128);
    let r = (298 * c + 409 * v + 128) >> 8;
    let g = (298 * c - 100 * u - 208 * v + 128) >> 8;
    let b = (298 * c + 516 * u + 128) >> 8;
    (
        r.clamp(0, 255) as u8,
        g.clamp(0, 255) as u8,
        b.clamp(0, 255) as u8,
    )
}

/// The frame rate the helper streams are encoded at.
pub const STREAM_FPS: u32 = 60;

/// Encodes `frames` frames of the moving picture from system memory, and
/// returns the access units. The first is a keyframe; no other is.
pub fn encode_stream(
    nvenc: &parties_nvcodec::nvenc::Nvenc,
    context: &parties_nvcodec::cuda::Context,
    codec: parties_nvcodec::Codec,
    width: u32,
    height: u32,
    frames: usize,
    bits_per_second: u32,
) -> parties_nvcodec::Result<Vec<Vec<u8>>> {
    use parties_nvcodec::nvenc::{
        BufferFormat, ConstantBitrate, EncoderConfig, FrameRate, Input, Picture,
    };

    let frame_rate = FrameRate::fps(STREAM_FPS);
    let config = EncoderConfig::low_latency(
        codec,
        width,
        height,
        frame_rate,
        ConstantBitrate::with_buffer_of_frames(bits_per_second, frame_rate, 2, 50_000),
        STREAM_FPS * 120,
    );
    let mut encoder = nvenc.open_session_cuda(context)?.into_encoder(&config)?;
    let mut input = encoder.create_input_buffer(BufferFormat::Nv12)?;
    let mut output = encoder.create_bitstream_buffer()?;
    let mut picture = MovingPicture::new(width as usize, height as usize);
    let mut access_units = Vec::with_capacity(frames);
    for frame in 0..frames {
        picture.draw(frame);
        input.write_nv12(
            &picture.luma,
            width as usize,
            &picture.chroma,
            width as usize,
        )?;
        let bitstream = encoder.encode(
            Input::Buffer(&input),
            &mut output,
            &Picture {
                timestamp: frame as u64,
                force_keyframe: false,
            },
        )?;
        assert_eq!(bitstream.is_keyframe(), frame == 0);
        access_units.push(bitstream.to_vec());
    }
    Ok(access_units)
}
