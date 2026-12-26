//! What a party hears each time the client is signed in to it: for the
//! first time, or again after a loss.

use parties_proto::v2;

use super::super::effect::{Effect, PartyRequest, Then};
use super::super::source::{SessionSource, Sources};
use super::ask;
use crate::msg;

/// The effects for the sessions that are signed in now and were not
/// `before`.
pub(super) fn signed_in(before: &[SessionSource], after: &Sources) -> Vec<Effect> {
    let mut effects = Vec::new();
    let has_connected = |session: &SessionSource| {
        let is_connected = |of: &SessionSource| of.data.connection.is_connected();
        let same = before.iter().find(|old| old.key == session.key);
        is_connected(session) && !same.is_some_and(is_connected)
    };
    // "Do not disturb" is a state of the client: every party hears of it
    // each time the client is signed in to it, again after a loss too.
    if after.client.settings.app.do_not_disturb {
        for session in &after.sessions {
            if let Some(party) = session.party
                && has_connected(session)
            {
                effects.push(ask(
                    party,
                    session,
                    PartyRequest::SetPresence(v2::SetPresence {
                        presence: v2::Presence::DoNotDisturb as i32,
                    }),
                    msg::failed_change_status(),
                    Then::Nothing,
                ));
            }
        }
    }
    // A passkey or a hardware key the party does not hold yet is linked to
    // it each time the client is signed in to it: a party that was away
    // when the key was added, and one that was joined since. It is an
    // effect of its own, after the session is shown: entering a party
    // does not wait for it.
    if after
        .client
        .identity
        .as_ref()
        .is_some_and(|identity| !identity.keys.is_empty())
    {
        for session in &after.sessions {
            if has_connected(session) {
                effects.push(Effect::LinkKeys {
                    session: session.key,
                });
            }
        }
    }
    effects
}
