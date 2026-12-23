//! The clipboard under X11, which keeps no text: the program a text was
//! copied in hands it out itself, for as long as it has the clipboard open.
//!
//! The window opens and closes one for each text that is copied in it, so
//! what was copied would be gone at once
//! (`docs/spikes/004-lurq-on-linux.md`). All that are open in one process
//! are the same one: while the client holds its own, the texts copied in
//! the window stay too.

use std::sync::{Mutex, PoisonError};

use crate::services::{Clipboard, ServiceError};

/// The clipboard, open for as long as this lives.
pub struct HeldClipboard {
    /// Why it could not be opened, for whoever copies.
    open: Result<Mutex<arboard::Clipboard>, ServiceError>,
}

impl HeldClipboard {
    /// Opens the clipboard. Without an X server there is none: the log says
    /// so once, and every copy fails.
    #[must_use]
    pub fn open() -> Self {
        let open = arboard::Clipboard::new()
            .map(Mutex::new)
            .map_err(ServiceError::failed)
            .inspect_err(|error| tracing::warn!(%error, "no clipboard: nothing can be copied"));
        Self { open }
    }
}

impl core::fmt::Debug for HeldClipboard {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("HeldClipboard")
            .field("is_open", &self.open.is_ok())
            .finish()
    }
}

impl Clipboard for HeldClipboard {
    fn set_text(&self, text: &str) -> Result<(), ServiceError> {
        self.open
            .as_ref()
            .map_err(Clone::clone)?
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .set_text(text)
            .map_err(ServiceError::failed)
    }
}
