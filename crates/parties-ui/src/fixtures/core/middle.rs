//! What the middle of the window shows, and what takes the place of a room
//! that is left.

use crate::model::{CenterView, ShellState};

/// What stands in the middle where nothing else is asked for: the chat, and
/// the lists of a window that ever showed only those, as in the live core.
#[derive(Debug, Default)]
pub(super) struct Middle {
    fallback: CenterView,
}

impl Middle {
    pub(super) fn show_lists(&mut self, state: &mut ShellState) {
        self.fallback = CenterView::Lists;
        state.center = CenterView::Lists;
    }

    /// The room of the user, if they are in one. Where it is there already,
    /// it goes back from the stream to its tiles.
    pub(super) fn show_room(&self, state: &mut ShellState) {
        if state.me.room.is_none() {
            return;
        }
        if state.center == CenterView::Room {
            state.stream_view = None;
        }
        state.center = CenterView::Room;
    }

    /// A room is in the middle only while the user is in one.
    pub(super) fn follow(&self, state: &mut ShellState) {
        if state.center == CenterView::Room && state.me.room.is_none() {
            state.center = self.fallback;
        }
    }
}
