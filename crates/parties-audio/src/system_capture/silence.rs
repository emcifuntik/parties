//! When there is nothing to hear: pure.
//!
//! The sender of a share's sound must be able to stop sending while nothing
//! plays. The process-loopback device does not tell: while no process of
//! the scope plays, it goes on delivering packets at its usual pace, and
//! does not flag them as silent.
//!
//! Seen on Windows 11 build 26200 (2026-11-16), capturing the tree of a
//! process that plays nothing, for one second: 99 packets of 480 frames
//! (10 ms each), none with `AUDCLNT_BUFFERFLAGS_SILENT`, every one below
//! [`SILENCE_PEAK`]. (The ordinary loopback of an endpoint is known to
//! deliver nothing while nothing plays; process loopback was not seen to.)
//! So neither "no packets" nor the flag can be relied on, and the module
//! decides by what the packets hold:
//!
//! - A block is **quiet** when the device flagged its packet as silent, or
//!   when no sample of it reaches [`SILENCE_PEAK`].
//! - The capture starts **silent**. The first block that is not quiet makes
//!   it audible.
//! - While audible, quiet blocks are still delivered, until
//!   [`SILENCE_HOLD_FRAMES`] of them came in a row: pauses inside what
//!   plays do not cut the stream, and what the sink saw last before a
//!   silence is quiet, so nothing clicks when the sound returns.
//! - Then the capture is silent again: it is said once
//!   ([`GateStep::WithholdAndReport`]) and quiet blocks are withheld until
//!   a block is not quiet.
//!
//! Time in which the device delivers no packet at all counts as quiet
//! frames too ([`SilenceGate::idle`]), so a device that does stay mute is
//! handled the same way.

/// The peak below which a block has nothing to hear: -80 dB of full scale.
/// Dither and the noise of a paused player stay below it; nothing that can
/// be heard at a sane volume does.
pub const SILENCE_PEAK: f32 = 1.0e-4;

/// How many quiet frames in a row are still delivered before the capture
/// counts as silent: one second at 48 kHz.
pub const SILENCE_HOLD_FRAMES: u64 = 48_000;

/// Whether no sample of `samples` reaches [`SILENCE_PEAK`].
#[must_use]
pub fn is_quiet(samples: &[f32]) -> bool {
    samples.iter().all(|sample| sample.abs() < SILENCE_PEAK)
}

/// What to do with a block.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GateStep {
    /// Give it to the sink.
    Deliver,
    /// Keep it from the sink: the capture is silent.
    Withhold,
    /// Keep it from the sink, and tell the owner that the capture became
    /// silent with it.
    WithholdAndReport,
}

/// Decides, block by block, whether the capture has something to hear.
#[derive(Clone, Copy, Debug)]
pub struct SilenceGate {
    audible: bool,
    /// Quiet frames in a row since the last block that was not quiet.
    quiet_frames: u64,
}

impl SilenceGate {
    /// A gate that has heard nothing yet.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            audible: false,
            quiet_frames: 0,
        }
    }

    /// Whether the capture has nothing to hear now.
    #[must_use]
    pub const fn is_silent(&self) -> bool {
        !self.audible
    }

    /// Takes a block of `frames` frames that is quiet or not.
    pub const fn block(&mut self, frames: usize, quiet: bool) -> GateStep {
        if !quiet {
            self.audible = true;
            self.quiet_frames = 0;
            return GateStep::Deliver;
        }
        if !self.audible {
            return GateStep::Withhold;
        }
        self.quiet_frames = self.quiet_frames.saturating_add(frames as u64);
        if self.quiet_frames <= SILENCE_HOLD_FRAMES {
            GateStep::Deliver
        } else {
            self.audible = false;
            self.quiet_frames = 0;
            GateStep::WithholdAndReport
        }
    }

    /// Takes time in which the device delivered nothing, as the frames it
    /// would have held. `true` when the capture became silent with it.
    pub const fn idle(&mut self, frames: u64) -> bool {
        if !self.audible {
            return false;
        }
        self.quiet_frames = self.quiet_frames.saturating_add(frames);
        if self.quiet_frames <= SILENCE_HOLD_FRAMES {
            false
        } else {
            self.audible = false;
            self.quiet_frames = 0;
            true
        }
    }
}

impl Default for SilenceGate {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Ten milliseconds, the size of a packet of the device.
    const BLOCK: usize = 480;

    #[test]
    fn quiet_is_judged_by_the_peak() {
        assert!(is_quiet(&[]));
        assert!(is_quiet(&[0.0; 16]));
        assert!(is_quiet(&[SILENCE_PEAK * 0.5, -SILENCE_PEAK * 0.5]));
        assert!(!is_quiet(&[0.0, 0.0, SILENCE_PEAK, 0.0]));
        assert!(!is_quiet(&[0.0, -0.5]));
    }

    #[test]
    fn silence_before_the_first_sound_is_withheld_without_a_report() {
        let mut gate = SilenceGate::new();
        assert!(gate.is_silent());
        for _ in 0..1_000 {
            assert_eq!(gate.block(BLOCK, true), GateStep::Withhold);
        }
        assert!(!gate.idle(1_000_000));
        assert!(gate.is_silent());
    }

    #[test]
    fn sound_opens_the_gate_at_once() {
        let mut gate = SilenceGate::new();
        assert_eq!(gate.block(BLOCK, false), GateStep::Deliver);
        assert!(!gate.is_silent());
    }

    #[test]
    fn a_hold_of_quiet_is_delivered_then_silence_is_reported_once() {
        let mut gate = SilenceGate::new();
        assert_eq!(gate.block(BLOCK, false), GateStep::Deliver);

        let held = (SILENCE_HOLD_FRAMES / BLOCK as u64) as usize;
        for _ in 0..held {
            assert_eq!(gate.block(BLOCK, true), GateStep::Deliver);
            assert!(!gate.is_silent());
        }
        assert_eq!(gate.block(BLOCK, true), GateStep::WithholdAndReport);
        assert!(gate.is_silent());
        for _ in 0..10 {
            assert_eq!(gate.block(BLOCK, true), GateStep::Withhold);
        }
    }

    #[test]
    fn a_pause_shorter_than_the_hold_does_not_cut_the_stream() {
        let mut gate = SilenceGate::new();
        let held = (SILENCE_HOLD_FRAMES / BLOCK as u64) as usize;
        for _ in 0..5 {
            assert_eq!(gate.block(BLOCK, false), GateStep::Deliver);
            for _ in 0..held {
                assert_eq!(gate.block(BLOCK, true), GateStep::Deliver);
            }
        }
        assert!(!gate.is_silent());
    }

    #[test]
    fn sound_after_silence_opens_the_gate_and_starts_a_new_hold() {
        let mut gate = SilenceGate::new();
        assert_eq!(gate.block(BLOCK, false), GateStep::Deliver);
        assert_eq!(
            gate.block(SILENCE_HOLD_FRAMES as usize + 1, true),
            GateStep::WithholdAndReport
        );
        assert_eq!(gate.block(BLOCK, false), GateStep::Deliver);
        assert_eq!(gate.block(BLOCK, true), GateStep::Deliver);
        assert!(!gate.is_silent());
    }

    #[test]
    fn time_without_packets_counts_as_quiet() {
        let mut gate = SilenceGate::new();
        assert_eq!(gate.block(BLOCK, false), GateStep::Deliver);
        // 100 ms at a time.
        let mut reports = 0;
        for _ in 0..20 {
            if gate.idle(4_800) {
                reports += 1;
            }
        }
        assert_eq!(reports, 1);
        assert!(gate.is_silent());
    }

    #[test]
    fn quiet_blocks_and_idle_time_add_up() {
        let mut gate = SilenceGate::new();
        assert_eq!(gate.block(BLOCK, false), GateStep::Deliver);
        assert!(!gate.idle(SILENCE_HOLD_FRAMES - BLOCK as u64));
        assert_eq!(gate.block(BLOCK, true), GateStep::Deliver);
        assert_eq!(gate.block(BLOCK, true), GateStep::WithholdAndReport);
    }

    #[test]
    fn counts_do_not_overflow() {
        let mut gate = SilenceGate::new();
        assert_eq!(gate.block(BLOCK, false), GateStep::Deliver);
        assert!(gate.idle(u64::MAX));
        assert_eq!(gate.block(BLOCK, false), GateStep::Deliver);
        assert_eq!(gate.block(usize::MAX, true), GateStep::WithholdAndReport);
    }
}
