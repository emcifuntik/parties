//! What the middle of the window shows, where the user asks for it by name.

use super::{Sources, ViewState, front};
use crate::model::CenterView;

/// The room the user is in, if it is one of the party in front.
pub(super) fn show_room(view: &mut ViewState, sources: &Sources) {
    if front(view, sources).is_none_or(|(_, session)| session.data.own_room().is_none()) {
        return;
    }
    // Already on the room: back from the stream to its tiles. The stream is
    // not watched any more, unless it is in a window of its own: that one
    // stays.
    if view.center == CenterView::Room && view.stream.is_some_and(|shown| !shown.popped_out) {
        view.stream = None;
    }
    view.center = CenterView::Room;
}
