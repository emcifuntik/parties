//! Synthetic sound for the voice tests: a tone for a virtual microphone,
//! and how much of a tone a virtual pair of speakers played.
//!
//! No test compares samples: between the microphone and the speakers lie
//! a lossy codec, a jitter buffer and two clocks. What survives all of
//! them is the energy at the frequency that was sent, so that is what is
//! measured.

use core::f64::consts::TAU;

/// The rate of the virtual devices.
pub const RATE: f64 = 48_000.0;

/// The amplitude of the test tones: loud enough to open the gate, far
/// from clipping.
pub const TONE_AMPLITUDE: f32 = 0.3;

/// An amplitude at a tone's frequency above which the tone was played.
/// A tone of [`TONE_AMPLITUDE`] comes out of the mixer at about twice
/// that, even with gaps: this is a tenth of it.
pub const HEARD: f64 = 0.05;

/// An amplitude below which there is nothing at a frequency: what the
/// codec leaves next to a tone is far below it.
pub const SILENT: f64 = 0.01;

/// `seconds` of a sine of `hz`, mono at 48 kHz.
pub fn tone(hz: f64, seconds: f64) -> Vec<f32> {
    let samples = (seconds * RATE) as usize;
    (0..samples)
        .map(|n| (f64::from(TONE_AMPLITUDE) * (TAU * hz * n as f64 / RATE).sin()) as f32)
        .collect()
}

/// The amplitude of the component of `hz` in what was played: interleaved
/// stereo at 48 kHz, of which the left channel is read. 0 for nothing.
///
/// It is the correlation with a sine and a cosine of that frequency over
/// the whole block, which is one bin of a Fourier transform. A tone that
/// runs through the block gives its amplitude; one that runs through half
/// of it gives half.
pub fn amplitude(stereo: &[f32], hz: f64) -> f64 {
    let frames = stereo.len() / 2;
    if frames == 0 {
        return 0.0;
    }
    let (mut sine, mut cosine) = (0.0_f64, 0.0_f64);
    for (n, frame) in stereo.chunks_exact(2).enumerate() {
        let phase = TAU * hz * n as f64 / RATE;
        let sample = f64::from(frame[0]);
        sine += sample * phase.sin();
        cosine += sample * phase.cos();
    }
    2.0 * sine.hypot(cosine) / frames as f64
}

/// The largest sample of what was played: 0 when nothing at all was.
pub fn peak(stereo: &[f32]) -> f32 {
    stereo
        .iter()
        .fold(0.0, |peak, sample| peak.max(sample.abs()))
}
