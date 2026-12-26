//! What is asked for about a party whose connection was lost: try again at
//! once, or give it up.

use parties_core::ConnectionState;

use super::super::effect::Effect;
use super::super::project::reconnecting_session;
use super::super::source::Sources;
use super::super::view::ViewState;
use super::{connect, rooms};

/// Connects to a party again without waiting for the next try.
pub fn retry(view: &mut ViewState, sources: &Sources, party: u64) -> Vec<Effect> {
    match sources.session_of(party) {
        Some(session) if !session.data.connection.is_connected() => vec![Effect::Reconnect {
            session: session.key,
        }],
        Some(_) => Vec::new(),
        None => connect(view, sources, party),
    }
}

/// Gives up the party the banner is about.
pub fn cancel(view: &ViewState, sources: &Sources) -> Vec<Effect> {
    reconnecting_session(sources, view)
        .map(|session| vec![Effect::Disconnect { session }])
        .unwrap_or_default()
}

/// Leaves the voice room, and gives up its party with it when that one is
/// lost. The engine hears of the "Leave" either way, and first: it also ends
/// a way into a room of another party that the sources do not show yet.
pub fn give_up_room(view: &mut ViewState, sources: &Sources) -> Vec<Effect> {
    let mut effects = rooms::leave(view, sources);
    effects.extend(lost_party_of_the_room(sources));
    effects
}

/// Ends the tries to get back to the party of the voice room, when it is
/// lost. A user on the way into a room of another party gives up that one,
/// and leaves it as any room.
fn lost_party_of_the_room(sources: &Sources) -> Option<Effect> {
    let (_, session) = sources.microphone_session()?;
    session.data.voice.channel_id?;
    let is_lost = matches!(
        session.data.connection,
        ConnectionState::Reconnecting { .. }
    );
    let goes_elsewhere = sources.on_the_way.is_some_and(|key| key != session.key);
    (is_lost && !goes_elsewhere).then_some(Effect::Disconnect {
        session: session.key,
    })
}

#[cfg(test)]
mod tests {
    use core::time::Duration;

    use parties_proto::v2;

    use super::super::super::source::SessionKey;
    use super::super::super::testing::{LOBBY, ME, MY_SESSION, NOW, one_party, table, voice_state};
    use super::super::route;
    use super::*;
    use crate::commands::Command;

    const LOST: ConnectionState = ConnectionState::Reconnecting {
        attempt: 1,
        retry_in: Duration::from_secs(8),
    };

    /// Two parties. The user is in a room of the first, which has the
    /// microphone, and sees the second.
    fn in_a_room_of_the_other_party() -> (ViewState, Sources) {
        let mut sources = one_party();
        let mut second = sources.sessions[0].clone();
        second.key = SessionKey(2);
        second.party = Some(2);
        sources.sessions.push(second);
        sources.microphone = Some(SessionKey(1));
        let data = &mut sources.sessions[0].data;
        data.voice.channel_id = Some(LOBBY);
        data.voice_states = table(vec![voice_state(MY_SESSION, ME, LOBBY)], |state| {
            state.session_id
        });
        let mut view = ViewState::new(true, "Mila");
        view.front = Some(2);
        (view, sources)
    }

    fn lose(sources: &mut Sources, session: usize) {
        sources.sessions[session].data.connection = LOST;
    }

    #[test]
    fn a_room_is_given_up_with_its_party_and_with_no_other() {
        let (mut view, mut sources) = in_a_room_of_the_other_party();
        let mut give_up = |sources: &Sources| route(&mut view, sources, Command::GiveUpRoom, NOW);

        // The other party is lost, and this one came back a moment ago: the
        // room is left, and the other goes on trying.
        lose(&mut sources, 1);
        assert_eq!(
            give_up(&sources),
            [Effect::LeaveVoice {
                session: SessionKey(1),
                party: 1
            }]
        );

        // Both are lost. The engine hears of the press before the party goes:
        // it may know of a join elsewhere that the window does not yet.
        lose(&mut sources, 0);
        assert_eq!(
            give_up(&sources),
            [
                Effect::LeaveVoice {
                    session: SessionKey(1),
                    party: 1
                },
                Effect::Disconnect {
                    session: SessionKey(1)
                }
            ]
        );

        // They are on the way into a room of the second party meanwhile: that
        // one is given up, and the leave ends the first room as well.
        sources.on_the_way = Some(SessionKey(2));
        assert_eq!(
            give_up(&sources),
            [Effect::LeaveVoice {
                session: SessionKey(1),
                party: 1
            }]
        );
        sources.on_the_way = None;

        // In no room no party is given up, lost or not. The engine hears of
        // the press, as of every "Leave", and has nothing to do for it.
        sources.microphone = None;
        assert_eq!(
            give_up(&sources),
            [Effect::LeaveVoice {
                session: SessionKey(2),
                party: 2
            }]
        );
    }

    #[test]
    fn a_room_the_server_has_not_confirmed_yet_is_left_too() {
        let (mut view, mut sources) = in_a_room_of_the_other_party();
        // Connected again, and the join is on its way.
        sources.sessions[0].data.voice_states =
            table(Vec::new(), |state: &v2::VoiceState| state.session_id);
        assert_eq!(sources.sessions[0].data.own_room(), None);
        assert_eq!(
            route(&mut view, &sources, Command::GiveUpRoom, NOW),
            [Effect::LeaveVoice {
                session: SessionKey(1),
                party: 1
            }]
        );

        // The session has the microphone, is lost and wants no room: it goes
        // on trying to get back.
        lose(&mut sources, 0);
        sources.sessions[0].data.voice.channel_id = None;
        assert_eq!(
            route(&mut view, &sources, Command::GiveUpRoom, NOW),
            [Effect::LeaveVoice {
                session: SessionKey(1),
                party: 1
            }]
        );
    }
}
