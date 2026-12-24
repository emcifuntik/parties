//! Between samples and spectra: frames of 20 ms every 10 ms.

use std::sync::Arc;

use realfft::num_complex::Complex32;
use realfft::{ComplexToReal, RealFftPlanner, RealToComplex};

use crate::constants::FRAME_SIZE;

/// The length of a frame in samples.
pub const WINDOW: usize = 2 * FRAME_SIZE;
/// The bins of its spectrum.
pub const BINS: usize = WINDOW / 2 + 1;

/// The transform there and back. The window is the power-complementary one
/// of Vorbis: applied before both, two frames that overlap by half add up to
/// the signal.
pub struct Spectrum {
    forward: Arc<dyn RealToComplex<f32>>,
    inverse: Arc<dyn ComplexToReal<f32>>,
    window: [f32; WINDOW],
    /// The last block, the first half of the next frame.
    last_block: [f32; FRAME_SIZE],
    /// The second half of the last frame made, to be added to the next.
    overlap: [f32; FRAME_SIZE],
    frame: [f32; WINDOW],
    scratch: Vec<Complex32>,
}

impl Spectrum {
    pub fn new() -> Self {
        let mut planner = RealFftPlanner::new();
        let forward = planner.plan_fft_forward(WINDOW);
        let inverse = planner.plan_fft_inverse(WINDOW);
        let scratch = forward.get_scratch_len().max(inverse.get_scratch_len());
        Self {
            window: core::array::from_fn(|index| {
                let quarter = core::f32::consts::FRAC_PI_2;
                let sine = (quarter * (index as f32 + 0.5) / FRAME_SIZE as f32).sin();
                (quarter * sine * sine).sin()
            }),
            last_block: [0.0; FRAME_SIZE],
            overlap: [0.0; FRAME_SIZE],
            frame: [0.0; WINDOW],
            scratch: vec![Complex32::ZERO; scratch],
            forward,
            inverse,
        }
    }

    /// The next frame starts from silence, and nothing of the last one is
    /// added to the next block.
    pub fn clear(&mut self) {
        self.last_block.fill(0.0);
        self.overlap.fill(0.0);
    }

    /// The spectrum of the last block and this one.
    pub fn analyse(
        &mut self,
        block: &[f32; FRAME_SIZE],
        spectrum: &mut [Complex32; BINS],
    ) -> Result<(), realfft::FftError> {
        self.frame[..FRAME_SIZE].copy_from_slice(&self.last_block);
        self.frame[FRAME_SIZE..].copy_from_slice(block);
        self.last_block = *block;
        for (sample, factor) in self.frame.iter_mut().zip(&self.window) {
            *sample *= factor;
        }
        self.forward
            .process_with_scratch(&mut self.frame, spectrum, &mut self.scratch)?;
        // The transforms do not scale; the whole factor is applied here, as
        // the features of the model expect it.
        for value in spectrum.iter_mut() {
            *value *= 1.0 / WINDOW as f32;
        }
        Ok(())
    }

    /// The block that is complete with this frame: its first half. The
    /// spectrum is spent.
    pub fn synthesize(
        &mut self,
        spectrum: &mut [Complex32; BINS],
        block: &mut [f32; FRAME_SIZE],
    ) -> Result<(), realfft::FftError> {
        // Of a real signal; rounding may have left something.
        spectrum[0].im = 0.0;
        spectrum[BINS - 1].im = 0.0;
        self.inverse
            .process_with_scratch(spectrum, &mut self.frame, &mut self.scratch)?;
        for (sample, factor) in self.frame.iter_mut().zip(&self.window) {
            *sample *= factor;
        }
        let (first, second) = self.frame.split_at(FRAME_SIZE);
        for ((out, sample), overlap) in block.iter_mut().zip(first).zip(&self.overlap) {
            *out = sample + overlap;
        }
        self.overlap.copy_from_slice(second);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_signal_comes_back_as_it_was_one_block_later() {
        let mut spectrum = Spectrum::new();
        let mut bins = [Complex32::ZERO; BINS];
        let block = |index: usize| -> [f32; FRAME_SIZE] {
            core::array::from_fn(|at| ((index * FRAME_SIZE + at) as f32 * 0.037).sin())
        };
        for index in 0..20 {
            spectrum.analyse(&block(index), &mut bins).expect("a frame");
            let mut out = [0.0; FRAME_SIZE];
            spectrum.synthesize(&mut bins, &mut out).expect("a frame");
            if index > 1 {
                for (out, came) in out.iter().zip(block(index - 1)) {
                    assert!((out - came).abs() < 1e-5, "{out} for {came}");
                }
            }
        }
    }
}
