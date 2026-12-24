//! The gate: voice activity by level and by the verdict of the noise
//! suppressor, with a sensitivity and a hold.
//!
//! The gate looks at one 10 ms block after noise suppression. A block at or
//! above the threshold that is speech opens the gate and arms the hold; while
//! the suppressor gives no verdict every such block counts as speech. Any other
//! block keeps the gate open while the hold lasts, 30 blocks or 300 ms; after
//! that the gate is closed until a block reaches the threshold again.
//!
//! The threshold is a position on the input meter
//! ([`InputLevel::meter`](crate::level::InputLevel::meter)): 0 is -60 dB,
//! 1 is 0 dB. The settings page draws the threshold on the meter it shows.

use crate::constants::perceptual_to_rms;

/// How many 10 ms blocks the gate stays open after the last loud block
/// of speech: 300 ms.
pub const VAD_HOLD_FRAMES: u32 = 30;

/// The threshold of a new gate, as a meter position: -34.2 dB. A client sets
/// the one of its settings (`parties_store`), -54 dB when nobody changed it.
pub const DEFAULT_VAD_THRESHOLD: f32 = 0.43;

/// What the gate decided for one block.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GateDecision {
    /// The block is transmitted.
    Open {
        /// The block was the last one the hold carried: unless the next
        /// block reaches the threshold, the talkspurt ends here.
        hold_expired: bool,
    },
    /// The block is not transmitted.
    Closed,
}

impl GateDecision {
    /// Whether the block is transmitted.
    #[must_use]
    pub const fn is_open(self) -> bool {
        matches!(self, Self::Open { .. })
    }
}

/// The gate of the capture chain.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct VoiceGate {
    enabled: bool,
    threshold: f32,
    hold_frames: u32,
}

impl Default for VoiceGate {
    fn default() -> Self {
        Self::new()
    }
}

impl VoiceGate {
    /// A gate that is enabled, with the default threshold.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            enabled: true,
            threshold: DEFAULT_VAD_THRESHOLD,
            hold_frames: 0,
        }
    }

    /// Turns voice activation on or off. While it is off every block is
    /// transmitted.
    pub fn set_enabled(&mut self, enabled: bool) {
        self.enabled = enabled;
    }

    /// Whether voice activation is on.
    #[must_use]
    pub const fn enabled(&self) -> bool {
        self.enabled
    }

    /// Sets the threshold as a meter position between 0 and 1. A value that is
    /// not a number is ignored.
    pub fn set_threshold(&mut self, position: f32) {
        if !position.is_nan() {
            self.threshold = position.clamp(0.0, 1.0);
        }
    }

    /// The threshold as a meter position.
    #[must_use]
    pub const fn threshold(&self) -> f32 {
        self.threshold
    }

    /// Whether a block with this root mean square reaches the threshold.
    #[must_use]
    pub fn is_loud(&self, rms: f32) -> bool {
        rms >= perceptual_to_rms(self.threshold)
    }

    /// Decides for a block with this root mean square. `speech` is what the
    /// noise suppressor said of it, or `None` when it said nothing: the
    /// level alone decides then.
    pub fn decide(&mut self, rms: f32, speech: Option<bool>) -> GateDecision {
        if !self.enabled {
            return GateDecision::Open {
                hold_expired: false,
            };
        }
        if self.is_loud(rms) && speech.unwrap_or(true) {
            self.hold_frames = VAD_HOLD_FRAMES;
            GateDecision::Open {
                hold_expired: false,
            }
        } else if self.hold_frames > 0 {
            self.hold_frames -= 1;
            GateDecision::Open {
                hold_expired: self.hold_frames == 0,
            }
        } else {
            GateDecision::Closed
        }
    }

    /// Forgets the hold: the next quiet block is not transmitted. Used when
    /// the microphone is muted.
    pub fn reset(&mut self) {
        self.hold_frames = 0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LOUD: f32 = 0.1;
    const QUIET: f32 = 0.001;

    #[test]
    fn the_default_threshold_is_at_minus_thirty_four_decibels() {
        let rms = perceptual_to_rms(DEFAULT_VAD_THRESHOLD);
        let db = 20.0 * rms.log10();
        assert!((db + 34.2).abs() < 0.01, "{db} dB");
    }

    #[test]
    fn a_quiet_microphone_never_opens_the_gate() {
        let mut gate = VoiceGate::new();
        for _ in 0..100 {
            assert_eq!(gate.decide(QUIET, None), GateDecision::Closed);
        }
    }

    #[test]
    fn the_gate_holds_for_thirty_blocks_after_the_last_loud_one() {
        let mut gate = VoiceGate::new();
        assert!(gate.decide(LOUD, None).is_open());
        for block in 1..=VAD_HOLD_FRAMES {
            assert_eq!(
                gate.decide(QUIET, None),
                GateDecision::Open {
                    hold_expired: block == VAD_HOLD_FRAMES
                },
                "block {block} of the hold"
            );
        }
        assert_eq!(gate.decide(QUIET, None), GateDecision::Closed);
        assert_eq!(gate.decide(QUIET, None), GateDecision::Closed);
    }

    #[test]
    fn a_loud_block_rearms_the_hold() {
        let mut gate = VoiceGate::new();
        gate.decide(LOUD, None);
        for _ in 0..VAD_HOLD_FRAMES - 1 {
            assert!(gate.decide(QUIET, None).is_open());
        }
        assert!(gate.decide(LOUD, None).is_open());
        for _ in 0..VAD_HOLD_FRAMES {
            assert!(gate.decide(QUIET, None).is_open());
        }
        assert_eq!(gate.decide(QUIET, None), GateDecision::Closed);
    }

    #[test]
    fn a_block_exactly_at_the_threshold_opens_the_gate() {
        let mut gate = VoiceGate::new();
        let threshold = perceptual_to_rms(gate.threshold());
        assert!(gate.decide(threshold, None).is_open());
        let mut gate = VoiceGate::new();
        assert_eq!(gate.decide(threshold * 0.999, None), GateDecision::Closed);
    }

    #[test]
    fn a_loud_block_that_is_not_speech_does_not_open_the_gate_or_hold_it() {
        let mut gate = VoiceGate::new();
        for _ in 0..100 {
            assert_eq!(gate.decide(LOUD, Some(false)), GateDecision::Closed);
        }
        assert!(gate.decide(LOUD, Some(true)).is_open());
        for _ in 0..VAD_HOLD_FRAMES {
            assert!(gate.decide(LOUD, Some(false)).is_open());
        }
        assert_eq!(gate.decide(LOUD, Some(false)), GateDecision::Closed);
        // Speech below the threshold is not enough either.
        assert_eq!(gate.decide(QUIET, Some(true)), GateDecision::Closed);
    }

    #[test]
    fn a_disabled_gate_transmits_everything() {
        let mut gate = VoiceGate::new();
        gate.set_enabled(false);
        for _ in 0..100 {
            assert_eq!(
                gate.decide(0.0, None),
                GateDecision::Open {
                    hold_expired: false
                }
            );
        }
    }

    #[test]
    fn a_threshold_of_zero_is_always_open_and_bad_values_are_refused() {
        let mut gate = VoiceGate::new();
        gate.set_threshold(0.0);
        assert!(gate.decide(0.0, None).is_open());
        gate.set_threshold(f32::NAN);
        assert_eq!(gate.threshold(), 0.0);
        gate.set_threshold(7.0);
        assert_eq!(gate.threshold(), 1.0);
        // A level that is not a number never opens the gate.
        gate.reset();
        assert_eq!(gate.decide(f32::NAN, None), GateDecision::Closed);
    }

    #[test]
    fn reset_drops_the_hold() {
        let mut gate = VoiceGate::new();
        gate.decide(LOUD, None);
        gate.reset();
        assert_eq!(gate.decide(QUIET, None), GateDecision::Closed);
    }
}
