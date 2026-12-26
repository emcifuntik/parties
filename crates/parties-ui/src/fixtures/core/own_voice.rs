//! The user's own voice in a fixture: the mute, and what the others see of it.

use crate::model::{RoomActivity, ShellState};

pub(super) fn own_activity(state: &ShellState) -> RoomActivity {
    if state.me.deafened {
        RoomActivity::Deafened
    } else if state.me.muted {
        RoomActivity::Muted
    } else {
        RoomActivity::Listening
    }
}

/// Copies the user's mute state to their entry in the room they are in.
pub(super) fn sync_own_activity(state: &mut ShellState) {
    let activity = own_activity(state);
    let user = state.me.user;
    for member in state
        .voice_rooms
        .iter_mut()
        .flat_map(|room| &mut room.members)
    {
        if member.user == user {
            member.activity = activity;
        }
    }
}

pub(super) fn set_muted(state: &mut ShellState, muted: bool) {
    state.me.muted = muted;
    if !muted {
        // Speaking while deafened makes no sense: unmuting turns the sound back on.
        state.me.deafened = false;
    }
    sync_own_activity(state);
}
