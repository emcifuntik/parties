//! The last frames, and the filter over them the network gives for each low
//! bin ("deep filtering").

use realfft::num_complex::Complex32;

use super::features::COMPLEX_BINS;
use super::spectrum::BINS;

/// The taps of the filter: frames of the noisy spectrum it reads
/// (`df_order` of the model).
pub const ORDER: usize = 5;
/// How many of them come after the frame that is made (`df_lookahead`, and
/// the lookahead of the network itself).
pub const LOOKAHEAD: usize = 2;

/// The spectra of the last [`ORDER`] frames, as they were heard.
pub struct FrameHistory {
    frames: [Box<[Complex32; BINS]>; ORDER],
    /// Where the oldest is: the next to be overwritten.
    oldest: usize,
}

impl FrameHistory {
    pub fn new() -> Self {
        Self {
            frames: core::array::from_fn(|_| Box::new([Complex32::ZERO; BINS])),
            oldest: 0,
        }
    }

    pub fn clear(&mut self) {
        for frame in &mut self.frames {
            frame.fill(Complex32::ZERO);
        }
    }

    pub fn push(&mut self, spectrum: &[Complex32; BINS]) {
        self.frames[self.oldest].copy_from_slice(spectrum);
        self.oldest = (self.oldest + 1) % ORDER;
    }

    /// The frame the network speaks of now.
    pub fn current(&self) -> &[Complex32; BINS] {
        &self.frames[(self.oldest + ORDER - 1 - LOOKAHEAD) % ORDER]
    }

    /// Writes the low bins of the current frame: in each the sum of its last
    /// frames, each times its coefficient.
    pub fn filter(&self, coefficients: &[f32], spectrum: &mut [Complex32; BINS]) {
        let bins = spectrum[..COMPLEX_BINS]
            .iter_mut()
            .zip(coefficients.chunks_exact(2 * ORDER));
        for (bin, (out, taps)) in bins.enumerate() {
            *out = taps
                .chunks_exact(2)
                .enumerate()
                .map(|(tap, factor)| {
                    let frame = &self.frames[(self.oldest + tap) % ORDER];
                    frame[bin] * Complex32::new(factor[0], factor[1])
                })
                .sum();
        }
    }
}
