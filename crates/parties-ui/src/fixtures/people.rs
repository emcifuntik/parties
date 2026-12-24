//! Fixture data of people: a voice room by how many are in it, and members
//! nothing is known of.

use super::{Pictures, ROOM_GENERAL, glass_room, glass_shell, music::music_of};
use crate::model::{Avatar, RoomActivity, RoomMember, ShellState, UserId};

/// The first id of the people who are in the room besides those of the
/// fixture.
const MORE_FROM: u64 = 100;
/// Their names, over and over.
const MORE: [&str; 3] = ["Nadia", "Oleg", "Kai"];
/// The members of [`glass_quiet_members`] without a line: two who are online
/// and two who are not.
const QUIET: [u64; 4] = [4, 6, 8, 10];

/// The voice room with `count` people in it and no stream: those of the
/// fixture first, the user before all, and then as many more as it takes.
/// With `music`, the last of them shares some.
pub fn glass_people(pictures: &Pictures, count: usize, music: bool) -> ShellState {
    let mut state = glass_room(pictures);
    let Some(room) = state
        .voice_rooms
        .iter_mut()
        .find(|room| room.id == ROOM_GENERAL)
    else {
        return state;
    };
    room.streams.clear();
    let names = MORE.into_iter().cycle();
    let more = (MORE_FROM..).zip(names).map(|(id, name)| RoomMember {
        user: UserId(id),
        name: name.to_owned(),
        avatar: Avatar::monogram(name),
        activity: RoomActivity::Listening,
    });
    let missing = count.saturating_sub(room.members.len());
    room.members.extend(more.take(missing));
    room.members.truncate(count);
    let last = room.members.last().map(|member| member.user);
    room.streams.extend(last.filter(|_| music).map(music_of));
    state
}

/// The party with members the members panel has no second line for, as a live
/// party has them: online and in no room, or offline since nobody knows when.
pub fn glass_quiet_members(pictures: &Pictures) -> ShellState {
    let mut state = glass_shell(pictures);
    for group in &mut state.members.groups {
        for member in &mut group.members {
            if QUIET.contains(&member.user.0) {
                member.status.clear();
            }
        }
    }
    state
}
