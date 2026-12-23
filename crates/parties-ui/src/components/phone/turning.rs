//! What a phone that is turned does to the watched stream: sideways it fills
//! the phone, and upright it goes back to its room.
//!
//! It is said once, when the window changes, and never held: who shrinks the
//! stream while the phone lies sideways keeps it small, and one that was
//! filled upright stays so until the phone was turned and turned back. The
//! state answers a little later, and the phone may be turned again before it
//! does: what counts is what was asked for last.

use std::sync::{Mutex, MutexGuard, PoisonError};

use super::{
    connection_lost::lost_in_front, navigation::Navigation, own_room::can_fill, places::Tab,
};
use crate::{commands::Command, view_model::ShellModel};

/// Which way the phone was held when it was looked at last.
#[derive(Default)]
pub(super) struct Turning {
    is_wide: Mutex<Option<bool>>,
    /// Whether the stream is to fill the phone, as it was asked for last, until
    /// the state says so.
    asked: Mutex<Option<bool>>,
}

impl Turning {
    /// Looks at a window of `size`. Called by every render that hears of its
    /// size.
    pub(super) fn follow(&self, navigation: &Navigation, size: (f32, f32)) {
        let model = navigation.model();
        // The picture is not seen any more, and does not come back over the
        // page by itself when the party does.
        let mut fills = self.fills(model.stream_fullscreen());
        if fills && lost_in_front(model).is_some() {
            self.ask(model, false);
            fills = false;
        }
        let Some(is_wide) = self.turned(size) else {
            return;
        };
        if is_wide == fills {
            return;
        }
        let in_room = navigation.place().tab() == Tab::Room;
        if !is_wide || in_room && can_fill(model) {
            self.ask(model, is_wide);
        }
    }

    fn ask(&self, model: &ShellModel, fills: bool) {
        *lock(&self.asked) = Some(fills);
        model.dispatch(Command::SetStreamFullscreen(fills));
    }

    /// Whether the stream fills the phone once all that was asked for is
    /// answered; `state` is what the state says now.
    fn fills(&self, state: bool) -> bool {
        let mut asked = lock(&self.asked);
        if *asked == Some(state) {
            *asked = None;
        }
        asked.unwrap_or(state)
    }

    /// Whether the window is wider than high, if that changed.
    fn turned(&self, (width, height): (f32, f32)) -> Option<bool> {
        // A square window is held as it was before, and one without a size
        // is not there yet.
        let is_wide = if width == height {
            None
        } else {
            Some(width > height)
        }?;
        let mut last = lock(&self.is_wide);
        let before = last.replace(is_wide);
        (before == Some(!is_wide)).then_some(is_wide)
    }
}

fn lock(value: &Mutex<Option<bool>>) -> MutexGuard<'_, Option<bool>> {
    value.lock().unwrap_or_else(PoisonError::into_inner)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_turn_is_told_once_and_a_start_is_none() {
        let turning = Turning::default();
        assert_eq!(turning.turned((0.0, 0.0)), None);
        assert_eq!(turning.turned((844.0, 390.0)), None);
        assert_eq!(turning.turned((390.0, 844.0)), Some(false));
        assert_eq!(turning.turned((400.0, 844.0)), None);
        // On the way through a square it is still held upright.
        assert_eq!(turning.turned((400.0, 400.0)), None);
        assert_eq!(turning.turned((844.0, 390.0)), Some(true));
        assert_eq!(turning.turned((844.0, 390.0)), None);
    }
}
