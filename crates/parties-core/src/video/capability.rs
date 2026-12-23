//! Which codecs this client tells a room it decodes, when a codec depends
//! on the hardware: pure logic, with time as an argument
//! (`docs/architecture/08-client-design.md` section 5.3).
//!
//! The software decoders of `parties-encdec` take AV1 and H.264 on every
//! machine; H.265 is decoded only where a hardware decoder can be made
//! (NVDEC, AMF, Media Foundation). Such a codec is **governed**: it is
//! told to a room only while [`HardwareCodecs`] says it is available.
//!
//! ```text
//!  Unknown ──probe──▶ Probing ──yes──▶ Available ──a stream cannot be decoded──▶ Withdrawn
//!                        │                ▲                                       │ after the wait
//!                        no               └──────────── yes ── Probing ◀──────────┘
//!                        ▼                                         │ no: withdrawn again
//!                      Absent                                      ▼
//!                                           Retired, after MAX_HARDWARE_CODEC_WITHDRAWALS
//! ```
//!
//! - **Found, not assumed.** A governed codec is unknown until a probe has
//!   made a hardware decoder of it
//!   ([`Registry::probe_hardware_decoder`](parties_encdec::Registry::probe_hardware_decoder)).
//!   Making a host probes nothing: the first probe runs when a session of
//!   the engine is first in a voice room, which is when a room is first
//!   told what this client decodes. A probe that finds nothing leaves the
//!   codec out for the rest of the run.
//! - **Withdrawn when it fails.** A watched stream of a governed codec for
//!   which no decoder can be made any more (the device was lost, the
//!   decoder's sessions are used up by other streams, the driver refuses
//!   the stream) withdraws the codec: the rooms are told again without it,
//!   and their publishers switch.
//! - **No flapping.** A withdrawn codec is probed again only after
//!   [`HARDWARE_CODEC_RETRY`], a wait that doubles with each withdrawal,
//!   and after [`MAX_HARDWARE_CODEC_WITHDRAWALS`] withdrawals it stays out
//!   for the rest of the run. So a codec comes back at most twice a run,
//!   and the earliest comeback is a minute after it went.

use core::time::Duration;
use std::time::Instant;

use parties_encdec::{Codec, CodecSet};

/// How long a withdrawn codec stays out before it is probed again: one
/// minute after the first withdrawal, doubled after each further one.
pub const HARDWARE_CODEC_RETRY: Duration = Duration::from_secs(60);

/// How many times a codec may be withdrawn in one run. After the last it
/// is not told to a room again until the client starts anew.
pub const MAX_HARDWARE_CODEC_WITHDRAWALS: u32 = 3;

/// Where a governed codec stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CodecState {
    /// Not probed yet.
    Unknown,
    /// A probe runs. `withdrawals` were made before it.
    Probing { withdrawals: u32 },
    /// A hardware decoder can be made: the codec is told to rooms.
    Available { withdrawals: u32 },
    /// The first probe found no hardware decoder: out for the run.
    Absent,
    /// Withdrawn after a stream could not be decoded; probed again from
    /// `until` on.
    Withdrawn { until: Instant, withdrawals: u32 },
    /// Withdrawn as often as it may be: out for the run.
    Retired,
}

/// The governed codecs of a host and where each stands. See the
/// [module documentation](self).
#[derive(Clone, Debug)]
pub(crate) struct HardwareCodecs {
    governed: CodecSet,
    states: [CodecState; Codec::ALL.len()],
}

/// The position of a codec in [`Codec::ALL`].
fn index(codec: Codec) -> usize {
    Codec::ALL
        .iter()
        .position(|known| *known == codec)
        .unwrap_or_default()
}

impl HardwareCodecs {
    /// `governed` are the codecs that are told only while a hardware
    /// decoder of them can be made.
    pub(crate) const fn new(governed: CodecSet) -> Self {
        Self {
            governed,
            states: [CodecState::Unknown; Codec::ALL.len()],
        }
    }

    /// The governed codecs.
    pub(crate) const fn governed(&self) -> CodecSet {
        self.governed
    }

    /// Where `codec` stands; `None` for a codec that is not governed.
    #[cfg(test)]
    pub(crate) fn state(&self, codec: Codec) -> Option<CodecState> {
        self.governed
            .contains(codec)
            .then(|| self.states[index(codec)])
    }

    /// The governed codecs that are available now.
    pub(crate) fn offered(&self) -> CodecSet {
        self.governed
            .iter()
            .filter(|codec| matches!(self.states[index(*codec)], CodecState::Available { .. }))
            .collect()
    }

    /// The codecs to probe now: those never probed, and those whose wait
    /// after a withdrawal is over. They are marked as probing, so that
    /// each is probed once at a time; the caller reports with
    /// [`probed`](Self::probed).
    pub(crate) fn due(&mut self, now: Instant) -> CodecSet {
        let mut due = CodecSet::EMPTY;
        for codec in self.governed.iter() {
            let state = &mut self.states[index(codec)];
            let withdrawals = match *state {
                CodecState::Unknown => 0,
                CodecState::Withdrawn { until, withdrawals } if now >= until => withdrawals,
                _ => continue,
            };
            *state = CodecState::Probing { withdrawals };
            due = due.with(codec);
        }
        due
    }

    /// A probe of `codec` ended: `found` when it made a hardware decoder.
    /// Returns whether the offered codecs changed.
    pub(crate) fn probed(&mut self, codec: Codec, found: bool, now: Instant) -> bool {
        if !self.governed.contains(codec) {
            return false;
        }
        let state = &mut self.states[index(codec)];
        let CodecState::Probing { withdrawals } = *state else {
            return false;
        };
        *state = match (found, withdrawals) {
            (true, withdrawals) => CodecState::Available { withdrawals },
            (false, 0) => CodecState::Absent,
            // It was there once and is not now: as another withdrawal.
            (false, withdrawals) => Self::after_withdrawal(withdrawals, now),
        };
        found
    }

    /// A stream of `codec` cannot be decoded any more. Returns whether the
    /// offered codecs changed: only an available codec is withdrawn.
    pub(crate) fn withdraw(&mut self, codec: Codec, now: Instant) -> bool {
        if !self.governed.contains(codec) {
            return false;
        }
        let state = &mut self.states[index(codec)];
        let CodecState::Available { withdrawals } = *state else {
            return false;
        };
        *state = Self::after_withdrawal(withdrawals, now);
        true
    }

    /// The state after withdrawal number `before + 1`.
    fn after_withdrawal(before: u32, now: Instant) -> CodecState {
        let withdrawals = before.saturating_add(1);
        if withdrawals >= MAX_HARDWARE_CODEC_WITHDRAWALS {
            return CodecState::Retired;
        }
        let wait = HARDWARE_CODEC_RETRY.saturating_mul(1 << (withdrawals - 1).min(16));
        CodecState::Withdrawn {
            until: now + wait,
            withdrawals,
        }
    }
}

/// What a session tells its room it decodes: `announced` as the caller
/// gave it, with every governed codec in it exactly when it is offered.
pub(crate) fn adjusted(announced: CodecSet, governed: CodecSet, offered: CodecSet) -> CodecSet {
    governed
        .iter()
        .fold(announced, |set, codec| match offered.contains(codec) {
            true => set.with(codec),
            false => set.without(codec),
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    const H265: CodecSet = CodecSet::of(Codec::H265);

    fn available(codecs: &mut HardwareCodecs, now: Instant) {
        assert_eq!(codecs.due(now), H265);
        assert!(codecs.probed(Codec::H265, true, now));
        assert_eq!(codecs.offered(), H265);
    }

    #[test]
    fn a_codec_is_offered_only_once_a_probe_found_it() {
        let now = Instant::now();
        let mut codecs = HardwareCodecs::new(H265);
        assert_eq!(codecs.offered(), CodecSet::EMPTY, "unknown: not told");
        assert_eq!(codecs.due(now), H265);
        // Probed once at a time.
        assert_eq!(codecs.due(now), CodecSet::EMPTY);
        assert_eq!(codecs.offered(), CodecSet::EMPTY, "probing: not told");
        assert!(codecs.probed(Codec::H265, true, now));
        assert_eq!(codecs.offered(), H265);
        assert_eq!(codecs.due(now + Duration::from_secs(3600)), CodecSet::EMPTY);

        // A probe that finds nothing leaves it out for the run.
        let mut absent = HardwareCodecs::new(H265);
        absent.due(now);
        assert!(!absent.probed(Codec::H265, false, now));
        assert_eq!(absent.state(Codec::H265), Some(CodecState::Absent));
        assert_eq!(
            absent.due(now + Duration::from_secs(86_400)),
            CodecSet::EMPTY
        );

        // A host that governs nothing probes nothing.
        let mut none = HardwareCodecs::new(CodecSet::EMPTY);
        assert_eq!(none.due(now), CodecSet::EMPTY);
        assert!(!none.probed(Codec::H265, true, now));
        assert_eq!(none.state(Codec::H265), None);
    }

    #[test]
    fn a_withdrawn_codec_comes_back_at_most_twice_with_growing_waits() {
        let start = Instant::now();
        let mut codecs = HardwareCodecs::new(H265);
        available(&mut codecs, start);
        // Only an available codec is withdrawn; a codec that is not
        // governed never is.
        assert!(!codecs.withdraw(Codec::Av1, start));
        assert!(codecs.withdraw(Codec::H265, start));
        assert!(!codecs.withdraw(Codec::H265, start), "withdrawn already");
        assert_eq!(codecs.offered(), CodecSet::EMPTY);

        // The first wait is a minute.
        let mut now = start + HARDWARE_CODEC_RETRY - Duration::from_millis(1);
        assert_eq!(codecs.due(now), CodecSet::EMPTY);
        now += Duration::from_millis(1);
        available(&mut codecs, now);

        // The second is two.
        assert!(codecs.withdraw(Codec::H265, now));
        assert_eq!(
            codecs.due(now + HARDWARE_CODEC_RETRY * 2 - Duration::from_millis(1)),
            CodecSet::EMPTY
        );
        now += HARDWARE_CODEC_RETRY * 2;
        available(&mut codecs, now);

        // The third withdrawal is the last: out for the run.
        assert!(codecs.withdraw(Codec::H265, now));
        assert_eq!(codecs.state(Codec::H265), Some(CodecState::Retired));
        assert_eq!(
            codecs.due(now + Duration::from_secs(86_400)),
            CodecSet::EMPTY
        );
        assert_eq!(codecs.offered(), CodecSet::EMPTY);
    }

    #[test]
    fn a_comeback_probe_that_fails_counts_as_a_withdrawal() {
        let start = Instant::now();
        let mut codecs = HardwareCodecs::new(H265);
        available(&mut codecs, start);
        assert!(codecs.withdraw(Codec::H265, start));
        let mut now = start + HARDWARE_CODEC_RETRY;
        assert_eq!(codecs.due(now), H265);
        assert!(!codecs.probed(Codec::H265, false, now));
        assert_eq!(
            codecs.state(Codec::H265),
            Some(CodecState::Withdrawn {
                until: now + HARDWARE_CODEC_RETRY * 2,
                withdrawals: 2
            })
        );
        now += HARDWARE_CODEC_RETRY * 2;
        assert_eq!(codecs.due(now), H265);
        assert!(!codecs.probed(Codec::H265, false, now));
        assert_eq!(codecs.state(Codec::H265), Some(CodecState::Retired));
        // A late answer to a probe nobody waits for changes nothing.
        assert!(!codecs.probed(Codec::H265, true, now));
        assert_eq!(codecs.offered(), CodecSet::EMPTY);
    }

    #[test]
    fn a_session_tells_governed_codecs_as_offered_and_the_rest_as_given() {
        let given = CodecSet::of(Codec::Av1).with(Codec::H264);
        assert_eq!(adjusted(given, H265, H265), CodecSet::ALL);
        assert_eq!(adjusted(CodecSet::ALL, H265, CodecSet::EMPTY), given);
        // What is not governed stays as the caller gave it.
        assert_eq!(
            adjusted(CodecSet::of(Codec::H264), H265, CodecSet::EMPTY),
            CodecSet::of(Codec::H264)
        );
        assert_eq!(adjusted(given, CodecSet::EMPTY, H265), given);
    }
}
