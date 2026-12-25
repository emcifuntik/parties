//! Who can be taken to another voice room, and which rooms take them.

use parties_proto::v2::overwrite::Target;

use super::*;
use crate::live::limits::MOVE_SAID_AFTER;
use crate::model::{ListField, MemberMoves, MoveRefusal};

/// A second voice room, and one Jonas may not enter.
const STAGE: u64 = 60;
const CELLAR: u64 = 61;
/// The role of the user, which may move members.
const MODERATOR: u64 = 101;

/// The user and Jonas in the Lobby of a party with three voice rooms. The
/// user holds `held` everywhere besides what everybody holds.
fn party(held: Permissions) -> Sources {
    let mut sources = one_party();
    let party = data(&mut sources);
    let everybody = party.server_permissions;
    party.server_permissions = everybody | held;
    party.roles = table(
        vec![
            role(EVERYONE, "everyone", 0, everybody),
            role(MODERATOR, "Moderator", 2, held),
        ],
        |role| role.id,
    );
    let mut mila = member(ME, "Mila");
    mila.role_ids = vec![MODERATOR];
    party.me = Arc::new(mila.clone());
    party.members = table(vec![mila, member(JONAS, "Jonas")], |member| member.user_id);
    let mut cellar = channel(CELLAR, ChannelKind::Voice, "Cellar");
    cellar.overwrites = vec![
        overwrite(EVERYONE, Permissions::EMPTY, Permissions::CONNECT),
        overwrite(MODERATOR, Permissions::CONNECT, Permissions::EMPTY),
    ];
    party.channels = table(
        vec![
            channel(LOBBY, ChannelKind::Voice, "Lobby"),
            channel(STAGE, ChannelKind::Voice, "Stage"),
            cellar,
            channel(GENERAL, ChannelKind::Text, "general"),
        ],
        |channel| channel.id,
    );
    party.voice_states = table(
        vec![
            voice_state(MY_SESSION, ME, LOBBY),
            voice_state(80, JONAS, LOBBY),
        ],
        |state| state.session_id,
    );
    sources
}

fn overwrite(role: u64, allow: Permissions, deny: Permissions) -> v2::Overwrite {
    v2::Overwrite {
        target: Some(Target::RoleId(role)),
        allow: allow.bits(),
        deny: deny.bits(),
    }
}

fn moves(sources: &Sources) -> MemberMoves {
    project(sources, &on_party(), NOW).moves
}

/// What each room answers for Jonas; `None` when he cannot be held at all.
fn for_jonas(sources: &Sources) -> Option<[Result<(), MoveRefusal>; 3]> {
    let moves = moves(sources);
    let jonas = moves.movable(UserId(JONAS))?;
    Some([LOBBY, STAGE, CELLAR].map(|room| jonas.taken_by(RoomId(room))))
}

#[test]
fn who_may_move_members_holds_them_and_the_rooms_say_who_enters() {
    let sources = party(Permissions::MOVE_MEMBERS);
    assert_eq!(
        for_jonas(&sources),
        Some([
            Err(MoveRefusal::AlreadyThere),
            Ok(()),
            Err(MoveRefusal::MemberMayNotEnter)
        ])
    );
    assert_eq!(for_jonas(&party(Permissions::EMPTY)), None);
    let rooms = moves(&sources)
        .movable(UserId(JONAS))
        .unwrap()
        .rooms
        .clone();
    assert_eq!(rooms, [RoomId(LOBBY)]);
}

#[test]
fn the_rank_and_the_room_somebody_is_in_decide_who_can_be_held() {
    let mut sources = party(Permissions::MOVE_MEMBERS);
    // The owner is above everybody.
    data(&mut sources).owner_id = JONAS;
    assert_eq!(for_jonas(&sources), None);

    // Nobody is taken out of no room.
    let mut sources = party(Permissions::MOVE_MEMBERS);
    let states = vec![voice_state(MY_SESSION, ME, LOBBY)];
    data(&mut sources).voice_states = table(states, |state| state.session_id);
    assert_eq!(for_jonas(&sources), None);

    // Nor while the party is not there to be asked.
    let mut sources = party(Permissions::MOVE_MEMBERS);
    data(&mut sources).connection = ConnectionState::Disconnected(DisconnectReason::Flapping);
    assert_eq!(moves(&sources), MemberMoves::default());
}

#[test]
fn a_full_room_takes_a_moved_member_and_not_the_user_themself() {
    let mut sources = party(Permissions::MOVE_MEMBERS);
    let party = data(&mut sources);
    let mut stage = channel(STAGE, ChannelKind::Voice, "Stage");
    stage.user_limit = 1;
    party.channels = table(
        vec![channel(LOBBY, ChannelKind::Voice, "Lobby"), stage],
        |channel| channel.id,
    );
    party.members = table(
        vec![member(JONAS, "Jonas"), member(9, "Kai"), {
            let mut mila = member(ME, "Mila");
            mila.role_ids = vec![MODERATOR];
            mila
        }],
        |member| member.user_id,
    );
    party.voice_states = table(
        vec![
            voice_state(MY_SESSION, ME, LOBBY),
            voice_state(80, JONAS, LOBBY),
            voice_state(81, 9, STAGE),
        ],
        |state| state.session_id,
    );
    let moves = moves(&sources);
    let taken = |user| moves.movable(UserId(user)).unwrap().taken_by(RoomId(STAGE));
    assert_eq!(taken(JONAS), Ok(()));
    assert_eq!(taken(ME), Err(MoveRefusal::Full));
    assert!(moves.movable(UserId(ME)).unwrap().is_self);
}

#[test]
fn the_list_of_a_card_holds_the_rooms_that_take_the_member_and_no_other() {
    let sources = party(Permissions::MOVE_MEMBERS);
    let mut view = on_party();
    view.profile_card = Some(JONAS);
    view.open_list = Some(ListField::MoveTo);
    let state = project(&sources, &view, NOW);
    let list = state.open_list.expect("the list is open");
    let rooms: Vec<_> = list.options.iter().map(|option| option.room).collect();
    assert_eq!(rooms, [Some(RoomId(STAGE))]);
    assert!(state.profile_card.unwrap().actions.moves);

    // One's own card has no such button, and so no list.
    view.profile_card = Some(ME);
    let state = project(&sources, &view, NOW);
    assert!(!state.profile_card.unwrap().actions.moves);
    assert_eq!(state.open_list, None);
}

#[test]
fn a_member_on_the_way_is_not_held_again_and_a_slow_move_says_so() {
    let sources = party(Permissions::MOVE_MEMBERS);
    let mut view = on_party();
    view.moving
        .begin(1, JONAS, (vec![LOBBY], STAGE), NOW)
        .expect("the first move");
    let state = project(&sources, &view, NOW);
    assert!(state.moves.movable(UserId(JONAS)).is_none());
    let said = |state: &ShellState| state.moves.way_of(UserId(JONAS)).map(|way| way.said);
    assert_eq!(said(&state), Some(false));
    view.moving
        .tick(NOW + i64::try_from(MOVE_SAID_AFTER.as_millis()).unwrap());
    assert_eq!(said(&project(&sources, &view, NOW)), Some(true));
}
