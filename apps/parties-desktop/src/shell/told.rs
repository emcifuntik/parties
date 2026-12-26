//! What the shell tells the user of what happened in the engine: by a
//! sound, and through the system.

use parties_shell::facts::{self, Happening, NotifyFor, SoundFor};
use parties_ui::live::effect::ChatKey;

use super::Inner;

impl Inner {
    /// The chat the user looks at, if any: the one in the middle of the
    /// window, while the window is the one in front.
    pub(super) fn chat_looked_at(&self) -> Option<ChatKey> {
        if self.window.is_in_front() {
            self.core()?.chat_on_show()
        } else {
            None
        }
    }

    /// Plays the sounds of what happened, and has the system show its
    /// notifications.
    pub(super) fn happened(&self, happenings: &[Happening]) {
        if happenings.is_empty() {
            return;
        }
        // The settings as the window holds them now: a switch, the volume
        // slider or "Do not disturb" counts from the next event on.
        let Some(app) = self.model().map(|model| model.app()) else {
            return;
        };
        let volume = facts::cue_volume(app.sounds, app.sound_volume);
        let (heard, shown) = (SoundFor::from(&app), NotifyFor::from(&app));
        let in_front = self.window.is_in_front();
        for happening in happenings {
            if let (Some(volume), Some(cue)) = (volume, facts::cue(happening, heard)) {
                self.cues.play(cue, volume);
            }
            if let Some(notification) = facts::notification(happening, shown, in_front)
                && let Err(error) = self.notifier.notify(&notification)
            {
                tracing::warn!(%error, "a notification could not be shown");
            }
        }
    }
}
