//! Which link of a text has the keyboard, for the menu key.
//!
//! The toolkit follows the link that has the keyboard on Enter and says of
//! no other key which link that is, only that it is one within the text. But
//! what moves the keyboard are keys and left presses, and the text hears
//! both. So this follows the arrows as the row of a message does
//! ([`super::control::grid_row`]): along the links, in at the first from the
//! left and in at the last from the right. Up and down go along them too: a
//! link has no place in the grid that they could keep to. Where a key may
//! have led to any of them, as a page up does, it says none, and the menu is
//! that of the message alone: it never names a link that does not have the
//! keyboard.

use lurq::app::events::KeyboardEvent;

/// How the keyboard comes into the text, if the last key brought it.
#[derive(Clone, Copy)]
enum Arrival {
    AtFirst,
    AtLast,
    Anywhere,
}

/// What a text knows of the keyboard.
#[derive(Default)]
pub(super) struct LinkFocus {
    /// The link that has it, or had it when it was in the text last: a menu
    /// that closes gives it back.
    at: Option<usize>,
    /// Whether it was in the text at the last key.
    within: bool,
    arrival: Option<Arrival>,
}

impl LinkFocus {
    /// A left press moves the keyboard to what it lands on, and another text
    /// has other links.
    pub(super) fn forget(&mut self) {
        *self = Self::default();
    }

    /// A key goes down, and has not moved anything yet. The link that has
    /// the keyboard now, of the `links` of the text.
    pub(super) fn key_down(&mut self, event: &KeyboardEvent, links: usize) -> Option<usize> {
        self.settle(event.focus_within, links);
        let now = self.at.filter(|_| self.within);
        let last = links.checked_sub(1);
        let key = event.line_key();
        if self.within {
            let plain = !(event.ctrl || event.alt || event.meta);
            self.at = match key {
                "ArrowRight" | "ArrowDown" if plain => {
                    self.at.map(|at| (at + 1).min(last.unwrap_or(0)))
                }
                "ArrowLeft" | "ArrowUp" if plain => self.at.map(|at| at.saturating_sub(1)),
                "End" if plain => last,
                _ if moves(key) => None,
                _ => self.at,
            };
        } else {
            self.arrival = match key {
                "ArrowRight" => Some(Arrival::AtFirst),
                "ArrowLeft" | "End" => Some(Arrival::AtLast),
                _ if moves(key) => Some(Arrival::Anywhere),
                _ => None,
            };
        }
        now
    }

    /// A key is let go, and has moved what it moves.
    pub(super) fn key_up(&mut self, event: &KeyboardEvent, links: usize) {
        self.settle(event.focus_within, links);
    }

    /// Notes where the keyboard is after the last key.
    fn settle(&mut self, within: bool, links: usize) {
        let arrival = self.arrival.take();
        if within && !self.within {
            match arrival {
                Some(Arrival::AtFirst) => self.at = Some(0),
                Some(Arrival::AtLast) => self.at = links.checked_sub(1),
                Some(Arrival::Anywhere) => self.at = None,
                None => {}
            }
        }
        self.within = within;
    }
}

/// Whether `key` moves the keyboard in the list of messages.
fn moves(key: &str) -> bool {
    matches!(
        key,
        "ArrowRight"
            | "ArrowLeft"
            | "ArrowUp"
            | "ArrowDown"
            | "PageUp"
            | "PageDown"
            | "Home"
            | "End"
    )
}
