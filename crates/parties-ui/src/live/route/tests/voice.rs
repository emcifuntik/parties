//! What is done to a member in a voice room, the server mute and taking them
//! to another one: what the party is asked, and what is said when it does not
//! work.

use super::*;
use crate::live::route::moves_upkeep;
use crate::model::{MoveUnderWay, RoomId};

/// Another voice room, and one Jonas may not enter.
const STAGE: u64 = 60;
const CELLAR: u64 = 61;
const MODERATOR: u64 = 101;
/// The session Jonas has in a voice room.
const HIS_SESSION: u64 = 80;

/// The user, who may move members, and Jonas in the Lobby.
fn party() -> Sources {
    let mut sources = one_party();
    let party = data(&mut sources);
    let everybody = party.server_permissions;
    let moving = Permissions::MOVE_MEMBERS;
    party.server_permissions = everybody | moving;
    party.roles = table(
        vec![
            role(EVERYONE, "everyone", 0, everybody),
            role(
                MODERATOR,
                "Moderator",
                2,
                moving | Permissions::ADMINISTRATOR,
            ),
        ],
        |role| role.id,
    );
    let mut mila = member(ME, "Mila");
    mila.role_ids = vec![MODERATOR];
    party.me = Arc::new(mila.clone());
    party.members = table(vec![mila, member(JONAS, "Jonas")], |member| member.user_id);
    let mut cellar = channel(CELLAR, ChannelKind::Voice, "Cellar");
    cellar.overwrites = vec![v2::Overwrite {
        target: Some(v2::overwrite::Target::RoleId(EVERYONE)),
        allow: 0,
        deny: Permissions::CONNECT.bits(),
    }];
    party.channels = table(
        vec![
            channel(LOBBY, ChannelKind::Voice, "Lobby"),
            channel(STAGE, ChannelKind::Voice, "Stage"),
            cellar,
            channel(GENERAL, ChannelKind::Text, "general"),
        ],
        |channel| channel.id,
    );
    sources
}

/// The party with Jonas in `rooms`, one session in each, and the user in the
/// Lobby.
fn with_jonas_in(rooms: &[u64]) -> Sources {
    let mut sources = party();
    let mut states = vec![voice_state(MY_SESSION, ME, LOBBY)];
    states.extend(
        (HIS_SESSION..)
            .zip(rooms)
            .map(|(session, room)| voice_state(session, JONAS, *room)),
    );
    data(&mut sources).voice_states = table(states, |state| state.session_id);
    sources
}

fn to(room: u64) -> AdminCommand {
    AdminCommand::MoveMember {
        user: UserId(JONAS),
        room: RoomId(room),
    }
}

/// What the party answered to the move of `ask`.
fn answer(
    view: &mut ViewState,
    sources: &Sources,
    ask: &Ask,
    result: Result<Answer, RequestError>,
) {
    let outcome = Outcome::Request {
        party: ask.party,
        failed: ask.failed.clone(),
        then: ask.then.clone(),
        result,
    };
    settle(view, sources, outcome, NOW);
}

fn under_way(view: &ViewState, sources: &Sources) -> Vec<MoveUnderWay> {
    project(sources, view, NOW).moves.under_way
}

#[test]
fn a_move_asks_the_party_once_for_every_session_of_the_member() {
    let sources = with_jonas_in(&[LOBBY]);
    let mut view = on_party();
    let effects = admin(&mut view, &sources, to(STAGE));
    let ask = request(&effects);
    assert_eq!(
        ask.request,
        PartyRequest::MoveMember(v2::MoveMember {
            user_id: JONAS,
            channel_id: STAGE,
            session_id: 0,
        })
    );
    let there = under_way(&view, &sources);
    assert_eq!(there.len(), 1);
    assert_eq!((there[0].user, there[0].to), (UserId(JONAS), RoomId(STAGE)));
    // He is on the way: nothing asks for him again.
    assert!(admin(&mut view, &sources, to(STAGE)).is_empty());
    assert!(view.toasts.is_empty(), "a move that goes well says nothing");
}

#[test]
fn a_move_is_over_when_the_member_is_seen_elsewhere() {
    let sources = with_jonas_in(&[LOBBY]);
    let mut view = on_party();
    let effects = admin(&mut view, &sources, to(STAGE));
    answer(&mut view, &sources, request(&effects), Ok(Answer::Done));
    moves_upkeep(&mut view, &sources, NOW);
    assert_eq!(
        under_way(&view, &sources).len(),
        1,
        "the window still has him in the Lobby"
    );
    let there = with_jonas_in(&[STAGE]);
    moves_upkeep(&mut view, &there, NOW);
    assert!(under_way(&view, &there).is_empty());
    assert!(view.toasts.is_empty());
}

#[test]
fn a_room_that_refuses_him_is_not_asked_for_and_the_user_is_told() {
    let sources = with_jonas_in(&[LOBBY]);
    let mut view = on_party();
    assert!(admin(&mut view, &sources, to(CELLAR)).is_empty());
    assert_eq!(
        texts(&view),
        [(
            "Could not move Jonas. They cannot enter that room.",
            ToastKind::Failed
        )]
    );
    // Where he already is there is nothing to do, and nothing to say.
    assert!(admin(&mut view, &sources, to(LOBBY)).is_empty());
    assert_eq!(view.toasts.len(), 1);
    assert!(under_way(&view, &sources).is_empty());
}

#[test]
fn a_refusal_of_the_party_ends_the_move_and_says_why() {
    let gate = || RequestError::FailedPrecondition {
        message: String::new(),
    };
    let denied = RequestError::PermissionDenied {
        missing: Permissions::CONNECT,
        rule: None,
        message: String::new(),
    };
    for (error, rooms, why) in [
        (gate(), vec![LOBBY], "They cannot enter that room."),
        (gate(), Vec::new(), "They are no longer in a voice room."),
        (denied, vec![LOBBY], "You cannot enter that room."),
    ] {
        let mut view = on_party();
        let effects = admin(&mut view, &with_jonas_in(&[LOBBY]), to(STAGE));
        let now = with_jonas_in(&rooms);
        answer(&mut view, &now, request(&effects), Err(error));
        let said = format!("Could not move Jonas. {why}");
        assert_eq!(texts(&view), [(said.as_str(), ToastKind::Failed)]);
        assert!(under_way(&view, &now).is_empty(), "{why}");
    }
}

#[test]
fn a_lost_connection_ends_the_move() {
    for lost in [RequestError::Disconnected, RequestError::NotConnected] {
        ends_with_the_connection(&lost);
    }
}

fn ends_with_the_connection(lost: &RequestError) {
    let mut sources = with_jonas_in(&[LOBBY]);
    let effects = |view: &mut ViewState, sources: &Sources| admin(view, sources, to(STAGE));
    let mut view = on_party();
    let first = effects(&mut view, &sources);
    data(&mut sources).connection = ConnectionState::Disconnected(DisconnectReason::Flapping);
    moves_upkeep(&mut view, &sources, NOW);
    answer(&mut view, &sources, request(&first), Err(lost.clone()));
    assert!(view.toasts.is_empty(), "the banner says it: {lost:?}");
    data(&mut sources).connection = ConnectionState::Connected;
    assert!(under_way(&view, &sources).is_empty());

    // The answer may also come before the window hears of the connection.
    let second = effects(&mut view, &sources);
    answer(&mut view, &sources, request(&second), Err(lost.clone()));
    assert!(under_way(&view, &sources).is_empty());
    assert!(view.toasts.is_empty(), "{lost:?}");
}

/// The first move was seen to be over, by Jonas himself, before it was
/// answered.
#[test]
fn a_late_answer_settles_the_move_it_answers_and_no_other() {
    let denied = RequestError::FailedPrecondition {
        message: String::new(),
    };
    for late in [Ok(Answer::Done), Err(denied)] {
        let mut view = on_party();
        let first = admin(&mut view, &with_jonas_in(&[LOBBY]), to(STAGE));
        let now = with_jonas_in(&[STAGE]);
        moves_upkeep(&mut view, &now, NOW);
        let second = admin(&mut view, &now, to(LOBBY));
        answer(&mut view, &now, request(&first), late);
        let long = NOW + 60_000;
        settle(&mut view, &now, Outcome::Tick, long);
        let on_the_way = under_way(&view, &now);
        assert_eq!(on_the_way.len(), 1, "the second waits for its answer");
        assert_eq!(on_the_way[0].to, RoomId(LOBBY));
        assert!(view.toasts.is_empty(), "and nothing is said of it");

        let failed = Err(RequestError::TimedOut);
        answer(&mut view, &now, request(&second), failed);
        assert!(under_way(&view, &now).is_empty());
        assert_eq!(view.toasts.len(), 1);
    }
}

#[test]
fn the_list_of_the_card_moves_by_the_room_and_leaves_the_card() {
    let sources = with_jonas_in(&[LOBBY]);
    let mut view = on_party();
    view.profile_card = Some(JONAS);
    go(&mut view, &sources, Command::OpenList(ListField::MoveTo));
    assert_eq!(view.open_list, Some(ListField::MoveTo));
    let effects = go(&mut view, &sources, Command::ChooseListOption(0));
    assert!(matches!(
        &request(&effects).request,
        PartyRequest::MoveMember(asked) if asked.channel_id == STAGE
    ));
    assert_eq!(view.open_list, None);
    assert_eq!(view.profile_card, Some(JONAS), "the card stays");
}

#[test]
fn the_list_goes_with_the_voice_of_the_member() {
    let sources = with_jonas_in(&[LOBBY]);
    let mut view = on_party();
    view.profile_card = Some(JONAS);
    go(&mut view, &sources, Command::OpenList(ListField::MoveTo));
    let gone = with_jonas_in(&[]);
    moves_upkeep(&mut view, &gone, NOW);
    assert_eq!(view.open_list, None);
    // And with nobody to move it does not open.
    go(&mut view, &gone, Command::OpenList(ListField::MoveTo));
    assert_eq!(view.open_list, None);
}

#[test]
fn the_server_mute_closes_the_menu_and_asks_the_party() {
    let sources = one_party();
    let mut view = on_party();
    admin(
        &mut view,
        &sources,
        AdminCommand::ToggleMemberMenu(UserId(JONAS)),
    );
    let effects = admin(
        &mut view,
        &sources,
        AdminCommand::SetServerMute(UserId(JONAS), true),
    );
    assert_eq!(view.admin.member_menu, None);
    let ask = request(&effects);
    assert_eq!(
        ask.request,
        PartyRequest::ServerMute(v2::ServerMute {
            user_id: JONAS,
            muted: true
        })
    );
    assert_eq!(ask.failed, "Could not mute Jonas.");
}
