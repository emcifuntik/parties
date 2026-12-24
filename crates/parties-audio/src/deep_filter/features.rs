//! What the network of DeepFilterNet3 is told of a frame: the energy of 32
//! bands on the ERB scale and the low bins as complex numbers, both held
//! against a running mean of themselves.

use realfft::num_complex::Complex32;

use super::spectrum::{BINS, WINDOW};
use crate::constants::{FRAME_SIZE, SAMPLE_RATE};

/// Bands on the ERB scale (`nb_erb` of the model).
pub const ERB_BANDS: usize = 32;
/// The low bins the filter works on, up to 4.8 kHz (`nb_df`).
pub const COMPLEX_BINS: usize = 96;

/// The least number of bins in a band (`min_nb_erb_freqs`).
const MIN_BAND_BINS: usize = 2;
/// The time constant of the running means, in seconds (`norm_tau`).
const NORM_SECONDS: f32 = 1.0;
/// Where the running mean of the lowest and of the highest band starts, in
/// dB; the bands between lie on a line.
const MEAN_START_DB: [f32; 2] = [-60.0, -90.0];
/// The same for the magnitude of the lowest and the highest low bin.
const UNIT_START: [f32; 2] = [0.001, 0.0001];
/// The range the band energies are divided by, in dB.
const ERB_RANGE_DB: f32 = 40.0;

/// By how much louder the network is told everything is. What it hears
/// depends on the level, and it takes a voice of a quiet microphone, around
/// -50 dB, for noise. This much more it still hears, and a loud voice loses
/// nothing by it (`docs/spikes/007-deep-filter-net.md`). The sound itself is
/// not touched: what the network gives back are factors.
const LOUDER: f32 = 3.0;
/// Below this in every bin a frame is not a quiet room but no microphone,
/// such as one with a switch.
const NO_SOUND: f32 = 1e-14;

/// Frequency in Hz to the ERB-rate scale of Glasberg and Moore.
fn hz_to_erb(hz: f32) -> f32 {
    9.265 * (hz / (24.7 * 9.265)).ln_1p()
}

fn erb_to_hz(erb: f32) -> f32 {
    24.7 * 9.265 * (erb / 9.265).exp_m1()
}

/// How many bins each band covers, from the lowest to the highest. The bands
/// are equally wide on the ERB scale; where that is narrower than
/// [`MIN_BAND_BINS`] a band takes what it lacks from the next.
fn band_widths() -> [usize; ERB_BANDS] {
    let bin_hz = SAMPLE_RATE as f32 / WINDOW as f32;
    let step = hz_to_erb(SAMPLE_RATE as f32 / 2.0) / ERB_BANDS as f32;
    let mut widths = [0; ERB_BANDS];
    let mut edge = 0_usize;
    let mut borrowed = 0_usize;
    for (band, width) in widths.iter_mut().enumerate() {
        let upper = (erb_to_hz((band + 1) as f32 * step) / bin_hz).round() as usize;
        let own = (upper - edge).saturating_sub(borrowed);
        *width = own.max(MIN_BAND_BINS);
        borrowed = if own < MIN_BAND_BINS {
            borrowed + MIN_BAND_BINS - (upper - edge)
        } else {
            0
        };
        edge = upper;
    }
    // The last band ends at the last bin.
    let below: usize = widths[..ERB_BANDS - 1].iter().sum();
    widths[ERB_BANDS - 1] = BINS - below;
    widths
}

/// The bands and the running means.
pub struct Features {
    widths: [usize; ERB_BANDS],
    keep: f32,
    mean_db: [f32; ERB_BANDS],
    mean_magnitude: [f32; COMPLEX_BINS],
    /// The band energies for the network.
    pub erb: [f32; ERB_BANDS],
    /// The low bins for the network: the real parts, then the imaginary.
    pub complex: [f32; COMPLEX_BINS * 2],
}

impl Features {
    pub fn new() -> Self {
        let line = |[first, last]: [f32; 2], index: usize, count: usize| {
            first + (last - first) * index as f32 / (count - 1) as f32
        };
        let keep = (-(FRAME_SIZE as f32) / SAMPLE_RATE as f32 / NORM_SECONDS).exp();
        Self {
            widths: band_widths(),
            // The model was trained with three digits of it.
            keep: (keep * 1_000.0).round() / 1_000.0,
            mean_db: core::array::from_fn(|band| line(MEAN_START_DB, band, ERB_BANDS)),
            mean_magnitude: core::array::from_fn(|bin| line(UNIT_START, bin, COMPLEX_BINS)),
            erb: [0.0; ERB_BANDS],
            complex: [0.0; COMPLEX_BINS * 2],
        }
    }

    /// Takes the spectrum of the next frame. Frames without any sound do not
    /// move the means: they would forget the room, and take the first word
    /// or key after them for something else.
    pub fn update(&mut self, spectrum: &[Complex32; BINS]) {
        let no_sound = spectrum.iter().all(|value| value.norm_sqr() < NO_SOUND);
        let keep = if no_sound { 1.0 } else { self.keep };
        let mut start = 0;
        for (band, &width) in self.widths.iter().enumerate() {
            let bins = &spectrum[start..start + width];
            let energy = bins.iter().map(Complex32::norm_sqr).sum::<f32>() / width as f32;
            let db = 10.0 * (energy * LOUDER * LOUDER + 1e-10).log10();
            let mean = &mut self.mean_db[band];
            *mean = db * (1.0 - keep) + *mean * keep;
            self.erb[band] = (db - *mean) / ERB_RANGE_DB;
            start += width;
        }
        let (real, imaginary) = self.complex.split_at_mut(COMPLEX_BINS);
        for (bin, value) in spectrum[..COMPLEX_BINS].iter().enumerate() {
            let mean = &mut self.mean_magnitude[bin];
            let value = value * LOUDER;
            *mean = value.norm() * (1.0 - keep) + *mean * keep;
            let scale = mean.sqrt().recip();
            real[bin] = value.re * scale;
            imaginary[bin] = value.im * scale;
        }
    }

    /// Scales every bin by the gain of its band.
    pub fn apply_gains(&self, gains: &[f32; ERB_BANDS], spectrum: &mut [Complex32; BINS]) {
        let mut start = 0;
        for (&width, &gain) in self.widths.iter().zip(gains) {
            for value in &mut spectrum[start..start + width] {
                *value *= gain;
            }
            start += width;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The widths the model was trained with, as its project gives them for
    /// 48 kHz, 960 samples and 32 bands.
    #[test]
    fn the_bands_are_those_of_the_model() {
        let trained = [
            2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 5, 5, 7, 7, 8, 10, 12, 13, 15, 18, 20, 24, 28,
            31, 37, 42, 50, 56, 67,
        ];
        assert_eq!(band_widths(), trained);
        assert_eq!(trained.iter().sum::<usize>(), BINS);
    }

    #[test]
    fn a_steady_signal_sinks_into_its_mean_and_a_louder_one_stands_out() {
        let mut features = Features::new();
        let quiet = [Complex32::new(0.001, 0.0); BINS];
        for _ in 0..1_000 {
            features.update(&quiet);
        }
        assert!(features.erb.iter().all(|value| value.abs() < 0.01));
        // Ten times the amplitude: 20 dB, of the 40 dB that make 1.
        features.update(&quiet.map(|value| value * 10.0));
        assert!(
            features
                .erb
                .iter()
                .all(|&value| (0.45..0.55).contains(&value))
        );
    }

    #[test]
    fn no_sound_does_not_move_the_means() {
        let mut features = Features::new();
        let room = [Complex32::new(1e-4, 0.0); BINS];
        for _ in 0..500 {
            features.update(&room);
        }
        let (mean_db, mean_magnitude) = (features.mean_db, features.mean_magnitude);
        for _ in 0..500 {
            features.update(&[Complex32::ZERO; BINS]);
        }
        assert_eq!(features.mean_db, mean_db);
        assert_eq!(features.mean_magnitude, mean_magnitude);
    }
}
