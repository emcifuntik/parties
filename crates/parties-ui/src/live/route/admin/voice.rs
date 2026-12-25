//! What a moderator does to a member's voice: the mute for everyone, and
//! the move to another room.

use parties_core::RequestError;
use parties_perm::Permissions;
use parties_proto::v2;

use super::super::super::effect::{Effect, PartyRequest, Then};
use super::super::super::project::{rooms_of, rooms_to_choose, take_into};
use super::super::super::source::{SessionSource, Sources};
use super::super::super::text;
use super::super::super::view::{NotBegun, ViewState};
use super::super::{ask, front};
use super::name_of;
use crate::l10n::sentences;
use crate::model::{ListField, MoveRefusal};
use crate::msg;

pub(super) fn server_mute(
    view: &mut ViewState,
    (party, session): (u64, &SessionSource),
    user: u64,
    muted: bool,
) -> Vec<Effect> {
    view.admin.member_menu = None;
    let name = name_of(view, &session.data, party, user);
    vec![ask(
        party,
        session,
        PartyRequest::ServerMute(v2::ServerMute {
            user_id: user,
            muted,
        }),
        if muted {
            msg::failed_mute_member(&name)
        } else {
            msg::failed_unmute_member(&name)
        },
        Then::Nothing,
    )]
}

/// Takes a member to another voice room. A room that is known to refuse
/// them is not asked for: the user is told why. What the client cannot tell
/// the party decides.
pub(in crate::live::route) fn move_member(
    view: &mut ViewState,
    sources: &Sources,
    (user, room): (u64, u64),
    now_ms: i64,
) -> Vec<Effect> {
    if view.open_list == Some(ListField::MoveTo) {
        view.open_list = None;
    }
    let Some((party, session)) = front(view, sources) else {
        return Vec::new();
    };
    let failed = msg::failed_move_member(&name_of(view, &session.data, party, user));
    match take_into(session, sources, view, (user, room), now_ms) {
        Some(Err(MoveRefusal::AlreadyThere)) => return Vec::new(),
        Some(Err(refusal)) => {
            view.failed(sentences(&failed, why_refused(refusal)), now_ms);
            return Vec::new();
        }
        Some(Ok(())) | None => {}
    }
    let way = (rooms_of(&session.data, user), room);
    let number = match view.moving.begin(party, user, way, now_ms) {
        Ok(number) => number,
        Err(NotBegun::UnderWay) => return Vec::new(),
        Err(NotBegun::TooMany) => {
            view.failed(msg::too_busy(), now_ms);
            return Vec::new();
        }
    };
    vec![ask(
        party,
        session,
        PartyRequest::MoveMember(v2::MoveMember {
            user_id: user,
            channel_id: room,
            // Every session of theirs that is in a voice room.
            session_id: 0,
        }),
        failed,
        Then::Moved { user, number },
    )]
}

/// Why a room did not take somebody, once they were let go over it.
fn why_refused(refusal: MoveRefusal) -> &'static str {
    match refusal {
        MoveRefusal::MemberMayNotEnter => msg::move_refused_they(),
        MoveRefusal::ActorMayNotEnter => msg::move_refused_you(),
        MoveRefusal::AlreadyThere | MoveRefusal::Full => crate::model::why_not_here(refusal),
    }
}

/// Why the party did not move a member; `None` where another word says it:
/// the banner of a connection that was lost, or a newer move of the member.
/// Its two refusals that are of a move alone have words of their own: which
/// of them it was is told by whether the member still is in a voice room.
pub(in crate::live::route) fn move_refused(
    view: &ViewState,
    sources: &Sources,
    (party, user): (u64, u64),
    failed: &str,
    error: &RequestError,
) -> Option<String> {
    // One that waited in the queue as the connection went was never sent.
    let lost = matches!(
        error,
        RequestError::Disconnected | RequestError::NotConnected
    );
    if lost || view.moving.is_on_the_way(party, user) {
        return None;
    }
    let session = sources.session_of(party);
    let in_a_room = session.is_some_and(|session| !rooms_of(&session.data, user).is_empty());
    Some(match error {
        RequestError::FailedPrecondition { .. } if in_a_room => {
            sentences(failed, msg::move_refused_they())
        }
        RequestError::FailedPrecondition { .. } => sentences(failed, msg::move_refused_left()),
        RequestError::PermissionDenied { missing, .. }
            if missing.contains(Permissions::CONNECT) =>
        {
            sentences(failed, msg::move_refused_you())
        }
        error => text::refused(failed, error),
    })
}

/// The moves the window has seen the end of are over, and the list of rooms
/// closes when no room is left in it or the member left voice.
pub fn moves_upkeep(view: &mut ViewState, sources: &Sources, now_ms: i64) {
    if view.open_list == Some(ListField::MoveTo) && rooms_to_choose(sources, view, now_ms).is_none()
    {
        view.open_list = None;
    }
    view.moving.keep(|party, user| {
        let session = sources.session_of(party)?;
        let connected = session.data.connection.is_connected();
        connected.then(|| rooms_of(&session.data, user))
    });
}
