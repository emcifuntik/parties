//! What is asked for about a party whose connection was lost: try again at
//! once, or give it up.

use parties_core::ConnectionState;

use super::super::effect::Effect;
use super::super::project::reconnecting_session;
use super::super::source::Sources;
use super::super::view::ViewState;
use super::connect;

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

/// What takes the user out of their voice room for sure. The room is the one
/// the session with the microphone is in or comes back into, and not the one
/// the server last told of: right after a reconnect the session has asked for
/// its room and the server has not answered. A leave asked for then follows
/// the join, and undoes it.
pub fn room_given_up(sources: &Sources) -> Option<Effect> {
    let (party, session) = sources.microphone_session()?;
    session.data.voice.channel_id?;
    let session_key = session.key;
    match session.data.connection {
        ConnectionState::Connected => Some(Effect::LeaveVoice {
            session: session_key,
            party,
        }),
        ConnectionState::Reconnecting { .. } => Some(Effect::Disconnect {
            session: session_key,
        }),
        ConnectionState::Disconnected(_) => None,
    }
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

        // Both are lost.
        lose(&mut sources, 0);
        assert_eq!(
            give_up(&sources),
            [Effect::Disconnect {
                session: SessionKey(1)
            }]
        );

        // In no room there is nothing to give up, lost or not.
        sources.microphone = None;
        assert_eq!(give_up(&sources), []);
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

        // The session has the microphone and wants no room.
        sources.sessions[0].data.voice.channel_id = None;
        assert_eq!(route(&mut view, &sources, Command::GiveUpRoom, NOW), []);
    }
}
