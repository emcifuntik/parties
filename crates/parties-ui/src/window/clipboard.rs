//! The clipboard the text fields of a window cut, copy and paste with, where
//! the toolkit has none of its own: the system has one that only the platform
//! shell can reach.

use std::sync::Arc;

use lurq::app::{App, ClipboardReader, ClipboardWriter, events::ClipboardContent};

/// A clipboard for texts. It is asked on the window's thread.
pub trait Clipboard: Send + Sync {
    /// Puts `text` on it: whether it is there now.
    fn write(&self, text: &str) -> bool;

    /// The text on it, if it holds one. Asked when the user pastes and at no
    /// other time: a system may tell them of each time it is read.
    fn read(&self) -> Option<String>;
}

/// A [`Clipboard`] as the toolkit asks for one.
struct OfHost(Arc<dyn Clipboard>);

impl ClipboardWriter for OfHost {
    fn write_text(&self, text: &str) -> bool {
        self.0.write(text)
    }
}

impl ClipboardReader for OfHost {
    fn read_text(&self) -> Option<String> {
        self.0.read()
    }

    fn read(&self) -> Option<ClipboardContent> {
        self.0.read().map(ClipboardContent::text)
    }
}

/// Gives the fields of every window of `app` this clipboard.
pub(super) fn install(app: &App, clipboard: &Arc<dyn Clipboard>) {
    app.set_clipboard_writer(Some(Arc::new(OfHost(Arc::clone(clipboard)))));
    app.set_clipboard_reader(Some(Arc::new(OfHost(Arc::clone(clipboard)))));
}
