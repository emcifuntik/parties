//! Going into a voice room and out of it, on sources made by hand.

use parties_proto::v2::ChannelKind;

use super::super::effect::RoomJoin;
use super::super::project::project;
use super::super::source::SessionKey;
use super::super::testing::{
    self, GENERAL, LOBBY, ME, MY_SESSION, NOW, channel, data, one_party, party_data, table,
    voice_state,
};
use super::*;

/// A second voice room.
const STAGE: u64 = 60;

/// The window on the party with the id 1.
fn on_party() -> ViewState {
    let mut view = ViewState::new(true, "Mila");
    view.front = Some(1);
    view.view = View::Party(PartyId(1));
    view
}

fn go(view: &mut ViewState, sources: &Sources, command: Command) -> Vec<Effect> {
    route(view, sources, command, NOW)
}

/// The server says that the user is in the lobby.
fn in_the_lobby(data: &mut PartyData) {
    data.voice_states = table(vec![voice_state(MY_SESSION, ME, LOBBY)], |state| {
        state.session_id
    });
}

/// The press with this number, which asks for `room`.
fn joins(number: u32, room: u64) -> [Effect; 1] {
    [Effect::JoinVoice(RoomJoin {
        number,
        session: SessionKey(1),
        party: 1,
        channel: room,
    })]
}

fn leaves(party: u64) -> Effect {
    Effect::LeaveVoice {
        session: SessionKey(u32::try_from(party).expect("small")),
        party,
    }
}

#[test]
fn joining_and_leaving_a_room_are_requests() {
    let mut sources = one_party();
    let mut view = on_party();

    let effects = go(&mut view, &sources, Command::JoinRoom(RoomId(LOBBY)));
    assert_eq!(effects, joins(1, LOBBY));
    assert_eq!(view.center, CenterView::Room);
    // A text channel is no room.
    assert!(go(&mut view, &sources, Command::JoinRoom(RoomId(GENERAL))).is_empty());

    in_the_lobby(data(&mut sources));
    go(&mut view, &sources, Command::ShowChat);
    go(&mut view, &sources, Command::ShowRoom);
    assert_eq!(view.center, CenterView::Room);

    view.open_menu = Some(VoiceBlockMenu::Stream);
    assert_eq!(
        go(&mut view, &sources, Command::LeaveRoom),
        [leaves(1)],
        "once, though the party in front is the one of the voice"
    );
    assert_eq!((view.center, view.open_menu), (CenterView::Chat, None));
}

#[test]
fn a_press_back_is_not_dropped_while_another_join_is_not_answered() {
    let mut sources = one_party();
    let mut view = on_party();
    let session = data(&mut sources);
    let rooms = [(LOBBY, "Lobby"), (STAGE, "Stage")];
    session.channels = rooms
        .map(|(id, name)| (id, channel(id, ChannelKind::Voice, name)))
        .into_iter()
        .collect();
    in_the_lobby(session);

    assert_eq!(
        go(&mut view, &sources, Command::JoinRoom(RoomId(STAGE))),
        joins(1, STAGE)
    );
    // The server still says the lobby: the user wants to stay there.
    assert_eq!(
        go(&mut view, &sources, Command::JoinRoom(RoomId(LOBBY))),
        joins(2, LOBBY)
    );
}

#[test]
fn leave_is_one_request_wherever_the_user_is_or_is_going() {
    let mut view = on_party();
    // Two parties, and the user in a room of neither. A join that was pressed
    // a moment ago is not in the sources yet: the session is told all the
    // same, and the engine knows.
    let parties = |elsewhere| {
        testing::sources(vec![
            (1, "Night Shift", Some(party_data("Night Shift"))),
            (2, "Day Shift", Some(elsewhere)),
        ])
    };
    let mut sources = parties(party_data("Day Shift"));
    let leave = |view: &mut ViewState, sources: &Sources| go(view, sources, Command::LeaveRoom);
    assert_eq!(leave(&mut view, &sources), [leaves(1)]);
    assert!(!project(&sources, &view, NOW).me.can_leave());

    // On the way into a room of a party that is not in front.
    sources.on_the_way = Some(SessionKey(2));
    view.room_presses.into_room(SessionKey(2), LOBBY);
    let me = project(&sources, &view, NOW).me;
    assert!(me.can_leave() && me.room.is_none(), "{me:?}");
    assert_eq!(leave(&mut view, &sources), [leaves(2)]);

    // In a room of the one, on the way into one of the other.
    let mut elsewhere = party_data("Day Shift");
    in_the_lobby(&mut elsewhere);
    let mut sources = parties(elsewhere);
    sources.microphone = Some(SessionKey(2));
    sources.on_the_way = Some(SessionKey(1));
    assert_eq!(leave(&mut view, &sources), [leaves(2)]);

    // Without a session there is nobody to tell.
    let nobody = testing::sources(Vec::new());
    assert!(leave(&mut view, &nobody).is_empty());
}

#[test]
fn the_room_one_is_in_clicked_again_only_comes_into_view() {
    let mut sources = one_party();
    let mut view = on_party();
    in_the_lobby(data(&mut sources));
    view.center = CenterView::Chat;
    view.open_menu = Some(VoiceBlockMenu::Stream);
    // What the session does with it is nothing, when it is at rest.
    assert_eq!(
        go(&mut view, &sources, Command::JoinRoom(RoomId(LOBBY))),
        joins(1, LOBBY)
    );
    assert_eq!(view.center, CenterView::Room);
}
