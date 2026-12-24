//! What the log says of sound that was lost and of noise suppression that
//! does not work.

use std::time::Instant;

use parties_audio::denoise::SuppressionState;
use parties_audio::device::Direction;
use parties_audio::diagnostics::{AudioDiagnostics, DeviceDropouts, DropoutLog};

use crate::limits::DROPOUT_LOG_INTERVAL;

/// What was read last, and what the log has yet to say of it.
#[derive(Debug)]
pub(super) struct LossLog {
    seen: DeviceDropouts,
    playback: DropoutLog,
    capture: DropoutLog,
    suppression: SuppressionState,
}

impl LossLog {
    pub(super) fn new() -> Self {
        Self {
            seen: DeviceDropouts::default(),
            playback: DropoutLog::new(DROPOUT_LOG_INTERVAL),
            capture: DropoutLog::new(DROPOUT_LOG_INTERVAL),
            suppression: SuppressionState::Off,
        }
    }

    /// Says that the speakers ran dry or the microphone overran, at most
    /// every [`DROPOUT_LOG_INTERVAL`], and that noise suppression gave up or
    /// works again. `flush` says what is left of the losses at once, before
    /// the devices close. `device` names the device of a direction.
    pub(super) fn write<'a>(
        &mut self,
        table: &AudioDiagnostics,
        device: impl Fn(Direction) -> Option<&'a String>,
        now: Instant,
        flush: bool,
    ) {
        let read = table.dropouts();
        self.playback.add(read.playback.since(&self.seen.playback));
        self.capture.add(read.capture.since(&self.seen.capture));
        self.seen = read;
        let due = |log: &mut DropoutLog| if flush { log.flush() } else { log.due(now) };
        if let Some(lost) = due(&mut self.playback) {
            tracing::warn!(
                device = ?device(Direction::Playback),
                dropouts = lost.count,
                lost_ms = lost.lost_ms(),
                "the speakers ran dry: the audio worker did not keep up, heard as crackle"
            );
        }
        if let Some(lost) = due(&mut self.capture) {
            tracing::warn!(
                device = ?device(Direction::Capture),
                overruns = lost.count,
                lost_ms = lost.lost_ms(),
                "the microphone overran: the audio worker did not keep up, sound was dropped"
            );
        }
        self.tell_suppression(table.suppression());
    }

    fn tell_suppression(&mut self, now: SuppressionState) {
        let before = core::mem::replace(&mut self.suppression, now);
        if now == before {
            return;
        }
        match now {
            SuppressionState::TooSlow => tracing::warn!(
                "noise suppression rests: the computer is too slow for it right now, the \
                 microphone is sent as it is"
            ),
            SuppressionState::Failed => tracing::error!(
                "noise suppression does not work: its network could not be built or run"
            ),
            SuppressionState::Working => tracing::info!("noise suppression works"),
            SuppressionState::Off | SuppressionState::Starting => {}
        }
    }
}
