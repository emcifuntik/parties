//! The way into a voice room on the phone, and the line over its controls.

use lurq::layout::quad::QuadContent;
use parties_ui::{
    fixtures::{self, NIGHT_SHIFT, ROOM_GENERAL},
    model::{CenterView, RoomRef, ShellState},
};

use super::{
    looks::{safe_area, texts},
    phone::{Phone, SIZE},
    room::{quiet, room, shared},
};

pub const NOTICE: &str = "phone-voice-notice";

/// The page Room of `state`, long after it was opened.
pub fn at(state: ShellState, size: (u32, u32)) -> Phone {
    let mut phone = Phone::sized(state, size, safe_area(size));
    phone.press("phone-tab-room");
    phone.sent();
    phone
}

pub fn going() -> ShellState {
    fixtures::going_in(shared())
}

/// `state` with the lists in front, as they are while the strip is there.
pub fn lists(state: ShellState) -> Phone {
    lists_at(state, SIZE)
}

pub fn lists_at(mut state: ShellState, size: (u32, u32)) -> Phone {
    state.center = CenterView::Chat;
    Phone::sized(state, size, safe_area(size))
}

/// What the notice says: the toolkit draws its ring with a letter.
pub fn said(phone: &Phone) -> Vec<String> {
    let mut texts = texts(phone, NOTICE);
    texts.retain(|text| text.chars().count() > 1);
    texts
}

/// Where the line `said` is painted, and whether it grows there.
pub fn painted(phone: &Phone, said: &str) -> Option<(f32, bool)> {
    let quads = phone.window.tree.painted_quads();
    quads.iter().find_map(|quad| match &quad.content {
        QuadContent::Text { text, .. } if text == said => Some((quad.y, quad.transform.a < 1.0)),
        _ => None,
    })
}

/// The user of [`going`] is let in.
pub fn arrives(state: &mut ShellState) {
    let user = state.me.user;
    let mut there = quiet();
    let mut people = room(&mut there).members.drain(..);
    let own = people.find(|member| member.user == user);
    room(state).members.insert(0, own.unwrap());
    state.me.room = Some(RoomRef::here(ROOM_GENERAL, "General", NIGHT_SHIFT));
    state.me.going_into = None;
}
