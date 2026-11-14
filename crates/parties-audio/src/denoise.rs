//! Noise suppression: RNNoise through `nnnoiseless`, a port of it to Rust
//! (`rnnoise_process_frame` in `AudioEngine::process_capture`).
//!
//! The suppressor takes one 10 ms block of 48 kHz mono and returns, with
//! the cleaned block, the probability that the block holds speech. The
//! gate of this pass works on the level, like the C++ one; the probability
//! is reported next to it for the detector
//! `docs/rust-rewrite/08-client-design.md` section 4 plans.

use nnnoiseless::DenoiseState;

use crate::constants::FRAME_SIZE;

/// RNNoise works on samples in the range of 16-bit integers.
const RNNOISE_SCALE: f32 = 32768.0;

const _: () = assert!(DenoiseState::FRAME_SIZE == FRAME_SIZE);

/// The noise suppressor. Its state is about 40 KiB on the heap, allocated
/// once.
pub struct Denoiser {
    state: Box<DenoiseState<'static>>,
    scaled: [f32; FRAME_SIZE],
    cleaned: [f32; FRAME_SIZE],
}

impl core::fmt::Debug for Denoiser {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("Denoiser").finish_non_exhaustive()
    }
}

impl Default for Denoiser {
    fn default() -> Self {
        Self::new()
    }
}

impl Denoiser {
    /// A suppressor with the model built into `nnnoiseless`.
    #[must_use]
    pub fn new() -> Self {
        Self {
            state: DenoiseState::new(),
            scaled: [0.0; FRAME_SIZE],
            cleaned: [0.0; FRAME_SIZE],
        }
    }

    /// Cleans one block in place and returns the probability, between 0
    /// and 1, that it holds speech.
    pub fn process(&mut self, block: &mut [f32; FRAME_SIZE]) -> f32 {
        for (scaled, &sample) in self.scaled.iter_mut().zip(block.iter()) {
            *scaled = sample * RNNOISE_SCALE;
        }
        let probability = self.state.process_frame(&mut self.cleaned, &self.scaled);
        for (sample, &cleaned) in block.iter_mut().zip(self.cleaned.iter()) {
            *sample = cleaned / RNNOISE_SCALE;
        }
        probability
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::level::rms;

    /// A rumble like that of a fan: white noise through a one-pole
    /// low-pass, at about -26 dB.
    fn rumble_block(state: &mut u32, low_pass: &mut f32) -> [f32; FRAME_SIZE] {
        let mut block = [0.0; FRAME_SIZE];
        for sample in &mut block {
            *state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            let white = (*state >> 8) as f32 / 8_388_608.0 - 1.0;
            *low_pass += 0.05 * (white - *low_pass);
            *sample = *low_pass * 0.5;
        }
        block
    }

    /// Measured when this was written: after the first second the rumble
    /// comes out at 0.1 to 0.7 percent of its level, and the speech
    /// probability stays below 0.01. White noise up to 24 kHz is another
    /// matter: RNNoise takes only a third off it.
    #[test]
    fn steady_noise_is_suppressed() {
        let mut denoiser = Denoiser::new();
        let mut state = 7;
        let mut low_pass = 0.0;
        let mut input_level = 0.0;
        let mut output_level = 0.0;
        let mut speech = 0.0;
        for index in 0..300 {
            let mut block = rumble_block(&mut state, &mut low_pass);
            let before = rms(&block);
            let probability = denoiser.process(&mut block);
            assert!((0.0..=1.0).contains(&probability));
            assert!(block.iter().all(|sample| sample.is_finite()));
            // Let the suppressor settle for a second.
            if index >= 100 {
                input_level += before;
                output_level += rms(&block);
                speech += probability;
            }
        }
        assert!(
            input_level / 200.0 > 0.02,
            "the rumble is at {}",
            input_level / 200.0
        );
        assert!(
            output_level < input_level * 0.05,
            "noise went from {input_level} to {output_level}"
        );
        assert!(
            speech / 200.0 < 0.1,
            "mean speech probability {}",
            speech / 200.0
        );
    }

    #[test]
    fn silence_stays_silent() {
        let mut denoiser = Denoiser::new();
        for _ in 0..10 {
            let mut block = [0.0; FRAME_SIZE];
            denoiser.process(&mut block);
            assert!(rms(&block) < 1e-6);
        }
    }
}
