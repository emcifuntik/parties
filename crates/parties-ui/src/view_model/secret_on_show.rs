//! Which secret the window shows, for a shell that keeps pictures of the
//! window from being taken while it does.

use super::ShellModel;
use crate::model::{KeyDialog, Onboarding, PartySettingsPage, Prompt, RestoreMethod, SecretOnShow};

impl ShellModel {
    /// The secret on show, as the state has it: from the change that shows it
    /// to the one that puts it away. A page or a sheet that moves out is drawn
    /// for a moment after that.
    pub fn secret_on_show(&self) -> Option<SecretOnShow> {
        let signals = &self.inner.signals;
        let phrase = match signals.onboarding.get() {
            Some(Onboarding::Backup(_)) => true,
            // The whole step and not only the typed words: the first of them
            // is a secret already.
            Some(Onboarding::Restore(restore)) => {
                restore.methods().contains(&RestoreMethod::Phrase)
            }
            Some(Onboarding::Create(_)) | None => false,
        };
        // The phrase of a key the user has, asked for later.
        let in_key_dialog = matches!(signals.key_dialog.get(), Some(KeyDialog::RecoveryPhrase(_)));
        if phrase || in_key_dialog {
            return Some(SecretOnShow::RecoveryPhrase);
        }
        let in_dialog = match signals.prompt.get() {
            Some(Prompt::JoinCode(code)) => code.is_made(),
            // The same code as a picture.
            Some(Prompt::JoinQr(_)) => true,
            _ => false,
        };
        let on_page = signals.party_settings.get() == Some(PartySettingsPage::JoinCodes)
            && (signals.party_admin.get().join_codes.created).is_some_and(|code| code.is_made());
        (in_dialog || on_page).then_some(SecretOnShow::JoinCode)
    }
}
