//! What the window's core hands to the system through the shell: a text for
//! the clipboard, an address for the browser.

use std::sync::Arc;

use parties_ui::live;

use crate::services::{Browser, Clipboard};

/// Puts the texts the user copies on `clipboard`.
pub(super) fn copies(clipboard: Arc<dyn Clipboard>) -> live::Clipboard {
    Arc::new(move |text: &str| {
        if let Err(error) = clipboard.set_text(text) {
            tracing::warn!(%error, "the clipboard did not take a text");
        }
    })
}

/// Opens the links of messages in `browser`. The log says why one did not
/// open and never which: it is text of a chat.
pub(super) fn opens(browser: Arc<dyn Browser>) -> live::OpenLink {
    Arc::new(move |address: &str| match browser.open(address) {
        Ok(()) => true,
        Err(error) => {
            tracing::warn!(%error, "a link could not be opened");
            false
        }
    })
}
