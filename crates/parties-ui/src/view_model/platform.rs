//! What the platform under the window can do, as its owner says it once at the
//! start. No part of the state: nothing the user does changes it.

use super::{ShellModel, set_if_changed};

impl ShellModel {
    /// Whether a command that copies a text puts it on a clipboard. Where it
    /// does not, a view offers nothing that is only of use once copied.
    pub fn copies_texts(&self) -> bool {
        self.inner.copies_texts.get()
    }

    /// Says whether there is a clipboard. A model is made without one.
    pub fn set_copies_texts(&self, copies: bool) {
        set_if_changed(&self.inner.copies_texts, copies);
    }
}
