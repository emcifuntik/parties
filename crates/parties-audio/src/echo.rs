//! The hook for echo cancellation. It does nothing yet.
//!
//! Echo cancellation is gated on a listening test (decision D-16 in
//! `docs/rust-rewrite/12-decisions.md`) and is not part of this pass. What
//! is here is the place it plugs into, with the calls of the C++
//! `EchoCanceller` (`client/include/client/echo_canceller.h`): the capture
//! chain hands it every 10 ms block before anything else, and the playback
//! chain hands it what goes to the speakers, after the mix and the
//! limiter.
//!
//! Both chains run on the audio worker, so one canceller serves both
//! without the lock-free reference queue the C++ needed between its two
//! device callbacks.

use crate::constants::FRAME_SIZE;

/// An acoustic echo canceller for the mono microphone, fed with the stereo
/// signal the client plays.
pub trait EchoCanceller: Send {
    /// Takes one 10 ms block of the microphone and removes the echo of the
    /// far end from it in place (`process_capture`). Returns whether a
    /// time-aligned reference was available. It is called for every block,
    /// muted or not, so that the canceller keeps its timing and keeps
    /// adapting.
    fn process_capture(&mut self, block: &mut [f32; FRAME_SIZE]) -> bool;

    /// Takes what was just rendered for the speakers: interleaved stereo at
    /// 48 kHz, after the mix and the limiter (`push_playback`).
    fn push_far_end(&mut self, stereo: &[f32]);

    /// Drops queued timing after a device restart or another break in the
    /// stream (`request_reset`). What the canceller has learned about the
    /// room may stay.
    fn reset(&mut self);
}

/// The canceller of this pass: none. The microphone passes unchanged.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct NoEchoCanceller;

impl EchoCanceller for NoEchoCanceller {
    fn process_capture(&mut self, _block: &mut [f32; FRAME_SIZE]) -> bool {
        false
    }

    fn push_far_end(&mut self, _stereo: &[f32]) {}

    fn reset(&mut self) {}
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_hook_leaves_the_microphone_alone() {
        let mut echo = NoEchoCanceller;
        let mut block = [0.25; FRAME_SIZE];
        assert!(!echo.process_capture(&mut block));
        echo.push_far_end(&[0.5; 960]);
        echo.reset();
        assert_eq!(block, [0.25; FRAME_SIZE]);
    }
}
