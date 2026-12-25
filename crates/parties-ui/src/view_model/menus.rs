//! What a press of the mouse closes besides what it is on: the one rule for
//! every menu, every list and the card of a member.
//!
//! One press closes what is open and does what it does anyway. The toolkit
//! closes a menu on a press of the left button beside it and lets the press
//! through (`control::hangs`). It leaves three things to the window:
//!
//! - It does not count a press on what a menu hangs from as one beside the
//!   menu, for the sake of a button that opens its menu and closes it. A
//!   message, a channel and a picture have theirs under the right button,
//!   and a press of the left on them closes it like one anywhere else.
//! - It closes nothing for the right button.
//! - It closes nothing for a press that somebody kept from it, which every
//!   control of the title bar does so that the press drags no window, and
//!   the row of a member who can be held so that it selects no text.
//!
//! The card of a member and the list that hangs from the header of the
//! chat are layers of the window and no menus of the toolkit; they close
//! with them. A press inside a menu or the card is no press beside it, and
//! does not come here; one inside the list, or on the buttons that open
//! and close it, says so before it comes ([`Presses`]).
//!
//! The scrim under a dialog or under a picture is the one thing whose own
//! answer waits: a press on it closes the topmost thing that is open, as
//! Escape does, and with a menu open that is the menu. The list of the chat
//! and the card lie under the viewer of a picture: no press closes them
//! while it is open.

use std::sync::atomic::{AtomicBool, Ordering};

use lurq::app::events::{MouseButton, MouseEvent};

use super::{ShellModel, set_if_changed};
use crate::{
    commands::Command,
    components::swallow_press,
    model::{EmojiPicker, EmojiTarget, Popup, UserId},
};

mod links;

/// The menus of the right button.
const OF_RIGHT_BUTTON: [Popup; 3] = [Popup::MessageMenu, Popup::PictureMenu, Popup::ChannelMenu];

/// What the window knows of the press that is on its way.
#[derive(Default)]
pub(super) struct Presses {
    /// It is on a scrim, and closed a menu as it went down.
    closed_menu: AtomicBool,
    /// It is on the list that hangs from the header of the chat, or on a
    /// button of the header that opens and closes one by itself.
    on_chat_drawer: AtomicBool,
    /// The link it is on, for the menu of its message.
    link: links::MenuLink,
}

impl ShellModel {
    /// A press on the view, wherever nothing over it took it. The root of
    /// the window hears it after what it landed on.
    pub(crate) fn press_on_view(&self, event: &MouseEvent) {
        self.pressed(event);
        self.note_side_button(event);
        self.forget_pressed_link();
        let toggles = self.take_card_toggle();
        let presses = &self.inner.presses;
        let on_list = presses.on_chat_drawer.swap(false, Ordering::Relaxed);
        match event.button {
            // A row that can be held kept its press from the toolkit.
            MouseButton::Left if event.default_prevented() => self.close_popups(),
            MouseButton::Left => {
                for popup in OF_RIGHT_BUTTON {
                    set_if_changed(self.popup_signal(popup), false);
                }
                self.close_reaction_picker();
            }
            MouseButton::Right => self.close_popups(),
            _ => return,
        }
        if !on_list {
            self.close_chat_drawer();
        }
        self.close_card(toggles);
    }

    /// A press on the title bar, which lies over everything but a menu.
    pub(crate) fn press_on_title_bar(&self, event: &MouseEvent) {
        self.pressed(event);
        self.note_side_button(event);
        if !matches!(event.button, MouseButton::Left | MouseButton::Right) {
            return;
        }
        self.close_popups();
        self.close_chat_drawer();
        self.close_card(None);
    }

    /// The same for a control of the title bar, whose press starts no drag
    /// of the window: `on_mouse_down(model.title_bar_control())`.
    pub(crate) fn title_bar_control(&self) -> impl Fn(MouseEvent) + Send + Sync + 'static {
        let model = self.clone();
        move |event: MouseEvent| {
            model.press_on_title_bar(&event);
            swallow_press(event);
        }
    }

    /// A press on a dialog or on its scrim, which lie over the view. Their
    /// layer lets presses through to the title bar, and hears of none.
    pub(crate) fn press_in_dialog(&self, event: &MouseEvent) {
        self.pressed(event);
        self.note_side_button(event);
        if event.button == MouseButton::Right {
            self.close_popups();
        }
    }

    /// A press on a scrim goes down, before anything has closed.
    pub(crate) fn press_on_scrim(&self) {
        let signals = &self.inner.signals;
        let menu = signals.emoji_open.get_untracked()
            || Popup::ALL
                .into_iter()
                .any(|popup| self.popup_signal(popup).get_untracked());
        let presses = &self.inner.presses;
        presses.closed_menu.store(menu, Ordering::Relaxed);
    }

    /// The press on the scrim is let go: whether it leaves what lies there.
    pub(crate) fn scrim_leaves(&self) -> bool {
        let presses = &self.inner.presses;
        !presses.closed_menu.swap(false, Ordering::Relaxed)
    }

    /// Closes every menu and every list, the way the toolkit closes one:
    /// through the signal it follows. The owner of the state learns of it
    /// the same way. The keyboard stays where the press puts it.
    pub(crate) fn close_popups(&self) {
        for popup in Popup::ALL {
            set_if_changed(self.popup_signal(popup), false);
        }
        set_if_changed(&self.inner.signals.emoji_open, false);
    }

    /// Notes that the press that goes down is no press beside the list that
    /// hangs from the header of the chat: it is on the list, or on a button
    /// whose click closes it or puts the other list in its place.
    pub(crate) fn press_on_chat_drawer(&self) -> impl Fn() + Send + Sync + 'static {
        let model = self.clone();
        move || {
            let presses = &model.inner.presses;
            presses.on_chat_drawer.store(true, Ordering::Relaxed);
        }
    }

    /// Closes the list that hangs from the header of the chat, unless a
    /// picture in the viewer lies over it.
    pub(crate) fn close_chat_drawer(&self) {
        let chat = &self.inner.signals.chat;
        let open = chat.with_untracked(|chat| chat.drawer.is_some());
        if open && !self.inner.chat_pictures.viewer_open_untracked() {
            self.dispatch(Command::CloseChatDrawer);
        }
    }

    /// Closes the card of a member, unless it is that of `toggled`, whose
    /// row was pressed, or a picture in the viewer lies over it.
    fn close_card(&self, toggled: Option<UserId>) {
        let open = self.card_user_now();
        if open.is_some() && open != toggled && !self.inner.chat_pictures.viewer_open_untracked() {
            self.dispatch(Command::CloseMenus);
        }
    }

    /// Closes the emoji picker that hangs from a message. The one of the
    /// composer hangs from its button, which closes it by itself.
    fn close_reaction_picker(&self) {
        let signals = &self.inner.signals;
        let of_message = signals.emoji.with_untracked(|picker: &Option<EmojiPicker>| {
            matches!(picker, Some(picker) if matches!(picker.target, EmojiTarget::Reaction(_)))
        });
        if of_message {
            set_if_changed(&signals.emoji_open, false);
        }
    }

    /// The member whose card is open, without following it.
    fn card_user_now(&self) -> Option<UserId> {
        let card = &self.inner.signals.profile_card;
        card.with_untracked(|card| card.as_ref().map(|card| card.user))
    }
}
