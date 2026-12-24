//! DeepFilterNet3: noise suppression by a neural network that knows speech
//! from what is as short and as loud as speech, such as typing.
//!
//! ```text
//! block -> spectrum of 20 ms -> energy of 32 bands, 96 low bins -> network -> gain of each band
//!                          \-> last 5 spectra ------------------------------> filter of each low bin -> block
//! ```
//!
//! Every band is scaled by its gain. The bins up to 4.8 kHz, where the
//! harmonics of a voice are, are made anew instead: each is a sum of itself
//! in five frames, with complex factors the network gives, which takes noise
//! out between the harmonics.
//!
//! # Where it comes from
//!
//! The network, its training and the method are the work of Hendrik Schröter
//! and others: H. Schröter, A. N. Escalante-B., T. Rosenkranz, A. Maier,
//! "DeepFilterNet: Perceptually Motivated Real-Time Speech Enhancement",
//! Interspeech 2023, and <https://github.com/Rikorose/DeepFilterNet>
//! (Copyright (c) 2021 Hendrik Schröter, MIT or Apache-2.0). The model and
//! both licences are in `model/deepfilternet3`. The code here is a
//! rewrite of its signal part; the constants of the scale, the means and
//! their starts are those the model was trained with and must not be tuned.
//! Two things are ours: the network is told that everything is louder than it
//! is, and frames without any sound teach it nothing (`features.rs` says
//! why).
//!
//! # Cost
//!
//! `docs/spikes/007-deep-filter-net.md` has what was measured. The signal
//! part allocates nothing. `tract`, which runs the network, allocates the
//! tensors between the operations of the model and frees them within the
//! same block; `tests/no_alloc.rs` holds it to that.

mod features;
mod filter;
mod network;
mod spectrum;

use realfft::num_complex::Complex32;

use self::features::Features;
use self::filter::{FrameHistory, LOOKAHEAD};
use self::network::Network;
use self::spectrum::{BINS, Spectrum};
use crate::constants::FRAME_SIZE;
pub use crate::denoise::DELAY;
use crate::denoise::DELAY_BLOCKS;

/// Half a window and the frames the network looks ahead.
const _: () = assert!(DELAY_BLOCKS == 1 + LOOKAHEAD);

/// Why the network could not be built or run.
#[derive(Debug, thiserror::Error)]
pub enum DeepFilterError {
    /// The model could not be read or run.
    #[error("the network: {0}")]
    Network(String),
    /// The transform refused a frame.
    #[error("the transform: {0}")]
    Transform(#[from] realfft::FftError),
}

/// The suppressor. See the [module documentation](self).
pub struct DeepFilter {
    spectrum: Spectrum,
    features: Features,
    network: Network,
    history: FrameHistory,
    frame: Box<[Complex32; BINS]>,
}

impl core::fmt::Debug for DeepFilter {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("DeepFilter").finish_non_exhaustive()
    }
}

impl DeepFilter {
    /// Reads the model that is built into the program and makes it ready to
    /// run: work for a thread that nobody waits for.
    pub fn new() -> Result<Self, DeepFilterError> {
        Ok(Self {
            spectrum: Spectrum::new(),
            features: Features::new(),
            network: Network::new().map_err(|error| network_error(&error))?,
            history: FrameHistory::new(),
            frame: Box::new([Complex32::ZERO; BINS]),
        })
    }

    /// Forgets the sound it holds: the next block starts from silence. What
    /// it learned of the noise and of the voice stays.
    pub fn forget_sound(&mut self) {
        self.spectrum.clear();
        self.history.clear();
    }

    /// Takes one block and gives back the one of [`DELAY`] samples ago,
    /// cleaned. Returns the signal-to-noise ratio the network hears around
    /// the block it gives back, in dB between -15 and 35.
    pub fn process(&mut self, block: &mut [f32; FRAME_SIZE]) -> Result<f32, DeepFilterError> {
        self.spectrum.analyse(block, &mut self.frame)?;
        self.features.update(&self.frame);
        self.history.push(&self.frame);
        let verdict = self
            .network
            .run(&self.features.erb, &self.features.complex)
            .map_err(|error| network_error(&error))?;
        self.frame.copy_from_slice(self.history.current());
        self.features.apply_gains(verdict.gains, &mut self.frame);
        self.history.filter(verdict.coefficients, &mut self.frame);
        let local_snr_db = verdict.local_snr_db;
        self.spectrum.synthesize(&mut self.frame, block)?;
        Ok(local_snr_db)
    }
}

fn network_error(error: &tract_onnx::prelude::TractError) -> DeepFilterError {
    DeepFilterError::Network(format!("{error:#}"))
}
