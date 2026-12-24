//! What the overlay says of the microphone of the user.

use parties_core::VoiceDiagnostics;
use parties_core::audio::{Dropouts, SuppressionState};

use super::super::super::source::Sources;
use super::{known, on_off};
use crate::l10n::decimal;
use crate::model::{Reading, ReadingGroup};
use crate::msg;

/// The microphone is one for all sessions; it runs while the user is
/// `in_room`. `voice` is what the session sent, `lost` puts dropouts into
/// words.
pub(super) fn readings(
    sources: &Sources,
    in_room: bool,
    voice: Option<VoiceDiagnostics>,
    lost: &dyn Fn(Dropouts) -> String,
) -> ReadingGroup {
    let sample = sources.diagnostics.latest.as_deref().filter(|_| in_room);
    let levels = sample.map(|sample| sample.levels);
    let packets = |count: u64| msg::reading_packet_count(count);
    ReadingGroup::new("microphone", msg::readings_microphone())
        // A position between -60 dB and 0 dB, as the meter of the Voice
        // and audio page has it.
        .with(known("level", msg::reading_level(), levels, |levels| {
            msg::common_decibels(decimal(
                f64::from(-60.0 + 60.0 * levels.input.clamp(0.0, 1.0)),
                0,
            ))
        }))
        .with(known("gate", msg::reading_gate(), levels, |levels| {
            if levels.gate_open {
                msg::reading_gate_open()
            } else {
                msg::reading_gate_closed()
            }
            .to_owned()
        }))
        .with(known("sent", msg::reading_sent(), voice, |voice| {
            packets(voice.sent)
        }))
        .with(known(
            "overruns",
            msg::reading_overruns(),
            sample.map(|sample| sample.playout.dropouts),
            |dropouts| lost(dropouts.capture),
        ))
        .with(known("unsent", msg::reading_not_sent(), voice, |voice| {
            packets(
                voice
                    .gate_dropped
                    .saturating_add(voice.evicted)
                    .saturating_add(voice.send_failed)
                    .saturating_add(voice.stale)
                    .saturating_add(voice.withheld),
            )
        }))
        .with(Reading::new(
            "echo",
            msg::reading_echo_cancellation(),
            on_off(sources.audio.settings.echo_cancellation),
        ))
        .with(Reading::maybe(
            "denoise",
            msg::reading_noise_suppression(),
            suppression(
                sources.audio.settings.noise_suppression,
                sample.map(|sample| sample.playout.suppression),
            ),
        ))
}

/// What noise suppression does, not only whether it is switched on: a user
/// whose typing is heard finds the reason here. `None` while it is on and there
/// is no sample.
fn suppression(switched_on: bool, state: Option<SuppressionState>) -> Option<String> {
    if !switched_on {
        return Some(msg::reading_off().to_owned());
    }
    let words = match state? {
        SuppressionState::Working => msg::reading_on(),
        SuppressionState::TooSlow => msg::reading_too_slow(),
        // It is being loaded, could not be, or no microphone was heard yet.
        SuppressionState::Off | SuppressionState::Starting | SuppressionState::Failed => {
            msg::reading_not_loaded()
        }
    };
    Some(words.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn suppression_that_does_not_work_is_not_said_to_be_on() {
        let on = |state| suppression(true, Some(state)).expect("words");
        assert_eq!(on(SuppressionState::Working), "on");
        assert_eq!(on(SuppressionState::TooSlow), "too slow for this computer");
        for not_there in [
            SuppressionState::Off,
            SuppressionState::Starting,
            SuppressionState::Failed,
        ] {
            assert_eq!(on(not_there), "not loaded");
        }
        let off = suppression(false, Some(SuppressionState::Working));
        assert_eq!(off.as_deref(), Some("off"));
    }
}
