//! From what the device delivers to 48 kHz stereo `f32`: pure.
//!
//! The process-loopback device is not asked for a format of its own
//! (`GetMixFormat` and `IsFormatSupported` are reported not to be
//! implemented on it; the C++ client never called them, and neither does
//! this one): it delivers the format the client names when it initialises
//! the stream. So the capture names what it wants,
//! [`SourceFormat::WANTED`], and nothing is converted: that was taken at
//! the first attempt on the system it was run on. Should a system refuse
//! it (`AUDCLNT_E_UNSUPPORTED_FORMAT`), the capture goes down
//! [`FORMAT_LADDER`], and a [`Converter`] turns what arrives into the
//! format of the sink:
//!
//! - **Samples**: 32-bit float as they are, 16-bit integers divided by
//!   32768. Little-endian, as Windows is.
//! - **Layout**: one channel goes to both sides; of more than two, the
//!   first two are taken (front left and front right in every layout
//!   Windows defines), as the C++ client did.
//! - **Rate**: the crate's [`Resampler`].
//! - **Hygiene**: a sample that is not finite becomes zero and everything
//!   is clamped to ±1, before and after the rate conversion. The C++ client
//!   learned why: some audio graphs emit a few such samples while they
//!   change device or format, and one of them poisons a stateful encoder
//!   for good.
//!
//! A converter allocates when it is made and never after.

use crate::resample::Resampler;

use super::{CHANNELS, MAX_BLOCK_FRAMES, SAMPLE_RATE};

/// `WAVE_FORMAT_PCM`: integer samples.
pub const WAVE_FORMAT_PCM: u16 = 1;

/// `WAVE_FORMAT_IEEE_FLOAT`: float samples.
pub const WAVE_FORMAT_IEEE_FLOAT: u16 = 3;

/// How a sample is stored.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SampleEncoding {
    /// 32-bit IEEE float, full scale at ±1.
    Float32,
    /// 16-bit signed integer.
    Int16,
}

impl SampleEncoding {
    /// The bytes of one sample.
    #[must_use]
    pub const fn bytes(self) -> usize {
        match self {
            Self::Float32 => 4,
            Self::Int16 => 2,
        }
    }
}

/// The format of the stream the device delivers.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct SourceFormat {
    /// Frames per second.
    pub sample_rate: u32,
    /// Interleaved channels per frame.
    pub channels: u16,
    /// How a sample is stored.
    pub encoding: SampleEncoding,
}

/// The fields of a `WAVEFORMATEX` without extension (`cbSize` is 0).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WaveFormat {
    /// `wFormatTag`.
    pub format_tag: u16,
    /// `nChannels`.
    pub channels: u16,
    /// `nSamplesPerSec`.
    pub samples_per_sec: u32,
    /// `nAvgBytesPerSec`.
    pub avg_bytes_per_sec: u32,
    /// `nBlockAlign`.
    pub block_align: u16,
    /// `wBitsPerSample`.
    pub bits_per_sample: u16,
}

impl SourceFormat {
    /// What the sink takes and the capture asks for first: 48 kHz, stereo,
    /// 32-bit float. With it nothing is converted.
    pub const WANTED: Self = Self {
        sample_rate: SAMPLE_RATE,
        channels: CHANNELS as u16,
        encoding: SampleEncoding::Float32,
    };

    /// The bytes of one frame.
    #[must_use]
    pub const fn bytes_per_frame(self) -> usize {
        self.channels as usize * self.encoding.bytes()
    }

    /// Whether the device delivers what the sink takes: only hygiene is
    /// left to do.
    #[must_use]
    pub const fn is_wanted(self) -> bool {
        self.sample_rate == Self::WANTED.sample_rate
            && self.channels == Self::WANTED.channels
            && matches!(self.encoding, SampleEncoding::Float32)
    }

    /// The `WAVEFORMATEX` that names this format to the device.
    #[must_use]
    pub const fn wave_format(self) -> WaveFormat {
        let block_align = self.bytes_per_frame() as u16;
        WaveFormat {
            format_tag: match self.encoding {
                SampleEncoding::Float32 => WAVE_FORMAT_IEEE_FLOAT,
                SampleEncoding::Int16 => WAVE_FORMAT_PCM,
            },
            channels: self.channels,
            samples_per_sec: self.sample_rate,
            avg_bytes_per_sec: self.sample_rate * block_align as u32,
            block_align,
            bits_per_sample: (self.encoding.bytes() * 8) as u16,
        }
    }
}

/// The formats the capture names to the device, in order, until one is
/// taken: what the sink wants; the same in the integers every Windows mixer
/// can produce; and the format Microsoft's own sample of process loopback
/// names.
pub const FORMAT_LADDER: [SourceFormat; 3] = [
    SourceFormat::WANTED,
    SourceFormat {
        sample_rate: SAMPLE_RATE,
        channels: CHANNELS as u16,
        encoding: SampleEncoding::Int16,
    },
    SourceFormat {
        sample_rate: 44_100,
        channels: CHANNELS as u16,
        encoding: SampleEncoding::Int16,
    },
];

/// What a packet of the device holds.
#[derive(Clone, Copy, Debug)]
pub enum Input<'a> {
    /// The bytes of whole frames in the [`SourceFormat`]. Bytes after the
    /// last whole frame are ignored.
    Samples(&'a [u8]),
    /// Frames the device flagged as silent: their bytes are not to be read.
    Silence {
        /// How many frames.
        frames: usize,
    },
}

impl Input<'_> {
    /// The frames the packet holds in `format`.
    #[must_use]
    pub const fn frames(&self, format: SourceFormat) -> usize {
        match self {
            // A format without channels holds no frame.
            Self::Samples(bytes) => match bytes.len().checked_div(format.bytes_per_frame()) {
                Some(frames) => frames,
                None => 0,
            },
            Self::Silence { frames } => *frames,
        }
    }
}

/// A sample fit for an encoder: finite, within ±1.
fn sanitise(sample: f32) -> f32 {
    if sample.is_finite() {
        sample.clamp(-1.0, 1.0)
    } else {
        0.0
    }
}

/// The sample of channel `channel` in the bytes of one frame.
fn sample(encoding: SampleEncoding, frame: &[u8], channel: usize) -> f32 {
    let at = channel * encoding.bytes();
    match encoding {
        SampleEncoding::Float32 => {
            f32::from_le_bytes([frame[at], frame[at + 1], frame[at + 2], frame[at + 3]])
        }
        SampleEncoding::Int16 => {
            f32::from(i16::from_le_bytes([frame[at], frame[at + 1]])) / 32_768.0
        }
    }
}

/// Turns packets of a [`SourceFormat`] into blocks of interleaved stereo
/// `f32` at 48 kHz.
pub struct Converter {
    format: SourceFormat,
    /// `None` when the device runs at 48 kHz.
    resampler: Option<Resampler>,
    /// Stereo at the rate of the device, sanitised: up to
    /// [`MAX_BLOCK_FRAMES`] frames.
    stage: Box<[f32]>,
    /// Stereo at 48 kHz, when the rate is converted: up to
    /// [`MAX_BLOCK_FRAMES`] frames.
    output: Box<[f32]>,
}

impl Converter {
    /// A converter from `format`. `None` when the format has no channel or
    /// a rate the [`Resampler`] is not built for.
    #[must_use]
    pub fn new(format: SourceFormat) -> Option<Self> {
        if format.channels == 0 {
            return None;
        }
        let resampler = if format.sample_rate == SAMPLE_RATE {
            None
        } else {
            Some(Resampler::new(format.sample_rate, SAMPLE_RATE, CHANNELS)?)
        };
        let output_len = if resampler.is_some() {
            MAX_BLOCK_FRAMES * CHANNELS
        } else {
            0
        };
        Some(Self {
            format,
            resampler,
            stage: vec![0.0; MAX_BLOCK_FRAMES * CHANNELS].into_boxed_slice(),
            output: vec![0.0; output_len].into_boxed_slice(),
        })
    }

    /// The format this converter reads.
    #[must_use]
    pub const fn format(&self) -> SourceFormat {
        self.format
    }

    /// Converts one packet and hands the result to `sink` in blocks of at
    /// most [`MAX_BLOCK_FRAMES`] frames, in order. A block is never empty.
    ///
    /// With a rate conversion the frames of a packet come out a little
    /// later (the delay of the filter, under a millisecond), so a packet
    /// may yield a few frames more or less than its share.
    pub fn convert(&mut self, input: Input<'_>, sink: &mut dyn FnMut(&[f32])) {
        let frame_bytes = self.format.bytes_per_frame();
        let mut left = input.frames(self.format);
        let mut bytes = match input {
            Input::Samples(bytes) => bytes,
            Input::Silence { .. } => &[][..],
        };
        while left > 0 {
            let frames = left.min(MAX_BLOCK_FRAMES);
            left -= frames;
            let stage = &mut self.stage[..frames * CHANNELS];
            if let Input::Samples(_) = input {
                let (chunk, rest) = bytes.split_at(frames * frame_bytes);
                bytes = rest;
                let encoding = self.format.encoding;
                let right_channel = usize::from(self.format.channels >= 2);
                for (frame, out) in chunk
                    .chunks_exact(frame_bytes)
                    .zip(stage.chunks_exact_mut(CHANNELS))
                {
                    out[0] = sanitise(sample(encoding, frame, 0));
                    out[1] = sanitise(sample(encoding, frame, right_channel));
                }
            } else {
                stage.fill(0.0);
            }

            let Some(resampler) = &mut self.resampler else {
                sink(stage);
                continue;
            };
            let mut rest = &*stage;
            loop {
                let (consumed, produced) = resampler.process(rest, &mut self.output);
                rest = &rest[consumed * CHANNELS..];
                if produced > 0 {
                    let block = &mut self.output[..produced * CHANNELS];
                    // The filter overshoots a full-scale step a little.
                    for sample in block.iter_mut() {
                        *sample = sample.clamp(-1.0, 1.0);
                    }
                    sink(block);
                }
                if rest.is_empty() && produced == 0 {
                    break;
                }
            }
        }
    }
}

impl core::fmt::Debug for Converter {
    fn fmt(&self, formatter: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        formatter
            .debug_struct("Converter")
            .field("format", &self.format)
            .field("resampling", &self.resampler.is_some())
            .finish_non_exhaustive()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn float_bytes(samples: &[f32]) -> Vec<u8> {
        samples
            .iter()
            .flat_map(|sample| sample.to_le_bytes())
            .collect()
    }

    fn int_bytes(samples: &[i16]) -> Vec<u8> {
        samples
            .iter()
            .flat_map(|sample| sample.to_le_bytes())
            .collect()
    }

    fn run(converter: &mut Converter, input: Input<'_>) -> (Vec<f32>, Vec<usize>) {
        let mut samples = Vec::new();
        let mut blocks = Vec::new();
        converter.convert(input, &mut |block| {
            blocks.push(block.len() / CHANNELS);
            samples.extend_from_slice(block);
        });
        (samples, blocks)
    }

    fn format(sample_rate: u32, channels: u16, encoding: SampleEncoding) -> SourceFormat {
        SourceFormat {
            sample_rate,
            channels,
            encoding,
        }
    }

    #[test]
    fn the_wanted_format_is_what_the_cpp_client_named() {
        let wave = SourceFormat::WANTED.wave_format();
        assert_eq!(
            wave,
            WaveFormat {
                format_tag: WAVE_FORMAT_IEEE_FLOAT,
                channels: 2,
                samples_per_sec: 48_000,
                avg_bytes_per_sec: 384_000,
                block_align: 8,
                bits_per_sample: 32,
            }
        );
        assert!(SourceFormat::WANTED.is_wanted());
        assert_eq!(SourceFormat::WANTED.bytes_per_frame(), 8);
    }

    #[test]
    fn the_ladder_starts_with_the_wanted_format_and_names_plain_formats() {
        assert_eq!(FORMAT_LADDER[0], SourceFormat::WANTED);
        for (index, rung) in FORMAT_LADDER.iter().enumerate() {
            assert_eq!(rung.is_wanted(), index == 0);
            assert!(Converter::new(*rung).is_some());
            let wave = rung.wave_format();
            assert_eq!(
                u32::from(wave.block_align),
                u32::from(wave.channels) * u32::from(wave.bits_per_sample) / 8
            );
            assert_eq!(
                wave.avg_bytes_per_sec,
                wave.samples_per_sec * u32::from(wave.block_align)
            );
        }
        let sample_format = FORMAT_LADDER[2].wave_format();
        assert_eq!(sample_format.format_tag, WAVE_FORMAT_PCM);
        assert_eq!(sample_format.samples_per_sec, 44_100);
        assert_eq!(sample_format.block_align, 4);
        assert_eq!(sample_format.bits_per_sample, 16);
    }

    #[test]
    fn the_wanted_format_passes_through_unchanged() {
        let mut converter = Converter::new(SourceFormat::WANTED).expect("a converter");
        let input: Vec<f32> = (0..960).map(|n| (n as f32 * 0.01).sin() * 0.7).collect();
        let (output, blocks) = run(&mut converter, Input::Samples(&float_bytes(&input)));
        assert_eq!(output, input);
        assert_eq!(blocks, [480]);
    }

    #[test]
    fn samples_that_are_not_finite_or_too_loud_are_made_fit() {
        let mut converter = Converter::new(SourceFormat::WANTED).expect("a converter");
        let input = [
            f32::NAN,
            f32::INFINITY,
            f32::NEG_INFINITY,
            2.5,
            -3.0,
            0.25,
            1.0,
            -1.0,
        ];
        let (output, _) = run(&mut converter, Input::Samples(&float_bytes(&input)));
        assert_eq!(output, [0.0, 0.0, 0.0, 1.0, -1.0, 0.25, 1.0, -1.0]);
    }

    #[test]
    fn integers_are_scaled_to_full_scale_one() {
        let mut converter =
            Converter::new(format(48_000, 2, SampleEncoding::Int16)).expect("a converter");
        let input = [i16::MIN, i16::MAX, 0, 16_384];
        let (output, _) = run(&mut converter, Input::Samples(&int_bytes(&input)));
        assert_eq!(output, [-1.0, 32_767.0 / 32_768.0, 0.0, 0.5]);
    }

    #[test]
    fn one_channel_goes_to_both_sides() {
        let mut converter =
            Converter::new(format(48_000, 1, SampleEncoding::Float32)).expect("a converter");
        let (output, blocks) = run(&mut converter, Input::Samples(&float_bytes(&[0.1, -0.2])));
        assert_eq!(output, [0.1, 0.1, -0.2, -0.2]);
        assert_eq!(blocks, [2]);
    }

    #[test]
    fn of_many_channels_the_first_two_are_taken() {
        let mut converter =
            Converter::new(format(48_000, 6, SampleEncoding::Float32)).expect("a converter");
        let input = [
            0.1, 0.2, 0.9, 0.9, 0.9, 0.9, //
            0.3, 0.4, 0.9, 0.9, 0.9, 0.9,
        ];
        let (output, _) = run(&mut converter, Input::Samples(&float_bytes(&input)));
        assert_eq!(output, [0.1, 0.2, 0.3, 0.4]);
    }

    #[test]
    fn bytes_after_the_last_whole_frame_are_ignored() {
        let mut converter = Converter::new(SourceFormat::WANTED).expect("a converter");
        let mut bytes = float_bytes(&[0.5, -0.5]);
        bytes.extend_from_slice(&[1, 2, 3]);
        let (output, _) = run(&mut converter, Input::Samples(&bytes));
        assert_eq!(output, [0.5, -0.5]);
        // Less than a frame is nothing, and the sink is not called.
        let (output, blocks) = run(&mut converter, Input::Samples(&[1, 2, 3]));
        assert!(output.is_empty());
        assert!(blocks.is_empty());
    }

    #[test]
    fn a_large_packet_comes_out_in_bounded_blocks() {
        let mut converter = Converter::new(SourceFormat::WANTED).expect("a converter");
        let frames = MAX_BLOCK_FRAMES * 2 + 100;
        let input = vec![0.25_f32; frames * CHANNELS];
        let (output, blocks) = run(&mut converter, Input::Samples(&float_bytes(&input)));
        assert_eq!(output, input);
        assert_eq!(blocks, [MAX_BLOCK_FRAMES, MAX_BLOCK_FRAMES, 100]);
    }

    #[test]
    fn flagged_silence_is_zeros_of_the_same_length() {
        let mut converter = Converter::new(SourceFormat::WANTED).expect("a converter");
        // Something first, so that the buffer is not zero already.
        let _ = run(&mut converter, Input::Samples(&float_bytes(&[0.5; 960])));
        let (output, blocks) = run(&mut converter, Input::Silence { frames: 480 });
        assert_eq!(output, vec![0.0; 960]);
        assert_eq!(blocks, [480]);
        let (output, blocks) = run(&mut converter, Input::Silence { frames: 0 });
        assert!(output.is_empty());
        assert!(blocks.is_empty());
    }

    #[test]
    fn another_rate_is_converted_to_48_khz() {
        let mut converter =
            Converter::new(format(44_100, 2, SampleEncoding::Int16)).expect("a converter");
        // One second of a 1 kHz tone at half scale, left; silence, right.
        let frames = 44_100_usize;
        let mut input = Vec::with_capacity(frames * 2);
        for n in 0..frames {
            let phase = 2.0 * core::f64::consts::PI * 1_000.0 * n as f64 / 44_100.0;
            input.push((phase.sin() * 16_384.0) as i16);
            input.push(0);
        }
        let mut output = Vec::new();
        let mut largest_block = 0;
        // In packets of 10 ms, as the device delivers.
        for packet in input.chunks(441 * 2) {
            let (samples, blocks) = run(&mut converter, Input::Samples(&int_bytes(packet)));
            output.extend_from_slice(&samples);
            largest_block = largest_block.max(blocks.into_iter().max().unwrap_or(0));
        }
        assert!(largest_block <= MAX_BLOCK_FRAMES);

        // As many frames as a second at 48 kHz, but for the filter's delay.
        let produced = output.len() / CHANNELS;
        assert!(
            (47_900..=48_000).contains(&produced),
            "produced {produced} frames"
        );

        // Past the start, the left side is the tone at its level and the
        // right side is silent.
        let steady = &output[4_800 * CHANNELS..];
        let mut left_squares = 0.0_f64;
        let mut right_peak = 0.0_f32;
        let mut crossings = 0_u32;
        let mut last = 0.0_f32;
        for frame in steady.chunks_exact(CHANNELS) {
            left_squares += f64::from(frame[0]) * f64::from(frame[0]);
            right_peak = right_peak.max(frame[1].abs());
            if last <= 0.0 && frame[0] > 0.0 {
                crossings += 1;
            }
            last = frame[0];
        }
        let steady_frames = steady.len() / CHANNELS;
        let rms = (left_squares / steady_frames as f64).sqrt();
        // Half scale as a sine: 0.5 / sqrt(2).
        assert!((rms - 0.353_55).abs() < 0.01, "rms {rms}");
        assert!(right_peak < 1.0e-3, "right peak {right_peak}");
        let seconds = steady_frames as f64 / 48_000.0;
        let frequency = f64::from(crossings) / seconds;
        assert!((frequency - 1_000.0).abs() < 5.0, "frequency {frequency}");
    }

    #[test]
    fn a_full_scale_step_stays_within_one_after_the_rate_conversion() {
        let mut converter =
            Converter::new(format(44_100, 2, SampleEncoding::Float32)).expect("a converter");
        let mut input = vec![-1.0_f32; 441 * 2];
        input.extend(vec![1.0_f32; 441 * 2]);
        let (output, _) = run(&mut converter, Input::Samples(&float_bytes(&input)));
        assert!(!output.is_empty());
        assert!(output.iter().all(|sample| sample.abs() <= 1.0));
    }

    #[test]
    fn formats_that_cannot_be_converted_have_no_converter() {
        assert!(Converter::new(format(48_000, 0, SampleEncoding::Float32)).is_none());
        assert!(Converter::new(format(1_000, 2, SampleEncoding::Float32)).is_none());
        assert!(Converter::new(format(1_000_000, 2, SampleEncoding::Int16)).is_none());
    }

    #[test]
    fn the_frames_of_a_packet_are_counted_in_its_format() {
        let stereo_float = SourceFormat::WANTED;
        assert_eq!(Input::Samples(&[0; 80]).frames(stereo_float), 10);
        assert_eq!(Input::Samples(&[0; 83]).frames(stereo_float), 10);
        assert_eq!(Input::Silence { frames: 7 }.frames(stereo_float), 7);
        let no_channel = format(48_000, 0, SampleEncoding::Int16);
        assert_eq!(Input::Samples(&[0; 80]).frames(no_channel), 0);
    }
}
