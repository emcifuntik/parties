//! The voice room of the user, on fixture data: they are in it, on the way into
//! it, or in it and not heard.

use super::{PARTY_OLD_GUILD, Pictures, ROOM_GENERAL, glass_shell};
use crate::model::{CenterView, GoingInto, RoomRef, ShellState};

/// The voice room of the Glass design: the party with the room the user is
/// in, in the middle panel.
pub fn glass_room(pictures: &Pictures) -> ShellState {
    let mut state = glass_shell(pictures);
    state.center = CenterView::Room;
    state
}

/// `state` a moment after its user tapped the room they are in there: they are
/// not let in yet.
pub fn going_in(mut state: ShellState) -> ShellState {
    let user = state.me.user;
    for room in &mut state.voice_rooms {
        room.members.retain(|member| member.user != user);
    }
    state.me.going_into = state.me.room.take().map(GoingInto::Room);
    state
}

/// The same with a room of a party that is not in front.
pub fn going_in_elsewhere(state: ShellState) -> ShellState {
    let mut state = going_in(state);
    state.me.going_into = Some(GoingInto::Room(RoomRef {
        party: Some("Old Guild".to_owned()),
        ..RoomRef::here(ROOM_GENERAL, "Lounge", PARTY_OLD_GUILD)
    }));
    state
}

/// The user of `state` is in their room, and the party has no microphone of
/// them.
pub fn unheard(mut state: ShellState) -> ShellState {
    if let Some(room) = &mut state.me.room {
        room.unheard = true;
    }
    state
}
