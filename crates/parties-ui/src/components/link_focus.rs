//! Which link of a text has the keyboard, for the menu key.
//!
//! The toolkit follows the link that has the keyboard on Enter and says of
//! no other key which link that is, only that it is one within the text. But
//! it says when the keyboard comes into the text and leaves it, and the text
//! hears every key before it moves anything. So this follows the arrows as
//! the row of a message does ([`super::control::grid_row`]): along the
//! links, in at the first from the left and in at the last from the right.
//! Up and down go along them too: a link has no place in the grid that they
//! could keep to.
//!
//! Everything else that brings the keyboard to a link may bring it to any of
//! them: a page up, a press, a message that goes from the list while it has
//! the keyboard. Then this knows of none, and the menu is that of the
//! message alone: it never names a link that does not have the keyboard.
//! The one exception is the menu itself, which gives the keyboard back to
//! the link it was opened from.

use lurq::app::events::KeyboardEvent;

use super::control::is_menu_key;

/// What a key that goes down finds.
#[derive(Clone, Copy)]
pub(super) struct Around {
    /// How many links the text has.
    pub(super) links: usize,
    /// The menu that is open is that of a link of this text: the keys are
    /// the menu's.
    pub(super) in_menu: bool,
    /// The list of messages: another number once it is built anew, as it is
    /// when a message goes.
    pub(super) list: u64,
}

/// What a text knows of the keyboard.
#[derive(Default)]
pub(super) struct LinkFocus {
    /// The link that has it.
    at: Option<usize>,
    /// The link the menu was opened from, which gets it back.
    left: Option<usize>,
    /// The link the key that is down leads to, should it lead into the text,
    /// and the list it goes through.
    next: Option<(usize, u64)>,
}

impl LinkFocus {
    /// Whatever has the keyboard, it is not known here.
    pub(super) fn forget(&mut self) {
        *self = Self::default();
    }

    /// A key goes down, and has not moved anything yet. The link that has
    /// the keyboard now.
    pub(super) fn key_down(&mut self, event: &KeyboardEvent, around: Around) -> Option<usize> {
        let last = around.links.checked_sub(1);
        let plain = !(event.ctrl || event.alt || event.meta);
        let key = event.line_key();
        if !event.focus_within {
            self.next = None;
            if !around.in_menu {
                self.left = None;
                let link = match key {
                    "ArrowRight" if plain => Some(0),
                    "ArrowLeft" | "End" if plain => last,
                    _ => None,
                };
                self.next = link.map(|link| (link, around.list));
            }
            return None;
        }
        let now = self.at;
        self.next = None;
        self.left = now.filter(|_| is_menu_key(event));
        self.at = match key {
            "ArrowRight" | "ArrowDown" if plain => now.map(|at| (at + 1).min(last.unwrap_or(0))),
            "ArrowLeft" | "ArrowUp" if plain => now.map(|at| at.saturating_sub(1)),
            "End" if plain => last,
            "ArrowRight" | "ArrowLeft" | "ArrowUp" | "ArrowDown" | "PageUp" | "PageDown"
            | "Home" | "End" => None,
            _ => now,
        };
        now
    }

    /// The key is up: what moves the keyboard now is something else.
    pub(super) fn key_up(&mut self) {
        self.next = None;
    }

    /// The keyboard comes into the text, `by_key` if a key was the last
    /// thing pressed, while the list is the `list`th.
    pub(super) fn came(&mut self, by_key: bool, list: u64) {
        let led = self.next.take().filter(|(_, through)| *through == list);
        let back = self.left.take().filter(|_| by_key);
        self.at = led.map(|(link, _)| link).or(back);
    }

    /// The keyboard leaves the text, however it does.
    pub(super) fn went(&mut self) {
        self.at = None;
    }
}
