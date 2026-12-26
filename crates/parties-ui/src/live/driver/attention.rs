//! What the shell knows of whoever sits before the window, and what the
//! window knows of what they look at.

use super::super::LiveCore;
use super::super::effect::ChatKey;
use super::super::route;
use super::{Input, lock};

impl LiveCore {
    /// Whether somebody looks at the window: it is shown and has the
    /// focus. The shell says so when that changes. While nobody looks,
    /// what arrives in the chat on show is not marked as read. A core that
    /// is never told assumes that somebody always looks.
    pub fn set_attended(&self, attended: bool) {
        self.shared
            .background(&self.model, Input::Attended(attended));
    }

    /// Whether the window is on the screen: not hidden in the tray and
    /// not minimised, whether or not it has the focus. The shell says so
    /// when that changes. The saved parties are asked how they are only
    /// while Home is on show in a window that is on the screen: a window
    /// nobody can see asks nobody anything. A core that is never told
    /// assumes that the window is always on the screen.
    pub fn set_shown(&self, shown: bool) {
        self.shared.background(&self.model, Input::Shown(shown));
    }

    /// The chat the middle of the window draws. `None` on another page, in
    /// a voice room and in a party without a text channel. Whether anybody
    /// looks at the window is for the shell to know.
    #[must_use]
    pub fn chat_on_show(&self) -> Option<ChatKey> {
        let core = lock(&self.shared.core);
        route::chat_on_show(&core.view, &core.sources)
    }
}
