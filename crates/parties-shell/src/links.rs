//! `parties://` links that reach a shell from outside: the system's link
//! handler, a command line, another application.
//!
//! Such a text comes from a web page or a chat of another program. It is
//! checked as a join link before it goes anywhere (`parties_identity`
//! checks every part, and the length against
//! [`MAX_LINK_LEN`](parties_identity::join::MAX_LINK_LEN)), and it is never
//! logged: a link with a join code is a credential.

use std::sync::{Mutex, MutexGuard, PoisonError};

use parties_identity::{JoinLink, LinkError};
use parties_ui::Command;
use parties_ui::live::LiveCore;

/// Checks that `text` is a join link, and returns it as it was given: the
/// join dialog parses it again, as it parses what a user pastes.
///
/// # Errors
///
/// The [`LinkError`] of the first part that is wrong. It does not repeat
/// the text.
pub fn check(text: &str) -> Result<String, LinkError> {
    JoinLink::parse(text).map(|_| text.to_owned())
}

/// A link from outside on its way into the join dialog.
///
/// The dialog cannot open before the user has an identity, so a link that
/// arrives during the first run waits here. A shell lets the thread of its
/// window [`open`](Self::open) it when it arrives, and while one
/// [`waits`](Self::waits) after every turn of the window's core.
#[derive(Default)]
pub struct OutsideLink {
    /// One at most: the newest is the one the user opened last.
    waiting: Mutex<Option<String>>,
}

/// The link stays out of logs.
impl core::fmt::Debug for OutsideLink {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("OutsideLink")
            .field("waits", &self.waits())
            .finish()
    }
}

impl OutsideLink {
    fn waiting(&self) -> MutexGuard<'_, Option<String>> {
        self.waiting.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// A join link from outside, already checked ([`check`]). From any
    /// thread. It takes the place of one that still waits.
    pub fn arrived(&self, link: String) {
        *self.waiting() = Some(link);
    }

    /// Whether a link waits. From any thread.
    #[must_use]
    pub fn waits(&self) -> bool {
        self.waiting().is_some()
    }

    /// Opens the join dialog with the link that waits, once the user has
    /// an identity: the dialog cannot open during the first run. On the
    /// window's thread, and never from inside a command: the dialog must
    /// be open before the link is put into it.
    pub fn open(&self, core: &LiveCore) {
        let model = core.model();
        if model.onboarding_shown() {
            return;
        }
        let Some(link) = self.waiting().take() else {
            return;
        };
        model.dispatch(Command::JoinWithCode);
        // The field of the dialog is a text input over this signal: this
        // is the link pasted into it.
        model.join_code_dialog_signal().set(link.clone());
        // The link names a host its author chose: the window is told not
        // to ask that host anything before the user acts.
        core.link_from_outside(&link);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn link() -> String {
        let server = parties_identity::SigningKey::from_seed(&[3; 32]).public_key();
        format!(
            "parties://127.0.0.1:7800#h={}",
            parties_identity::KeyHash::of(&server)
        )
    }

    #[test]
    fn only_a_whole_join_link_passes() {
        let link = link();
        assert_eq!(check(&link).as_deref(), Ok(link.as_str()));
        assert_eq!(
            check("parties://127.0.0.1:7800"),
            Err(LinkError::MissingKey)
        );
        assert_eq!(check("parties://"), Err(LinkError::Port));
        assert!(check(&format!("{link} --data-dir x")).is_err());
        assert!(check(&"p".repeat(10_000)).is_err());
    }

    #[test]
    fn a_link_that_waits_is_not_printed() {
        let outside = OutsideLink::default();
        assert_eq!(format!("{outside:?}"), "OutsideLink { waits: false }");
        outside.arrived(link());
        assert_eq!(format!("{outside:?}"), "OutsideLink { waits: true }");
    }
}
