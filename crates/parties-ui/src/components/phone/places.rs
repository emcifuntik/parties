//! The places of the phone, and the one table that keeps them in step with
//! what the window says it shows.
//!
//! Which page is in front is the phone's own view state. But existing rules
//! ask the state what is shown: `switcher.view` and `center` decide which
//! stream is fetched, which pictures are loaded, when the level of the
//! microphone is measured, which layers there are and whether what arrives
//! in a chat has been read. So every place has a view, and here is the only
//! place that says which:
//!
//! | The phone shows | `switcher.view` | `center` |
//! |---|---|---|
//! | Your parties | `Home` | `Lists` |
//! | a party, its members | `Party(id)` | `Lists` |
//! | the room, its members | `Party(id)` | `Room`; `Lists` while the user is in none of the party |
//! | the channels, the members from a channel | `Party(id)` | `Lists` |
//! | a channel | `Party(id)` | `Chat` |
//! | the user, a page of theirs | `Settings`, with `settings_page` | `Lists` |
//!
//! `id` is the party in front. Without one there is nothing to show of a
//! party, and the view is `Home` with `Lists`.
//!
//! The chat is in the middle only while the page of the channel is in
//! front: on a list its messages stay unread. So that no step passes through
//! a view in which the chat is on show, `Lists` is said before the view
//! changes, and the room or the chat after it. The page of the settings is
//! said before the view too: the state begins with the one that listens to
//! the microphone, and keeps the last one while another view is on show.
//! [`commands`] reads the table from the left, [`follow`] and [`start`] from
//! the right. No page sends these commands on its own.

use super::own_pages::OwnPage;
use crate::{
    commands::Command,
    model::{CenterView, Dialog, Layer, PartyId, SettingsPage, View},
};

/// The four tabs, in the order they stand in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Tab {
    Parties,
    Room,
    Chat,
    You,
}

impl Tab {
    pub(super) const ALL: [Self; 4] = [Self::Parties, Self::Room, Self::Chat, Self::You];

    /// What the toolkit knows the tab by.
    pub(super) const fn key(self) -> &'static str {
        match self {
            Self::Parties => "parties",
            Self::Room => "room",
            Self::Chat => "chat",
            Self::You => "you",
        }
    }

    /// The page the tab begins with.
    pub(super) const fn root(self) -> Place {
        match self {
            Self::Parties => Place::YourParties,
            Self::Room => Place::Room,
            Self::Chat => Place::Channels,
            Self::You => Place::You,
        }
    }
}

/// A page of the phone.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Place {
    YourParties,
    /// The party in front: its rooms and channels.
    Party,
    /// Its members, opened from the page of the party.
    PartyMembers,
    /// The voice room the user is in.
    Room,
    /// The members of the party, opened from the room.
    RoomMembers,
    /// The text channels of the party in front.
    Channels,
    /// The one that is selected, with its messages.
    Channel,
    /// The members of the party, opened from the channel.
    ChannelMembers,
    /// The user, and the way to their pages.
    You,
    Own(OwnPage),
}

impl Place {
    /// Every place, those of one tab from its root upwards.
    pub(super) fn all() -> impl Iterator<Item = Self> {
        [
            Self::YourParties,
            Self::Party,
            Self::PartyMembers,
            Self::Room,
            Self::RoomMembers,
            Self::Channels,
            Self::Channel,
            Self::ChannelMembers,
            Self::You,
        ]
        .into_iter()
        .chain(OwnPage::ALL.map(Self::Own))
    }

    pub(super) const fn tab(self) -> Tab {
        match self {
            Self::YourParties | Self::Party | Self::PartyMembers => Tab::Parties,
            Self::Room | Self::RoomMembers => Tab::Room,
            Self::Channels | Self::Channel | Self::ChannelMembers => Tab::Chat,
            Self::You | Self::Own(_) => Tab::You,
        }
    }

    pub(super) fn is_root(self) -> bool {
        self == self.tab().root()
    }

    /// What the state is told of the page while another has the window for
    /// itself: nobody sees a level then.
    pub(super) const fn unseen(self) -> Self {
        match self {
            Self::Own(OwnPage::Voice) => Self::You,
            place => place,
        }
    }

    /// Whether the page is one that opens over `other`.
    pub(super) fn is_over(self, other: Self) -> bool {
        let depth = |place: Self| match place {
            Self::PartyMembers | Self::ChannelMembers => 2,
            place => u8::from(!place.is_root()),
        };
        self.tab() == other.tab() && depth(self) > depth(other)
    }

    /// Where the page is in the history of its tab.
    pub(super) const fn path(self) -> &'static str {
        match self {
            Self::YourParties | Self::Room | Self::Channels | Self::You => "/",
            Self::Party => "/party",
            Self::PartyMembers | Self::RoomMembers | Self::ChannelMembers => "/members",
            Self::Channel => "/channel",
            Self::Own(page) => page.path(),
        }
    }

    /// The page at `path` in `tab`; its root for a path it has not.
    pub(super) fn at(tab: Tab, path: &str) -> Self {
        Self::all()
            .find(|place| place.tab() == tab && place.path() == path)
            .unwrap_or(tab.root())
    }

    /// Whether `layer` can be seen from here. The state keeps what belongs
    /// to a page also while another is in front.
    pub(super) const fn shows(self, layer: Layer) -> bool {
        match layer {
            Layer::Mentions
            | Layer::PictureViewer
            | Layer::ChatDrawer
            | Layer::Editing
            | Layer::Replying => matches!(self, Self::Channel),
            Layer::Stream => matches!(self, Self::Room),
            // A phone has no shortcuts, and the card of a member and what is
            // said about a key are sheets: one that is none is not seen.
            Layer::HotkeyCapture | Layer::ProfileCard(_) | Layer::Dialog(Dialog::Key) => false,
            _ => true,
        }
    }

    /// Whether the page is of a party and is there without one: it says that
    /// none is open, and shows the first that is.
    pub(super) const fn waits_for_a_party(self) -> bool {
        matches!(self, Self::Room | Self::Channels)
    }

    /// The table: the view of the place while `party` is in front.
    fn view(self, party: Option<PartyId>) -> View {
        match self.tab() {
            Tab::You => View::Settings,
            Tab::Parties if self.is_root() => View::Home,
            Tab::Parties | Tab::Room | Tab::Chat => party.map_or(View::Home, View::Party),
        }
    }

    /// The table: what is in the middle of `party`, which is in front, for a
    /// user who is in a room of the party `room_of`. A list must neither keep
    /// a stream coming nor have a chat read that nobody sees.
    fn center(self, party: Option<PartyId>, room_of: Option<PartyId>) -> CenterView {
        match self {
            Self::Room | Self::RoomMembers if party.is_some() && party == room_of => {
                CenterView::Room
            }
            Self::Channel if party.is_some() => CenterView::Chat,
            _ => CenterView::Lists,
        }
    }

    /// The table: the page of the settings. The page of the user begins
    /// with their name and picture, and is not the one that listens to the
    /// microphone, which the state begins with.
    const fn settings_page(self) -> Option<SettingsPage> {
        match self {
            Self::You => Some(SettingsPage::Profile),
            Self::Own(page) => Some(page.settings_page()),
            _ => None,
        }
    }
}

/// What the state says the window shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Shown {
    pub(super) view: View,
    /// The party in front.
    pub(super) party: Option<PartyId>,
    pub(super) center: CenterView,
    pub(super) settings_page: SettingsPage,
    /// The party whose voice room the user is in, or on the way into.
    pub(super) room_of: Option<PartyId>,
}

/// What brings the state in step with `place`, with `party` in front:
/// nothing where it is already.
pub(super) fn commands(place: Place, party: Option<PartyId>, shown: &Shown) -> Vec<Command> {
    let (view, center) = (place.view(party), place.center(party, shown.room_of));
    let mut commands = Vec::new();
    let mut on_show = shown.center;
    if on_show != CenterView::Lists && (shown.view != view || center == CenterView::Lists) {
        commands.push(Command::ShowLists);
        on_show = CenterView::Lists;
    }
    if let Some(page) = place
        .settings_page()
        .filter(|page| shown.settings_page != *page)
    {
        commands.push(Command::ShowSettingsPage(page));
    }
    if shown.view != view {
        commands.push(Command::ShowView(view));
    }
    // The room sent while it is shown closes the watched stream.
    match center {
        CenterView::Room if on_show != center => commands.push(Command::ShowRoom),
        CenterView::Chat if on_show != center => commands.push(Command::ShowChat),
        _ => {}
    }
    commands
}

/// Where the phone goes when the state became `shown` while it was at
/// `place`, with the party `before` in front; `None` where it may stay.
///
/// A party that takes the front from another one unasked (one that was
/// tapped has connected, a join went through) shows its page: every place of
/// a party is in step with the view of any of them, and what was in front
/// would silently become the same page of another party. The one time the
/// phone asks for it itself is to open the voice room the user is in, and
/// there it stays.
///
/// A page that waited for a party stays too: the first one fills it.
pub(super) fn follow(place: Place, before: Option<PartyId>, shown: &Shown) -> Option<Place> {
    let another = before.is_some() && before != shown.party && matches!(shown.view, View::Party(_));
    let filled = before.is_none() && shown.party.is_some() && place.waits_for_a_party();
    if filled && shown.view != View::Settings {
        return None;
    }
    let own_room = place.tab() == Tab::Room && shown.room_of == shown.party;
    if place.view(shown.party) == shown.view && (!another || own_room) {
        return None;
    }
    Some(match shown.view {
        View::Home => Place::YourParties,
        View::Settings => Place::You,
        View::Party(_) => Place::Party,
    })
}

/// The place a phone starts at whose state is `shown`.
pub(super) fn start(shown: &Shown) -> Place {
    match (shown.view, shown.center) {
        (View::Home, _) => Place::YourParties,
        (View::Settings, _) => Place::You,
        (View::Party(_), CenterView::Room) => Place::Room,
        (View::Party(_), CenterView::Chat | CenterView::Lists) => Place::Party,
    }
}

#[cfg(test)]
#[path = "places_tests.rs"]
mod tests;
