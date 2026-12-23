//! The echo canceller built into this crate: AEC3, the canceller of the
//! WebRTC audio processing module, through `sonora`, a port of that
//! module to Rust (`docs/architecture/12-decisions.md`, decision D-32).
//!
//! AEC3 does what the seam leaves to a canceller ([`crate::echo`]): it
//! finds the delay between the reference and its echo by itself and
//! follows it when it changes, adapts a linear filter to the room, and
//! suppresses what the filter leaves. It works on the stereo reference as
//! it is played, in one channel while both loudspeakers play the same and
//! in two once they do not.
//!
//! # What it costs
//!
//! - **Delay**: the output is about 9 ms behind the microphone (430
//!   samples, measured in `tests/echo.rs`): the filter bank that splits
//!   48 kHz into three bands, and the regrouping of 10 ms blocks into the
//!   4 ms blocks the canceller works in.
//! - **Sound**: the microphone goes through that filter bank and a
//!   high-pass filter also while nobody speaks at the far end, and during
//!   double talk the talker in the room loses a few dB.
//! - **Memory**: built when echo cancellation is turned on, freed when it
//!   is turned off. A steady block allocates nothing; the first block of
//!   the far end in which the two loudspeakers differ does, once (the
//!   canceller rebuilds itself for two channels).
//!
//! # Floating point
//!
//! While a block is processed, `sonora` switches the processor to flush
//! subnormal numbers to zero, as WebRTC does, and switches back before it
//! returns. Only the audio worker's thread sees that, and only inside the
//! two calls.

use sonora::config::{EchoCanceller as Aec3Settings, MaxProcessingRate, Pipeline};
use sonora::{AudioProcessing, Config, StreamConfig};

use crate::constants::{FRAME_SIZE, SAMPLE_RATE};
use crate::echo::{EchoCanceller, EchoMetrics, FAR_END_BLOCK};

/// AEC3 behind the trait of the seam. See the module documentation.
pub struct Aec3Canceller {
    processing: AudioProcessing,
    left: [f32; FRAME_SIZE],
    right: [f32; FRAME_SIZE],
    /// Where the module writes the far end it was given; nobody reads it.
    unused: [[f32; FRAME_SIZE]; 2],
    cleaned: [f32; FRAME_SIZE],
}

impl core::fmt::Debug for Aec3Canceller {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("Aec3Canceller")
            .field("metrics", &self.metrics())
            .finish_non_exhaustive()
    }
}

impl Default for Aec3Canceller {
    fn default() -> Self {
        Self::new()
    }
}

impl Aec3Canceller {
    /// A canceller that has learned nothing yet. This allocates.
    #[must_use]
    pub fn new() -> Self {
        Self {
            processing: Self::build(),
            left: [0.0; FRAME_SIZE],
            right: [0.0; FRAME_SIZE],
            unused: [[0.0; FRAME_SIZE]; 2],
            cleaned: [0.0; FRAME_SIZE],
        }
    }

    /// The audio processing module with nothing but its echo canceller:
    /// noise suppression and gain are this crate's own stages.
    fn build() -> AudioProcessing {
        let config = Config {
            echo_canceller: Some(Aec3Settings::default()),
            pipeline: Pipeline {
                // The default is 32 kHz, which would cut the microphone
                // off above 16 kHz.
                maximum_internal_processing_rate: MaxProcessingRate::Rate48kHz,
                ..Pipeline::default()
            },
            ..Config::default()
        };
        AudioProcessing::builder()
            .config(config)
            .capture_config(StreamConfig::new(SAMPLE_RATE, 1))
            .render_config(StreamConfig::new(SAMPLE_RATE, 2))
            .build()
    }
}

impl EchoCanceller for Aec3Canceller {
    fn analyze_far_end(&mut self, stereo: &[f32; FAR_END_BLOCK]) {
        for (index, frame) in stereo.chunks_exact(2).enumerate() {
            self.left[index] = frame[0];
            self.right[index] = frame[1];
        }
        let [unused_left, unused_right] = &mut self.unused;
        // It refuses only formats, and these are the ones it was built
        // for.
        let _ = self
            .processing
            .process_render_f32(&[&self.left, &self.right], &mut [unused_left, unused_right]);
    }

    fn process_capture(&mut self, block: &mut [f32; FRAME_SIZE]) {
        if self
            .processing
            .process_capture_f32(&[&block[..]], &mut [&mut self.cleaned])
            .is_ok()
        {
            *block = self.cleaned;
        }
    }

    fn reset(&mut self) {
        // Another device: a canceller that starts from nothing mostly has
        // the echo down sooner than one that has to unlearn a room and a
        // delay (`tests/echo.rs`, `a_reset_starts_over`).
        self.processing = Self::build();
    }

    fn metrics(&self) -> EchoMetrics {
        let stats = self.processing.statistics();
        EchoMetrics {
            delay_ms: stats.delay_ms.and_then(|delay| u32::try_from(delay).ok()),
            erle_db: stats.echo_return_loss_enhancement.map(|erle| erle as f32),
        }
    }
}
