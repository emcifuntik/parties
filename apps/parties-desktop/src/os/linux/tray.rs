//! The tray of Linux, which is still to be written: the crate that makes
//! the icon elsewhere needs GTK 3 with an event loop of its own on the
//! thread of the window (`docs/architecture/19-linux-client.md` section 2).
//!
//! It has the functions of the tray of the other systems (`os/tray.rs`), so
//! that `main` need not know.

use std::sync::Arc;

use crate::services::{ServiceError, TrayEvent};

/// Puts no icon anywhere.
///
/// # Errors
///
/// Always [`ServiceError::Unsupported`]: the client then runs without a
/// tray, and a close of its window quits.
pub fn create(_on: Arc<dyn Fn(TrayEvent) + Send + Sync>) -> Result<(), ServiceError> {
    Err(ServiceError::Unsupported)
}

/// There is no menu to write in another language.
pub fn follow_language() {}

/// There is no icon to take away.
pub fn remove() {}
