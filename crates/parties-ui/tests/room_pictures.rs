//! Headless tests of the pictures of people while what they stand in comes,
//! goes and moves: a member who goes from voice room to voice room, a row
//! that leaves with its animation, a card that takes the place of another.
//! Everybody has the same picture: that is when the toolkit takes one
//! place's picture for another's.

mod common;

use std::time::Duration;

use common::Harness;
use lurq::{images::wait_for_decoded_images, layout::quad::QuadContent};
use parties_ui::{
    fixtures::{self, Pictures, sample_picture},
    model::{
        ChatItem, Member, MemberActions, MemberKey, ProfileCard, RoomActivity, RoomMember, RoomRef,
        ShellState, UserId,
    },
};

/// Somebody who is not the user.
const ZED: UserId = UserId(991);

/// Gives everybody the window shows a picture.
fn pictured(mut state: ShellState) -> ShellState {
    state.me.avatar.picture = Some(sample_picture());
    let rooms = state
        .voice_rooms
        .iter_mut()
        .flat_map(|room| &mut room.members);
    let panel = state
        .members
        .groups
        .iter_mut()
        .flat_map(|group| &mut group.members);
    let faces = rooms
        .map(|member| &mut member.avatar)
        .chain(panel.map(|member| &mut member.avatar));
    for face in faces {
        face.picture = Some(sample_picture());
    }
    for item in &mut state.chat.items {
        if let ChatItem::Message(message) = item {
            message.avatar.picture = Some(sample_picture());
        }
    }
    state
}

/// The state with `user` in the voice room number `room` and in no other.
fn in_room(mut state: ShellState, user: UserId, room: usize, activity: RoomActivity) -> ShellState {
    let is_self = user == state.me.user;
    for other in &mut state.voice_rooms {
        other.members.retain(|member| member.user != user);
    }
    let name = if is_self {
        state.me.name.clone()
    } else {
        "Zed".to_owned()
    };
    let into = &mut state.voice_rooms[room];
    into.members.push(RoomMember {
        user,
        name,
        avatar: state.me.avatar.clone(),
        activity,
    });
    if is_self {
        state.me.room = Some(RoomRef::here(
            into.id,
            into.name.clone(),
            fixtures::NIGHT_SHIFT,
        ));
    }
    state
}

/// The state with the card of a member of the panel open.
fn with_card_of(mut state: ShellState, member: &Member) -> ShellState {
    state.profile_card = Some(ProfileCard {
        user: member.user,
        name: member.name.clone(),
        avatar: member.avatar.clone(),
        presence: member.presence,
        is_self: false,
        role: None,
        status: member.status.clone(),
        member_since: "14 Mar 2026".to_owned(),
        key: MemberKey::Software,
        fingerprint: String::new(),
        joined_with: String::new(),
        volume: 100,
        muted_for_me: false,
        server_muted: false,
        actions: MemberActions::default(),
    });
    state
}

/// A window at rest on `state`, its pictures decoded.
fn window(state: ShellState) -> Harness {
    let mut shell = Harness::moving(state);
    assert!(wait_for_decoded_images(Duration::from_secs(20)));
    shell.pass();
    shell.settle();
    shell
}

/// Where pictures are painted, in whole pixels.
fn pictures(shell: &Harness) -> Vec<[i32; 4]> {
    let painted = shell.tree.painted_quads().into_iter();
    let mut places: Vec<_> = painted
        .filter(|quad| matches!(quad.content, QuadContent::Image { .. }))
        .map(|quad| [quad.y, quad.x, quad.width, quad.height].map(|side| side.round() as i32))
        .collect();
    places.sort_unstable();
    places
}

/// How many pictures are painted inside the element `id`.
fn pictures_in(shell: &mut Harness, id: &str) -> usize {
    let (left, top, width, height) = shell.bounds(id);
    let inside = |at: i32, from: f32, length: f32| {
        let at = at as f32;
        at >= from - 1.0 && at < from + length
    };
    let places = pictures(shell).into_iter();
    places
        .filter(|[y, x, ..]| inside(*x, left, width) && inside(*y, top, height))
        .count()
}

/// Shows `states` one after the other in one window. At rest on each it
/// must show the pictures a window that opens on that state shows.
fn assert_same_pictures_as_when_opened(what: &str, states: &[ShellState]) {
    let mut shell = window(states[0].clone());
    for (step, state) in states.iter().enumerate().chain(states.iter().enumerate()) {
        shell.model.apply(state.clone());
        shell.pass();
        shell.settle();
        let opened = pictures(&window(state.clone()));
        assert!(!opened.is_empty());
        assert_eq!(pictures(&shell), opened, "{what}, step {step}");
    }
}

#[test]
fn a_member_keeps_their_picture_from_room_to_room() {
    let base = fixtures::glass_shell(&Pictures::none());
    let me = base.me.user;
    let rooms = base.voice_rooms.len();
    assert!(rooms > 1);
    let own = |room: usize, activity| in_room(pictured(base.clone()), me, room, activity);
    let mut shell = window(own(0, RoomActivity::Listening));
    let activities = [
        RoomActivity::Listening,
        RoomActivity::Speaking,
        RoomActivity::Muted,
    ];
    let mut missing = Vec::new();
    // At every pace: before the row that left is gone, and after.
    for pause in [0, 16, 60, 120, 200, 1_000] {
        for hop in 0..12 {
            shell
                .model
                .apply(own(hop % rooms, activities[hop % activities.len()]));
            shell.pass();
            shell.advance(pause);
            let row = pictures_in(&mut shell, "own-room-row");
            let block = pictures_in(&mut shell, "profile-line");
            if (row, block) != (1, 1) {
                missing.push((pause, hop, row, block));
            }
        }
    }
    assert!(missing.is_empty(), "{missing:?}");
}

/// What somebody else sees of a member who jumps.
#[test]
fn another_member_keeps_their_picture_from_room_to_room() {
    let base = pictured(fixtures::glass_shell(&Pictures::none()));
    let state = in_room(base.clone(), base.me.user, 0, RoomActivity::Muted);
    let other = |room: usize| in_room(state.clone(), ZED, room, RoomActivity::Listening);
    let hops: Vec<_> = [0, 1, 2, 0, 2].map(other).into();
    assert_same_pictures_as_when_opened("another member's hops", &hops);
}

#[test]
fn a_picture_stays_while_only_its_row_changes() {
    let base = pictured(fixtures::glass_shell(&Pictures::none()));
    let me = base.me.user;
    let mut shell = window(in_room(base.clone(), me, 0, RoomActivity::Listening));
    let before = pictures(&shell);
    for activity in [
        RoomActivity::Speaking,
        RoomActivity::Listening,
        RoomActivity::Muted,
        RoomActivity::Deafened,
        RoomActivity::SharingScreen,
    ] {
        let mut state = in_room(base.clone(), me, 0, activity);
        state.members.groups[0].members[0].speaking = activity == RoomActivity::Speaking;
        shell.model.apply(state);
        // In the very pass that draws the change: a picture that is loaded
        // anew is not there before a later one.
        shell.pass();
        assert_eq!(pictures(&shell), before, "{activity:?}");
        shell.advance(40);
        assert_eq!(pictures(&shell), before, "{activity:?}, on the way");
    }
}

#[test]
fn the_members_panel_keeps_its_pictures_as_members_move_and_leave() {
    // A member goes to another group, one is gone, and all are back.
    let base = pictured(fixtures::glass_shell(&Pictures::none()));
    let groups = base.members.groups.len();
    assert!(groups > 1);
    let mut moved = base.clone();
    let member = moved.members.groups[groups - 1].members.remove(0);
    moved.members.groups[0].members.push(member);
    let mut gone = moved.clone();
    gone.members.groups[0].members.remove(0);
    let states = [base.clone(), moved, gone, base.clone()];
    assert_same_pictures_as_when_opened("the members panel", &states);
}

#[test]
fn the_tiles_of_a_room_keep_their_pictures_as_people_come_and_go() {
    let room = pictured(fixtures::glass_room(&Pictures::none()));
    let mut fewer = room.clone();
    let left = fewer.voice_rooms[0].members.remove(0);
    let mut last = fewer.clone();
    last.voice_rooms[0].members.push(left);
    let states = [room.clone(), fewer, last, room];
    assert_same_pictures_as_when_opened("the tiles of a room", &states);
}

#[test]
fn the_card_that_takes_the_place_of_another_has_its_picture() {
    let base = pictured(fixtures::glass_shell(&Pictures::none()));
    let people: Vec<_> = base
        .members
        .groups
        .iter()
        .flat_map(|group| &group.members)
        .collect();
    let states = [
        with_card_of(base.clone(), people[1]),
        with_card_of(base.clone(), people[2]),
        base.clone(),
    ];
    assert_same_pictures_as_when_opened("the card of a member", &states);
}

#[test]
fn messages_keep_their_pictures_when_one_is_deleted() {
    let base = pictured(fixtures::glass_shell(&Pictures::none()));
    let mut shorter = base.clone();
    let first = shorter
        .chat
        .items
        .iter()
        .position(|item| matches!(item, ChatItem::Message(_)));
    shorter.chat.items.remove(first.expect("a message"));
    assert_same_pictures_as_when_opened("messages", &[base.clone(), shorter, base]);
}
