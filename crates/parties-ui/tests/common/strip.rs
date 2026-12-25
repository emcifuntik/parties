//! The strip under a stream that is watched, for the test files that look
//! at it.

use lurq::app::events::ScrollPhase;
use parties_ui::{
    fixtures::{self, Pictures},
    model::{RoomActivity, ShellState, StreamSource, UserId},
    theme::{LightId, Tokens},
};

use super::Harness;

/// The strip in a window of 1440 with the members panel open.
pub const X: f32 = 304.0;
pub const WIDTH: f32 = 832.0;
pub const STREAM: f32 = 206.0;
pub const GAP: f32 = 12.0;
pub const STEP: f32 = STREAM + GAP;

/// The streams of the fixture, in the order of the strip.
pub const FIRST: &str = "strip-stream-2-screen";
pub const SECOND: &str = "strip-stream-4-screen";
pub const CAMERA: &str = "strip-stream-3-camera";

pub fn strip(streams: usize, people: usize) -> ShellState {
    fixtures::glass_strip(&Pictures::none(), streams, people)
}

/// The ids of the tiles of the strip, from the left.
pub fn tiles(shell: &mut Harness) -> Vec<String> {
    let mut ids: Vec<(String, f32)> = super::audit::nodes(&shell.tree)
        .into_iter()
        .filter_map(|node| node.id)
        .filter(|id| {
            let mut parts = id.split('-');
            parts.next() == Some("strip")
                && match parts.next() {
                    Some("stream") => parts.nth(1).is_some() && parts.next().is_none(),
                    Some("person") => parts.next().is_some() && parts.next().is_none(),
                    _ => false,
                }
        })
        .map(|id| {
            let x = shell.bounds(&id).0;
            (id, x)
        })
        .collect();
    ids.sort_by(|a, b| a.1.total_cmp(&b.1));
    ids.into_iter().map(|(id, _)| id).collect()
}

pub fn on_show(shell: &Harness) -> Option<(UserId, StreamSource)> {
    let view = shell.model.snapshot().stream_view?;
    Some((view.owner, view.source))
}

pub fn change(shell: &mut Harness, change: impl FnOnce(&mut ShellState)) {
    let mut state = shell.model.snapshot();
    change(&mut state);
    shell.model.apply(state);
    shell.pass();
    shell.pass();
}

/// The member `user` does `activity` now.
pub fn does(shell: &mut Harness, user: u64, activity: RoomActivity) {
    change(shell, |state| {
        let members = &mut state.voice_rooms[0].members;
        let member = members.iter_mut().find(|member| member.user.0 == user);
        member.expect("in the room").activity = activity;
    });
}

pub fn wheel(shell: &mut Harness, (dx, dy): (f32, f32)) {
    let (x, y, width, height) = shell.bounds("stream-strip");
    let at = (x + width / 2.0, y + height / 2.0);
    shell.tree.mouse_move(at.0, at.1);
    shell.tree.scroll(at.0, at.1, dx, dy, ScrollPhase::Scroll);
    shell.pass();
    shell.pass();
}

/// Puts the keyboard on the element `id`, as Tab does.
pub fn focus(shell: &mut Harness, id: &str) {
    let mut element = shell.tree.get_element_by_id_mut(id).expect("the element");
    element.focus();
    shell.pass();
    shell.pass();
}

/// Whether the whole of the tile `id` can be seen.
pub fn whole(shell: &mut Harness, id: &str) -> bool {
    let (strip, tile) = (shell.bounds("stream-strip"), shell.bounds(id));
    tile.0 >= strip.0 - 0.5 && tile.0 + tile.2 <= strip.0 + strip.2 + 0.5
}

/// Whether the ring of the keyboard is drawn inside the edge of `id`.
pub fn ringed_inside(shell: &mut Harness, id: &str) -> bool {
    let (x, y, width, height) = shell.bounds(id);
    let ring = Tokens::for_light(LightId::Night).focus_ring;
    shell.quads().iter().any(|quad| {
        let border = quad.border.as_ref().and_then(|border| border.top.as_ref());
        border.is_some_and(|border| border.color == ring)
            && quad.x >= x
            && quad.y >= y
            && quad.x + quad.width <= x + width
            && quad.y + quad.height <= y + height
    })
}
