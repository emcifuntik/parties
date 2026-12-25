//! Where the window has been, and the way back there.
//!
//! What the window shows is state that a [`Command`] changes, and so is
//! this: whoever owns the state notes each [`Place`] the window comes to
//! ([`History::arrive`]), and [`Command::GoBack`] and
//! [`Command::GoForward`] walk along them ([`History::step`]). The way to a
//! place is made of the commands a person would send to get there
//! ([`Place::way`]), so going back does to a draft, to a stream or to a
//! role that is being changed what a press on the switcher or on a channel
//! does, and never more: no command that joins or leaves a room, leaves a
//! party or starts a share is among them.
//!
//! What lies over a place (a menu, a card, a dialog) is no place: going
//! back closes that first (`ShellModel::go`).

use std::collections::VecDeque;

use super::{
    CenterView, ChannelId, PartyId, PartySettingsPage, RoomId, SettingsPage, ShellState,
    StreamSource, UserId, View,
};
use crate::commands::Command;

/// How many places are kept behind the one the window is on, and as many
/// before it. The one that was left longest ago is forgotten for a new one.
pub const MAX_PLACES: usize = 50;

/// Something the window can be on, and be brought back to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Place {
    Home,
    Settings(SettingsPage),
    Party(PartyId, PartyPlace),
}

/// What of a party the window is on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PartyPlace {
    /// The chat of a text channel.
    Chat(ChannelId),
    /// The tiles of the voice room the user is in. A stream that is in a
    /// window of its own leaves the tiles where they are.
    Room(RoomId),
    /// A stream of that room, watched in its place.
    Stream(UserId, StreamSource),
    /// A page of the settings of the party.
    Settings(PartySettingsPage),
}

impl Place {
    /// The place `state` shows. The first run is none: it is gone through
    /// once, and nothing leads back into it.
    pub fn of(state: &ShellState) -> Option<Self> {
        if state.onboarding.is_some() {
            return None;
        }
        let party = match state.switcher.view {
            View::Home => return Some(Self::Home),
            View::Settings => return Some(Self::Settings(state.settings_page)),
            View::Party(party) => party,
        };
        let watched = state.stream_view.as_ref().filter(|view| !view.popped_out);
        let part = match (&state.party_settings, state.center, &state.me.room) {
            (Some(page), ..) => PartyPlace::Settings(*page),
            (None, CenterView::Room, Some(room)) => watched
                .map_or(PartyPlace::Room(room.id), |view| {
                    PartyPlace::Stream(view.owner, view.source)
                }),
            _ => PartyPlace::Chat(state.selected_channel),
        };
        Some(Self::Party(party, part))
    }

    /// The commands that bring the window here from anywhere. `selected` is
    /// the channel its party has open now: that one is only shown, since a
    /// press on it means its newest messages.
    pub fn way(self, selected: Option<ChannelId>) -> Vec<Command> {
        let (party, part) = match self {
            Self::Home => return vec![Command::CloseMenus, Command::ShowView(View::Home)],
            Self::Settings(page) => {
                return vec![
                    Command::CloseMenus,
                    Command::ShowSettingsPage(page),
                    Command::ShowView(View::Settings),
                ];
            }
            Self::Party(party, part) => (party, part),
        };
        let mut way = vec![Command::CloseMenus, Command::ShowView(View::Party(party))];
        if let PartyPlace::Settings(page) = part {
            way.push(Command::ShowPartySettings(page));
            return way;
        }
        way.push(Command::ClosePartySettings);
        match part {
            PartyPlace::Chat(channel) if selected == Some(channel) => way.push(Command::ShowChat),
            PartyPlace::Chat(channel) => way.push(Command::SelectChannel(channel)),
            // The first brings the room into view, with the stream that was
            // watched there; the second goes from that to the tiles.
            PartyPlace::Room(_) => way.extend([Command::ShowRoom, Command::ShowRoom]),
            PartyPlace::Stream(owner, source) => way.push(Command::WatchStream(owner, source)),
            PartyPlace::Settings(_) => {}
        }
        way
    }
}

/// Which way along the places.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Direction {
    Back,
    Forward,
}

impl Direction {
    /// The command that goes this way.
    pub const fn command(self) -> Command {
        match self {
            Self::Back => Command::GoBack,
            Self::Forward => Command::GoForward,
        }
    }
}

/// The place the window is on, and the ones to either side of it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct History {
    /// The newest last. At most [`MAX_PLACES`].
    back: VecDeque<Place>,
    here: Option<Place>,
    /// The nearest last. At most [`MAX_PLACES`]: they come from `back`.
    forward: Vec<Place>,
}

impl History {
    /// The window is on `place` now, whatever brought it there. Where it is
    /// already, nothing changes.
    ///
    /// A place that `is_there` denies was not left but went: the channel
    /// was deleted, the room was left, the stream is over. What the window
    /// shows instead takes its turn, and the way forward stays.
    pub fn arrive(&mut self, place: Place, is_there: impl Fn(Place) -> bool) {
        let Some(left) = self.here.replace(place).filter(|left| *left != place) else {
            return;
        };
        if is_there(left) {
            self.forward.clear();
            push_bounded(&mut self.back, left);
        } else {
            // It may be where the window was before what went.
            self.back.pop_back_if(|before| *before == place);
        }
    }

    /// Goes one place in `direction`, past the ones that `is_there` denies,
    /// which are forgotten, and says where to. `None`, and nothing has
    /// moved, where no place is left that way.
    pub fn step(
        &mut self,
        direction: Direction,
        is_there: impl Fn(Place) -> bool,
    ) -> Option<Place> {
        let next = loop {
            let next = match direction {
                Direction::Back => self.back.pop_back(),
                Direction::Forward => self.forward.pop(),
            }?;
            // The places between two of the same may be gone.
            if Some(next) != self.here && is_there(next) {
                break next;
            }
        };
        if let Some(left) = self.here.replace(next).filter(|left| is_there(*left)) {
            match direction {
                Direction::Back => self.forward.push(left),
                Direction::Forward => push_bounded(&mut self.back, left),
            }
        }
        Some(next)
    }
}

/// Adds `place`, and forgets the oldest where there would be too many.
fn push_bounded(places: &mut VecDeque<Place>, place: Place) {
    if places.len() == MAX_PLACES {
        places.pop_front();
    }
    places.push_back(place);
}

#[cfg(test)]
mod tests {
    use super::*;

    const fn page(page: SettingsPage) -> Place {
        Place::Settings(page)
    }

    const fn chat(channel: u64) -> Place {
        Place::Party(PartyId(1), PartyPlace::Chat(ChannelId(channel)))
    }

    fn been(places: &[Place]) -> History {
        let mut history = History::default();
        for place in places {
            history.arrive(*place, |_| true);
        }
        history
    }

    fn walk(history: &mut History, direction: Direction) -> Vec<Place> {
        std::iter::from_fn(|| history.step(direction, |_| true)).collect()
    }

    #[test]
    fn back_and_forward_go_along_the_places_and_stop_at_the_ends() {
        let places = [Place::Home, chat(3), page(SettingsPage::Keys), chat(4)];
        let mut history = been(&places);
        assert_eq!(walk(&mut history, Direction::Forward), []);
        assert_eq!(
            walk(&mut history, Direction::Back),
            [places[2], places[1], places[0]]
        );
        assert_eq!(walk(&mut history, Direction::Forward), places[1..]);
    }

    #[test]
    fn coming_to_where_one_is_adds_nothing_and_keeps_the_way_forward() {
        let mut history = been(&[Place::Home, Place::Home, chat(3), chat(3)]);
        assert_eq!(history, been(&[Place::Home, chat(3)]));
        assert_eq!(history.step(Direction::Back, |_| true), Some(Place::Home));
        history.arrive(Place::Home, |_| true);
        assert_eq!(history.step(Direction::Forward, |_| true), Some(chat(3)));
    }

    #[test]
    fn a_new_place_after_going_back_drops_the_way_forward() {
        let mut history = been(&[Place::Home, chat(3), chat(4)]);
        history.step(Direction::Back, |_| true);
        history.arrive(chat(5), |_| true);
        assert_eq!(history.step(Direction::Forward, |_| true), None);
        assert_eq!(walk(&mut history, Direction::Back), [chat(3), Place::Home]);
    }

    #[test]
    fn a_place_that_went_is_passed_and_what_came_instead_is_no_new_place() {
        let gone = |place: Place| place != chat(4);
        let mut history = been(&[Place::Home, chat(3), chat(4), chat(3), chat(5)]);
        // Between the two visits of one channel there is nothing any more.
        assert_eq!(history.step(Direction::Back, gone), Some(chat(3)));
        assert_eq!(history.step(Direction::Back, gone), Some(Place::Home));

        // The channel the window is on goes, and the window falls back on
        // the one before it.
        let mut history = been(&[Place::Home, chat(3), chat(4), chat(5)]);
        history.step(Direction::Back, |_| true);
        history.arrive(chat(3), gone);
        assert_eq!(history.step(Direction::Back, gone), Some(Place::Home));
        assert_eq!(history.step(Direction::Forward, gone), Some(chat(3)));
        assert_eq!(history.step(Direction::Forward, gone), Some(chat(5)));
    }

    #[test]
    fn no_more_places_are_kept_than_the_bound() {
        let places: Vec<Place> = (0..200).map(chat).collect();
        let mut history = been(&places);
        let back = walk(&mut history, Direction::Back);
        assert_eq!(back.len(), MAX_PLACES);
        assert_eq!(back.last(), Some(&chat(199 - MAX_PLACES as u64)));
        assert_eq!(walk(&mut history, Direction::Forward).len(), MAX_PLACES);
    }
}
