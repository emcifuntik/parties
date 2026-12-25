//! Going back and forward: which places the window was on, and the way back
//! to one, by the rule of `model::history`.

use parties_proto::v2::ChannelKind;

use super::super::effect::Effect;
use super::super::project::selected_channel;
use super::super::source::{SessionSource, Sources};
use super::super::view::ViewState;
use super::route;
use super::video::video_kind;
use crate::model::{ChannelId, Direction, PartyPlace, Place, ShellState};

/// Notes the place `state`, what the window shows after a turn, is.
pub fn note_place(view: &mut ViewState, sources: &Sources, state: &ShellState) {
    if let Some(place) = Place::of(state) {
        let mut history = core::mem::take(&mut view.history);
        history.arrive(place, |place| is_there(view, sources, place));
        view.history = history;
    }
}

/// Goes back or forward: the commands of the way to the next place that is
/// still there, each as if the user had sent it.
pub(super) fn travel(
    view: &mut ViewState,
    sources: &Sources,
    direction: Direction,
    now_ms: i64,
) -> Vec<Effect> {
    // Nothing leads out of the first run but its own steps.
    if view.onboarding.is_some() {
        return Vec::new();
    }
    let mut history = core::mem::take(&mut view.history);
    let next = history.step(direction, |place| is_there(view, sources, place));
    view.history = history;
    let Some(place) = next else {
        return Vec::new();
    };
    let selected = match place {
        Place::Party(party, _) => sources
            .session_of(party.0)
            .map(|session| open_channel(view, sources, party.0, session)),
        Place::Home | Place::Settings(_) => None,
    };
    (place.way(selected).into_iter())
        .flat_map(|command| route(view, sources, command, now_ms))
        .collect()
}

/// The channel `party` has open, by the name the projection gives it: 0 in
/// a party without one.
fn open_channel(
    view: &ViewState,
    sources: &Sources,
    party: u64,
    session: &SessionSource,
) -> ChannelId {
    ChannelId(selected_channel(sources, view, party, &session.data).unwrap_or(0))
}

/// Whether the window can still be brought to `place` without anything
/// being joined, connected or shared for it.
fn is_there(view: &ViewState, sources: &Sources, place: Place) -> bool {
    let Place::Party(party, part) = place else {
        return true;
    };
    let Some(session) = sources
        .party(party.0)
        .and_then(|record| sources.session_of(record.id))
    else {
        return false;
    };
    let data = &session.data;
    match part {
        PartyPlace::Chat(channel) => {
            data.channel(channel.0, ChannelKind::Text).is_some()
                || channel == open_channel(view, sources, party.0, session)
        }
        PartyPlace::Room(room) => data.own_room() == Some(room.0),
        PartyPlace::Stream(owner, source) => {
            // Watched again it would be in the window it has of its own.
            let apart = view.stream.is_some_and(|shown| shown.popped_out);
            !apart
                && data.in_room()
                && video_kind(source).is_some_and(|kind| data.stream(owner.0, kind).is_some())
        }
        PartyPlace::Settings(page) => data.settings_pages().contains(&page),
    }
}
