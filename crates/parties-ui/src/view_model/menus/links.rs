//! The link the menu of a message is about: the one that was under the
//! pointer as the menu was asked for.
//!
//! A press goes up from what it lands on. The text of a message hears it
//! first and says which link is there ([`ShellModel::press_on_link`]); the
//! message hears it next and asks for its menu, which takes what was said
//! ([`super::super::ShellModel::menu_asked_at`]). What no menu took is
//! forgotten with the press. This is the window's own: the command that
//! opens the menu names the message and no link.

use std::sync::{Mutex, PoisonError};

use lurq::core::Signal;

use super::super::{ShellModel, set_if_changed};
use crate::{commands::Command, model::MessageId};

/// An address, and the message it is in.
type LinkOf = (MessageId, String);

/// What the window knows of the link under the pointer.
pub(super) struct MenuLink {
    /// The address the press that is on its way landed on.
    pressed: Mutex<Option<LinkOf>>,
    /// The address the menu that is open was asked for on.
    shown: Signal<Option<LinkOf>>,
}

impl Default for MenuLink {
    fn default() -> Self {
        Self {
            pressed: Mutex::new(None),
            shown: Signal::new(None),
        }
    }
}

impl MenuLink {
    /// The address the press landed on, which is forgotten with this.
    fn take(&self) -> Option<LinkOf> {
        let mut pressed = self.pressed.lock().unwrap_or_else(PoisonError::into_inner);
        pressed.take()
    }
}

impl ShellModel {
    /// A press of the right button on the text of `message`: the address of
    /// the link it is on, if it is on one.
    pub(crate) fn press_on_link(&self, message: MessageId, address: Option<String>) {
        let link = &self.inner.presses.link;
        *link.pressed.lock().unwrap_or_else(PoisonError::into_inner) =
            address.map(|address| (message, address));
    }

    /// The menu that opens now is about the link of this press, or about
    /// none.
    pub(in crate::view_model) fn menu_takes_link(&self) {
        let link = &self.inner.presses.link;
        set_if_changed(&link.shown, link.take());
    }

    /// The press is over: nothing asked for the menu of its link.
    pub(super) fn forget_pressed_link(&self) {
        self.inner.presses.link.take();
    }

    /// The address of the link the menu of `message` is about. Follows it.
    pub(crate) fn menu_link(&self, message: MessageId) -> Option<String> {
        let shown = self.inner.presses.link.shown.get();
        shown.and_then(|(of, address)| (of == message).then_some(address))
    }

    /// A link was pressed, or Enter was on it. The press left the keyboard
    /// on the link; like a press on any control it takes it from there.
    pub(crate) fn follow_link(&self, address: &str) {
        if !self.pressed_by_key() {
            self.inner.let_go.update(|count| *count += 1);
        }
        self.dispatch(Command::OpenLink(address.to_owned()));
    }
}
