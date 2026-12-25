//! The link the menu of a message is about: the one that was under the
//! pointer as the menu was asked for.
//!
//! A press goes up from what it lands on. The text of a message hears it
//! first and says which link is there ([`ShellModel::press_on_link`]); the
//! message hears it next and asks for its menu, which takes what was said
//! ([`super::super::ShellModel::menu_asked_at`]). What no menu took is
//! forgotten with the press. This is the window's own: the command that
//! opens the menu names the message and no link.

use std::sync::{
    Mutex, PoisonError,
    atomic::{AtomicU64, Ordering},
};

use lurq::core::Signal;

use super::super::{ShellModel, set_if_changed};
use crate::{
    commands::Command,
    model::{MessageId, Popup},
};

/// An address, and the message it is in.
type LinkOf = (MessageId, String);

/// What the window knows of the link under the pointer.
pub(super) struct MenuLink {
    /// The address the press that is on its way landed on.
    pressed: Mutex<Option<LinkOf>>,
    /// The address the menu that is open was asked for on.
    shown: Signal<Option<LinkOf>>,
    /// Another number each time the list of messages is built.
    list: AtomicU64,
}

impl Default for MenuLink {
    fn default() -> Self {
        Self {
            pressed: Mutex::new(None),
            shown: Signal::new(None),
            list: AtomicU64::new(0),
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

    /// Whether the menu of a link of `message` is open.
    pub(crate) fn menu_of_link_is_open(&self, message: MessageId) -> bool {
        let of_message =
            |shown: &Option<LinkOf>| shown.as_ref().is_some_and(|(of, _)| *of == message);
        self.popup_signal(Popup::MessageMenu).get_untracked()
            && self.inner.presses.link.shown.with_untracked(of_message)
    }

    /// The list of messages is built, and with it a text with links.
    pub(crate) fn list_is_built(&self) {
        let list = &self.inner.presses.link.list;
        list.fetch_add(1, Ordering::Relaxed);
    }

    /// Which list of messages this is: another number after
    /// [`Self::list_is_built`].
    pub(crate) fn list_built(&self) -> u64 {
        self.inner.presses.link.list.load(Ordering::Relaxed)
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
