//! Sample-rate conversion at the device edge.
//!
//! Everything between the devices works at 48 kHz
//! (`docs/rust-rewrite/08-client-design.md` section 4). A capture device
//! that runs at another rate (WASAPI in shared mode gives a microphone at
//! the rate of its mix format, often 44.1 kHz, or 16 kHz for a hands-free
//! headset) is converted here, on the audio worker, right behind the ring.
//!
//! The C++ client asked miniaudio for 48 kHz and let it convert. `cpal`
//! converts for playback on WASAPI but not for capture, so the conversion
//! is ours.
//!
//! The converter is a windowed-sinc interpolator: a Kaiser-windowed
//! low-pass at the lower of the two Nyquist frequencies, tabulated at
//! 128 fractions of a sample with linear interpolation between
//! neighbouring fractions. Its table is built when it is created; a call
//! of [`Resampler::process`] does not allocate. The position is kept as an
//! exact fraction, so the output rate does not drift.

/// Fractions of an input sample at which the filter is tabulated.
const PHASES: usize = 128;

/// Taps of the filter when it does not have to lower the rate.
const BASE_TAPS: usize = 32;

/// The most taps the filter takes, reached at a ratio of 4 to 1.
const MAX_TAPS: usize = 128;

/// The shape of the Kaiser window: a stop band about 80 dB down.
const KAISER_BETA: f64 = 8.0;

/// The share of the pass band the filter keeps, to leave room for its
/// transition before the Nyquist frequency.
const CUTOFF_MARGIN: f64 = 0.92;

/// How many input frames the converter holds at most, beyond its filter
/// taps: one device period at the highest rate a device is expected to
/// run at (10 ms at 192 kHz).
pub const MAX_PENDING_FRAMES: usize = 1920;

/// The lowest and highest rates a converter is built for.
pub const RATE_RANGE: core::ops::RangeInclusive<u32> = 8_000..=384_000;

/// The zeroth-order modified Bessel function of the first kind, by its
/// power series.
fn bessel_i0(x: f64) -> f64 {
    let mut sum = 1.0;
    let mut term = 1.0;
    let half = x / 2.0;
    for k in 1..64 {
        term *= (half / k as f64) * (half / k as f64);
        sum += term;
        if term < sum * 1e-12 {
            break;
        }
    }
    sum
}

fn greatest_common_divisor(mut a: u32, mut b: u32) -> u32 {
    while b != 0 {
        (a, b) = (b, a % b);
    }
    a
}

/// A converter between two sample rates for interleaved frames of one or
/// more channels.
#[derive(Clone)]
pub struct Resampler {
    channels: usize,
    /// The step of the read position per output frame, as a fraction of
    /// input frames in lowest terms: `step_num / step_den`.
    step_num: u32,
    step_den: u32,
    taps: usize,
    /// `PHASES + 1` rows of `taps` coefficients.
    table: Box<[f32]>,
    /// Input frames not consumed yet, oldest first; the first `taps - 1`
    /// are history from before the read position.
    pending: Box<[f32]>,
    pending_frames: usize,
    /// The numerator of the fractional read position, over `step_den`.
    fraction: u32,
}

impl core::fmt::Debug for Resampler {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("Resampler")
            .field("channels", &self.channels)
            .field("ratio", &(self.step_num, self.step_den))
            .field("taps", &self.taps)
            .finish_non_exhaustive()
    }
}

impl Resampler {
    /// A converter from `input_rate` to `output_rate` for frames of
    /// `channels` samples. `None` when a rate is outside
    /// [`RATE_RANGE`] or there are no channels.
    #[must_use]
    pub fn new(input_rate: u32, output_rate: u32, channels: usize) -> Option<Self> {
        if !RATE_RANGE.contains(&input_rate) || !RATE_RANGE.contains(&output_rate) || channels == 0
        {
            return None;
        }
        let divisor = greatest_common_divisor(input_rate, output_rate);
        let step_num = input_rate / divisor;
        let step_den = output_rate / divisor;

        // Lowering the rate needs a lower cut-off, and a longer filter for
        // the same steepness.
        let ratio = f64::from(input_rate) / f64::from(output_rate);
        let taps = if ratio > 1.0 {
            ((BASE_TAPS as f64 * ratio).ceil() as usize).min(MAX_TAPS)
        } else {
            BASE_TAPS
        };
        // Even, so that the filter is centred between two taps.
        let taps = taps.next_multiple_of(2);
        let cutoff = 0.5 * CUTOFF_MARGIN * (1.0 / ratio).min(1.0);

        let half = taps as f64 / 2.0;
        let i0_beta = bessel_i0(KAISER_BETA);
        let mut table = vec![0.0_f32; (PHASES + 1) * taps];
        for phase in 0..=PHASES {
            let fraction = phase as f64 / PHASES as f64;
            let row = &mut table[phase * taps..(phase + 1) * taps];
            let mut sum = 0.0;
            let mut coefficients = [0.0_f64; MAX_TAPS];
            for (tap, coefficient) in coefficients[..taps].iter_mut().enumerate() {
                // The distance of this tap from the point being read.
                let x = tap as f64 - (half - 1.0) - fraction;
                let sinc = if x.abs() < 1e-9 {
                    2.0 * cutoff
                } else {
                    (2.0 * core::f64::consts::PI * cutoff * x).sin() / (core::f64::consts::PI * x)
                };
                let position = x / half;
                let window = if position.abs() >= 1.0 {
                    0.0
                } else {
                    bessel_i0(KAISER_BETA * (1.0 - position * position).sqrt()) / i0_beta
                };
                *coefficient = sinc * window;
                sum += *coefficient;
            }
            // Unity gain at 0 Hz for every fraction.
            for (target, coefficient) in row.iter_mut().zip(&coefficients[..taps]) {
                *target = (*coefficient / sum) as f32;
            }
        }

        let capacity_frames = taps + MAX_PENDING_FRAMES;
        Some(Self {
            channels,
            step_num,
            step_den,
            taps,
            table: table.into_boxed_slice(),
            pending: vec![0.0; capacity_frames * channels].into_boxed_slice(),
            // Start with silence as history, so that the first output frame
            // lines up with the first input frame.
            pending_frames: taps / 2 - 1,
            fraction: 0,
        })
    }

    /// The delay the filter adds, in input frames.
    #[must_use]
    pub const fn latency_frames(&self) -> usize {
        self.taps / 2
    }

    /// How many more input frames [`Resampler::process`] accepts now.
    #[must_use]
    pub fn input_room(&self) -> usize {
        self.pending.len() / self.channels - self.pending_frames
    }

    /// Converts. Takes input frames from the start of `input` and writes
    /// output frames to the start of `output`; both are interleaved.
    /// Returns how many frames it consumed and how many it produced.
    ///
    /// It consumes at most [`Resampler::input_room`] frames per call and
    /// stops when `output` is full; call it again with what is left.
    pub fn process(&mut self, input: &[f32], output: &mut [f32]) -> (usize, usize) {
        let channels = self.channels;
        let consumed = (input.len() / channels).min(self.input_room());
        let start = self.pending_frames * channels;
        self.pending[start..start + consumed * channels]
            .copy_from_slice(&input[..consumed * channels]);
        self.pending_frames += consumed;

        let output_frames = output.len() / channels;
        let mut produced = 0;
        let mut position = 0;
        while produced < output_frames && position + self.taps <= self.pending_frames {
            // Two neighbouring rows of the table, blended.
            let scaled = u64::from(self.fraction) * PHASES as u64;
            let phase = (scaled / u64::from(self.step_den)) as usize;
            let blend = (scaled % u64::from(self.step_den)) as f32 / self.step_den as f32;
            let low = &self.table[phase * self.taps..(phase + 1) * self.taps];
            let high = &self.table[(phase + 1) * self.taps..(phase + 2) * self.taps];
            let window = &self.pending[position * channels..(position + self.taps) * channels];
            for channel in 0..channels {
                let mut sum = 0.0_f32;
                for tap in 0..self.taps {
                    let coefficient = low[tap] + (high[tap] - low[tap]) * blend;
                    sum += window[tap * channels + channel] * coefficient;
                }
                output[produced * channels + channel] = sum;
            }
            produced += 1;

            let advanced = self.fraction + self.step_num;
            position += (advanced / self.step_den) as usize;
            self.fraction = advanced % self.step_den;
        }

        // Drop what the read position has passed. It never passes what has
        // arrived: one step is shorter than the filter.
        let dropped = position.min(self.pending_frames);
        self.pending
            .copy_within(dropped * channels..self.pending_frames * channels, 0);
        self.pending_frames -= dropped;
        (consumed, produced)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sine(rate: u32, frequency: f64, frames: usize) -> Vec<f32> {
        (0..frames)
            .map(|n| {
                (2.0 * core::f64::consts::PI * frequency * n as f64 / f64::from(rate)).sin() as f32
                    * 0.5
            })
            .collect()
    }

    /// Runs `input` through a converter in blocks of `block` frames.
    fn convert(
        resampler: &mut Resampler,
        input: &[f32],
        block: usize,
        channels: usize,
    ) -> Vec<f32> {
        let mut output = Vec::new();
        let mut scratch = vec![0.0; 4096 * channels];
        for chunk in input.chunks(block * channels) {
            let mut rest = chunk;
            loop {
                let (consumed, produced) = resampler.process(rest, &mut scratch);
                output.extend_from_slice(&scratch[..produced * channels]);
                rest = &rest[consumed * channels..];
                if rest.is_empty() && produced == 0 {
                    break;
                }
            }
        }
        output
    }

    /// The signal-to-noise ratio in decibels of `output` against a sine of
    /// `frequency` at `rate`, with the best-fitting amplitude and phase,
    /// leaving out the ends.
    fn sine_snr_db(output: &[f32], rate: u32, frequency: f64) -> f64 {
        let skip = 400;
        let body = &output[skip..output.len() - skip];
        let omega = 2.0 * core::f64::consts::PI * frequency / f64::from(rate);
        let (mut ss, mut cc, mut sc, mut ys, mut yc) = (0.0, 0.0, 0.0, 0.0, 0.0);
        for (n, &y) in body.iter().enumerate() {
            let (s, c) = (omega * n as f64).sin_cos();
            ss += s * s;
            cc += c * c;
            sc += s * c;
            ys += f64::from(y) * s;
            yc += f64::from(y) * c;
        }
        let det = ss * cc - sc * sc;
        let a = (ys * cc - yc * sc) / det;
        let b = (yc * ss - ys * sc) / det;
        let (mut signal, mut noise) = (0.0, 0.0);
        for (n, &y) in body.iter().enumerate() {
            let (s, c) = (omega * n as f64).sin_cos();
            let fitted = a * s + b * c;
            signal += fitted * fitted;
            noise += (f64::from(y) - fitted) * (f64::from(y) - fitted);
        }
        10.0 * (signal / noise.max(1e-30)).log10()
    }

    #[test]
    fn a_tone_survives_every_usual_device_rate() {
        for (input_rate, output_rate) in [
            (44_100, 48_000),
            (48_000, 44_100),
            (16_000, 48_000),
            (48_000, 16_000),
            (96_000, 48_000),
            (192_000, 48_000),
            (32_000, 48_000),
            (22_050, 48_000),
        ] {
            let mut resampler = Resampler::new(input_rate, output_rate, 1).expect("rates in range");
            let input = sine(input_rate, 1_000.0, input_rate as usize);
            let output = convert(&mut resampler, &input, 441, 1);
            // One second in, one second out, less the delay of the filter.
            let expected = output_rate as usize;
            assert!(
                output.len() + 200 > expected && output.len() <= expected,
                "{input_rate} to {output_rate}: {} frames",
                output.len()
            );
            let snr = sine_snr_db(&output, output_rate, 1_000.0);
            assert!(snr > 60.0, "{input_rate} to {output_rate}: {snr:.1} dB");
            // The level is kept.
            let peak = output[1_000..].iter().fold(0.0_f32, |m, &s| m.max(s.abs()));
            assert!(
                (peak - 0.5).abs() < 0.01,
                "{input_rate} to {output_rate}: peak {peak}"
            );
        }
    }

    #[test]
    fn what_cannot_be_carried_at_the_lower_rate_is_removed() {
        // 12 kHz cannot exist at 16 kHz; it must not fold back.
        let mut resampler = Resampler::new(48_000, 16_000, 1).expect("rates in range");
        let input = sine(48_000, 12_000.0, 48_000);
        let output = convert(&mut resampler, &input, 480, 1);
        let peak = output[500..].iter().fold(0.0_f32, |m, &s| m.max(s.abs()));
        assert!(peak < 0.5 * 0.001, "alias peak {peak}");
    }

    #[test]
    fn the_cut_of_the_input_into_calls_does_not_matter() {
        let input = sine(44_100, 700.0, 8_820);
        let mut reference = Resampler::new(44_100, 48_000, 1).expect("rates in range");
        let expected = convert(&mut reference, &input, 8_820, 1);
        for block in [1, 7, 128, 441, 1_000] {
            let mut resampler = Resampler::new(44_100, 48_000, 1).expect("rates in range");
            let output = convert(&mut resampler, &input, block, 1);
            assert_eq!(output, expected, "blocks of {block}");
        }
    }

    #[test]
    fn channels_are_converted_side_by_side() {
        let left = sine(44_100, 500.0, 4_410);
        let right = sine(44_100, 2_000.0, 4_410);
        let interleaved: Vec<f32> = left
            .iter()
            .zip(&right)
            .flat_map(|(&l, &r)| [l, r])
            .collect();
        let mut stereo = Resampler::new(44_100, 48_000, 2).expect("rates in range");
        let output = convert(&mut stereo, &interleaved, 441, 2);
        let mut mono_left = Resampler::new(44_100, 48_000, 1).expect("rates in range");
        let mut mono_right = Resampler::new(44_100, 48_000, 1).expect("rates in range");
        let expected_left = convert(&mut mono_left, &left, 441, 1);
        let expected_right = convert(&mut mono_right, &right, 441, 1);
        assert_eq!(output.len(), expected_left.len() * 2);
        for (frame, (l, r)) in output
            .chunks_exact(2)
            .zip(expected_left.iter().zip(&expected_right))
        {
            assert_eq!(frame, [*l, *r]);
        }
    }

    #[test]
    fn the_rate_does_not_drift_over_a_long_run() {
        let mut resampler = Resampler::new(44_100, 48_000, 1).expect("rates in range");
        let block = vec![0.0_f32; 441];
        let mut scratch = [0.0_f32; 1024];
        let mut produced_total = 0usize;
        // One minute.
        for _ in 0..6_000 {
            let (consumed, produced) = resampler.process(&block, &mut scratch);
            assert_eq!(consumed, 441);
            produced_total += produced;
        }
        let expected = 6_000 * 480;
        assert!(
            expected - produced_total <= 32,
            "{produced_total} frames for {expected}"
        );
    }

    #[test]
    fn rates_out_of_range_are_refused() {
        assert!(Resampler::new(0, 48_000, 1).is_none());
        assert!(Resampler::new(48_000, 1_000, 1).is_none());
        assert!(Resampler::new(48_000, 500_000, 1).is_none());
        assert!(Resampler::new(48_000, 44_100, 0).is_none());
        assert!(Resampler::new(8_000, 384_000, 2).is_some());
    }

    #[test]
    fn a_full_converter_takes_no_more_input_until_it_is_read() {
        let mut resampler = Resampler::new(48_000, 44_100, 1).expect("rates in range");
        let input = vec![0.1_f32; 10_000];
        let mut none = [0.0_f32; 0];
        let (consumed, produced) = resampler.process(&input, &mut none);
        assert_eq!(produced, 0);
        assert!(consumed < input.len());
        assert_eq!(resampler.input_room(), 0);
        assert_eq!(resampler.process(&input, &mut none), (0, 0));
        let mut output = [0.0_f32; 4096];
        let (_, produced) = resampler.process(&[], &mut output);
        assert!(produced > 0);
        assert!(resampler.input_room() > 0);
    }
}
