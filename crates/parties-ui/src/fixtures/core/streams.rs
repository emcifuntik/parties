//! Watching a stream of the user's room.

use crate::model::{CameraInset, CenterView, Corner, ShellState, StreamSource, StreamView, UserId};

/// Whether `owner` shares `source` into the room the user is in: a stream
/// stays there.
pub(super) fn is_shared(state: &ShellState, owner: UserId, source: StreamSource) -> bool {
    state.me.room.as_ref().is_some_and(|own| {
        state
            .voice_rooms
            .iter()
            .filter(|room| room.id == own.id)
            .flat_map(|room| &room.streams)
            .any(|stream| stream.owner == owner && stream.source == source)
    })
}

/// Puts a stream on show in place of the tiles of the room. The small
/// picture of a camera rests in `camera_corner`.
pub(super) fn watch(
    state: &mut ShellState,
    owner: UserId,
    source: StreamSource,
    camera_corner: Corner,
) {
    if !is_shared(state, owner, source) {
        return;
    }
    // The camera of who shares the screen is a small picture on it.
    let camera = (source == StreamSource::Screen && is_shared(state, owner, StreamSource::Camera))
        .then_some(CameraInset {
            hidden: false,
            corner: camera_corner,
        });
    state.center = CenterView::Room;
    // Another stream comes on show as the one before was: in the window,
    // on the whole screen, or in the window of its own.
    let (fullscreen, popped_out) = state
        .stream_view
        .as_ref()
        .map_or((false, false), |view| (view.fullscreen, view.popped_out));
    state.stream_view = Some(StreamView {
        owner,
        source,
        volume: 100,
        has_sound: true,
        muted: false,
        diagnostics_open: false,
        fullscreen,
        problem: String::new(),
        camera,
        popped_out,
        stats: super::super::stream_stats(),
    });
}
