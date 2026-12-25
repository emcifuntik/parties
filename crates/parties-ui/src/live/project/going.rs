//! Where the user is on the way to: the voice room they asked for, until the
//! engine has an answer.

use parties_proto::v2::ChannelKind;

use super::super::source::{SessionKey, Sources};
use super::super::view::ViewState;
use crate::model::{GoingInto, PartyId, RoomId, RoomRef, SelfState};

/// `me`, who is on the way to where the last press led.
pub(super) fn heading_there(me: SelfState, sources: &Sources, view: &ViewState) -> SelfState {
    let is_in = |ahead: &RoomRef| {
        let room = me.room.as_ref();
        room.is_some_and(|room| (room.party_id, room.id) == (ahead.party_id, ahead.id))
    };
    let going_into = going_into(sources, view)
        // Pressed again, or let in a moment ago.
        .filter(|going| !going.room().is_some_and(is_in));
    SelfState { going_into, ..me }
}

/// Nobody but the window asks for a room, so its last press says where to. The
/// way ends with the word of the engine about that press, and not with
/// [`Sources::on_the_way`]: what failed may stand there a moment longer.
fn going_into(sources: &Sources, view: &ViewState) -> Option<GoingInto> {
    let press = view.room_presses.ahead()?;
    room_of(sources, view, press.session, press.room)
}

/// `None` when the session is gone, and the way with it.
fn room_of(
    sources: &Sources,
    view: &ViewState,
    session: SessionKey,
    room: u64,
) -> Option<GoingInto> {
    let mut sessions = sources.sessions.iter();
    let session = sessions.find(|kept| kept.key == session)?;
    let party = session.party?;
    let Some(channel) = session.data.channel(room, ChannelKind::Voice) else {
        return Some(GoingInto::Unknown);
    };
    Some(GoingInto::Room(RoomRef {
        party: (view.front != Some(party)).then(|| sources.party_name(party)),
        ..RoomRef::here(RoomId(channel.id), &channel.name, PartyId(party))
    }))
}

#[cfg(test)]
mod tests {
    use parties_core::{RequestError, Table};
    use parties_proto::v2;

    use super::super::super::effect::{Effect, JoinEnd, Outcome};
    use super::super::super::route::{route, settle};
    use super::super::super::testing::{
        self, LOBBY, ME, MY_SESSION, NOW, channel, data, party_data, table, voice_state,
    };
    use super::super::project;
    use super::*;
    use crate::commands::Command;

    /// A second voice room of every party.
    const STAGE: u64 = 60;
    const NIGHT: SessionKey = SessionKey(1);

    fn rooms(named: &[(u64, &str)]) -> Table<u64, v2::Channel> {
        let room = |(id, name): &(u64, &str)| (*id, channel(*id, ChannelKind::Voice, name));
        named.iter().map(room).collect()
    }

    /// Two parties, and the window on the first.
    fn two_parties() -> (ViewState, Sources) {
        let mut sources = testing::sources(vec![
            (1, "Night Shift", Some(party_data("Night Shift"))),
            (2, "Day Shift", Some(party_data("Day Shift"))),
        ]);
        for session in &mut sources.sessions {
            session.data.channels = rooms(&[(LOBBY, "Lobby"), (STAGE, "Stage")]);
        }
        let mut view = ViewState::new(true, "Mila");
        view.front = Some(1);
        (view, sources)
    }

    /// The number of the join a press on `room` asks for. The engine hears of
    /// it.
    fn press(view: &mut ViewState, sources: &mut Sources, room: u64) -> u32 {
        let effects = route(view, sources, Command::JoinRoom(RoomId(room)), NOW);
        let [Effect::JoinVoice(join)] = effects[..] else {
            panic!("{effects:?}");
        };
        sources.on_the_way = Some(join.session);
        join.number
    }

    fn end(view: &mut ViewState, sources: &Sources, number: u32, result: Result<(), RequestError>) {
        settle(
            view,
            sources,
            Outcome::JoinVoice(JoinEnd { number, result }),
            NOW,
        );
    }

    /// The server says that the user is in `room` of the first party.
    fn let_in(sources: &mut Sources, room: u64) {
        data(sources).voice_states = table(vec![voice_state(MY_SESSION, ME, room)], |state| {
            state.session_id
        });
        sources.microphone = Some(NIGHT);
    }

    fn me(view: &ViewState, sources: &Sources) -> SelfState {
        project(sources, view, NOW).me
    }

    fn ahead(view: &ViewState, sources: &Sources) -> Option<String> {
        me(view, sources).room_ahead().map(|room| room.name.clone())
    }

    #[test]
    fn a_press_leads_to_its_room_until_it_is_answered() {
        let (mut view, mut sources) = two_parties();
        assert_eq!(me(&view, &sources).going_into, None);
        let effects = route(&mut view, &sources, Command::JoinRoom(RoomId(LOBBY)), NOW);
        assert_eq!(effects.len(), 1);
        // At once: the engine has not said a word yet.
        assert_eq!(sources.on_the_way, None);
        let me_now = me(&view, &sources);
        let lobby = RoomRef::here(RoomId(LOBBY), "Lobby", PartyId(1));
        assert_eq!(me_now.room_ahead(), Some(&lobby));
        assert!(me_now.can_leave() && me_now.room.is_none(), "{me_now:?}");

        // The server lets them in, and then the answer comes.
        sources.on_the_way = Some(NIGHT);
        let_in(&mut sources, LOBBY);
        let me_now = me(&view, &sources);
        assert_eq!((me_now.going_into, me_now.room), (None, Some(lobby)));
        let number = view.room_presses.ahead().expect("it is waited for").number;
        end(&mut view, &sources, number, Ok(()));
        sources.on_the_way = None;
        assert_eq!(me(&view, &sources).going_into, None);
    }

    #[test]
    fn a_refused_press_leads_nowhere_whatever_the_engine_still_says() {
        let (mut view, mut sources) = two_parties();
        let number = press(&mut view, &mut sources, LOBBY);
        end(&mut view, &sources, number, Err(RequestError::TimedOut));
        assert_eq!(sources.on_the_way, Some(NIGHT));
        let me = me(&view, &sources);
        assert!(!me.can_leave(), "{me:?}");
        assert_eq!(view.toasts.len(), 1, "and it is said");
    }

    #[test]
    fn a_leave_ends_the_way_at_once() {
        let (mut view, mut sources) = two_parties();
        let number = press(&mut view, &mut sources, LOBBY);
        route(&mut view, &sources, Command::GiveUpRoom, NOW);
        assert_eq!(sources.on_the_way, Some(NIGHT), "it has not heard yet");
        assert!(!me(&view, &sources).can_leave());
        end(&mut view, &sources, number, Ok(()));
        assert!(!me(&view, &sources).can_leave());
    }

    #[test]
    fn the_last_press_counts_and_not_the_end_of_one_before() {
        let (mut view, mut sources) = two_parties();
        let first = press(&mut view, &mut sources, LOBBY);
        let second = press(&mut view, &mut sources, STAGE);
        assert_eq!(ahead(&view, &sources).as_deref(), Some("Stage"));
        end(&mut view, &sources, first, Ok(()));
        assert_eq!(ahead(&view, &sources).as_deref(), Some("Stage"));
        end(&mut view, &sources, second, Ok(()));
        assert_eq!(ahead(&view, &sources), None);

        // The same room, given up and pressed again, is another way there.
        let first = press(&mut view, &mut sources, LOBBY);
        route(&mut view, &sources, Command::LeaveRoom, NOW);
        press(&mut view, &mut sources, LOBBY);
        end(&mut view, &sources, first, Ok(()));
        assert_eq!(ahead(&view, &sources).as_deref(), Some("Lobby"));
    }

    #[test]
    fn a_user_stays_in_their_room_on_the_way_into_another() {
        let (mut view, mut sources) = two_parties();
        let_in(&mut sources, LOBBY);
        press(&mut view, &mut sources, STAGE);
        let now = me(&view, &sources);
        assert_eq!(now.room.as_ref().map(|room| room.id), Some(RoomId(LOBBY)));
        assert_eq!(now.room_ahead().map(|room| room.id), Some(RoomId(STAGE)));
        // Back into the one they are in: there is no way to go.
        press(&mut view, &mut sources, LOBBY);
        assert_eq!(me(&view, &sources).going_into, None);
    }

    #[test]
    fn a_room_of_another_party_has_its_name() {
        let (mut view, mut sources) = two_parties();
        press(&mut view, &mut sources, LOBBY);
        // They look at the second party meanwhile.
        view.front = Some(2);
        let now = me(&view, &sources);
        let room = now.room_ahead().expect("they are on the way");
        assert_eq!(room.party.as_deref(), Some("Night Shift"));
        assert_eq!(room.party_id, PartyId(1));
        // And at none.
        view.front = None;
        let now = me(&view, &sources);
        assert_eq!(now.room_ahead(), Some(room));
    }

    #[test]
    fn a_way_nobody_can_name_is_still_one() {
        let (mut view, mut sources) = two_parties();
        // The room is taken out of the party on the way there.
        press(&mut view, &mut sources, STAGE);
        data(&mut sources).channels = rooms(&[(LOBBY, "Lobby")]);
        let now = me(&view, &sources);
        assert_eq!(now.going_into, Some(GoingInto::Unknown));
        assert!(now.can_leave() && now.room_ahead().is_none());
        // And the party goes.
        sources.sessions.remove(0);
        assert_eq!(me(&view, &sources).going_into, None);
    }
}
