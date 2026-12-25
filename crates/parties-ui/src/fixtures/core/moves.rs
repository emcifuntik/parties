//! Moving a member to another voice room. The fixture's user owns the
//! party: they may move everybody, and every room takes everybody.

use crate::{
    model::{ListField, MemberMoves, Movable, MoveRefusal, OpenList, RoomId, ShellState, UserId},
    msg,
};

/// Who can be moved follows the people of the rooms.
pub(in crate::fixtures) fn follow(state: &mut ShellState) {
    let own = state.me.user;
    let mut movable: Vec<Movable> = state
        .voice_rooms
        .iter()
        .flat_map(|room| {
            room.members
                .iter()
                .map(move |member| (member.user, room.id))
        })
        .map(|(user, room)| Movable {
            user,
            is_self: user == own,
            rooms: vec![room],
            refused: vec![(room, MoveRefusal::AlreadyThere)],
        })
        .collect();
    if !movable.iter().any(|one| one.is_self) {
        movable.push(Movable {
            user: own,
            is_self: true,
            rooms: Vec::new(),
            refused: Vec::new(),
        });
    }
    if let Some(card) = &mut state.profile_card {
        card.actions.moves = movable
            .iter()
            .any(|one| one.user == card.user && !one.is_self);
    }
    state.moves = MemberMoves {
        movable,
        under_way: Vec::new(),
    };
}

/// Opens the list of the rooms that take the member whose card is open.
pub(super) fn open_rooms(state: &mut ShellState) {
    let card = state.profile_card.as_ref().map(|card| card.user);
    let Some(member) = card.and_then(|user| state.moves.movable(user)) else {
        return;
    };
    let rooms = state
        .voice_rooms
        .iter()
        .filter(|room| member.taken_by(room.id).is_ok())
        .map(|room| (room.id, room.name.clone()));
    state.open_list = Some(OpenList::of_rooms(ListField::MoveTo, rooms));
}

pub(super) fn move_member(state: &mut ShellState, user: UserId, to: RoomId) {
    if state
        .open_list
        .as_ref()
        .is_some_and(|list| list.field == ListField::MoveTo)
    {
        state.open_list = None;
    }
    let takes = |member: &Movable| !member.is_self && member.taken_by(to).is_ok();
    if !state.moves.movable(user).is_some_and(takes) {
        return;
    }
    let taken = state.voice_rooms.iter_mut().find_map(|room| {
        let at = room.members.iter().position(|member| member.user == user)?;
        Some(room.members.remove(at))
    });
    let room = state.voice_rooms.iter_mut().find(|room| room.id == to);
    let (Some(member), Some(room)) = (taken, room) else {
        return;
    };
    room.members.push(member);
    let status = msg::member_in_room(&room.name);
    for listed in state
        .members
        .groups
        .iter_mut()
        .flat_map(|group| &mut group.members)
        .filter(|listed| listed.user == user)
    {
        listed.status.clone_from(&status);
    }
}
