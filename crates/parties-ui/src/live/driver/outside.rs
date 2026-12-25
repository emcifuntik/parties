//! What leaves the window for the system: a text for the clipboard, an
//! address for the browser.

use std::sync::Arc;

use super::super::effect::Outcome;
use super::Shared;
use crate::msg;
use crate::view_model::ShellModel;

impl Shared {
    /// Puts `text` on the clipboard, if the shell has one.
    pub(super) fn copy(&self, text: &str, said: String) -> Option<Outcome> {
        let clipboard = self.options.clipboard.as_ref()?;
        clipboard(text);
        Some(Outcome::Copied { said })
    }

    /// Has the browser of the system open `address`. The system may take
    /// its time to find one, so it is asked on a thread that may wait.
    /// Nothing is said when it opened: the browser is seen.
    pub(super) async fn open_link(
        self: &Arc<Self>,
        model: &ShellModel,
        address: String,
    ) -> Option<Outcome> {
        let opened = match self.options.open_link.clone() {
            Some(open) => tokio::task::spawn_blocking(move || open(&address)).await,
            None => Ok(false),
        };
        if !opened.unwrap_or(false) {
            self.notice(model, true, msg::link_not_opened());
        }
        None
    }
}
