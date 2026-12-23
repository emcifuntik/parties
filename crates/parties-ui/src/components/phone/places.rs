//! The places of the phone, and the one table that keeps them in step with
//! what the window says it shows.
//!
//! Which page is in front is the phone's own view state. But existing rules
//! ask the state what is shown: `switcher.view` and `center` decide which
//! stream is fetched, which pictures are loaded, when the level of the
//! microphone is measured and which layers there are. So every place has a
//! view, and here is the only place that says which:
//!
//! | The phone shows | `switcher.view` | `center` |
//! |---|---|---|
//! | Your parties | `Home` | |
//! | a party, its members | `Party(id)` | `Chat` |
//! | the room, its members | `Party(id)` | `Room` |
//! | the channels, a channel | `Party(id)` | `Chat` |
//! | the user, a page of settings | `Settings`, with `settings_page` | |
//!
//! `id` is the party in front. Without one there is nothing to show of a
//! party, and the view is `Home`. [`commands`] reads the table from the left,
//! [`follow`] and [`start`] from the right. No page sends these commands on
//! its own.

use crate::{
    commands::Command,
    model::{CenterView, Layer, PartyId, SettingsPage, View},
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
    /// The user, and the way to the settings.
    You,
    Settings(SettingsPage),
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
            Self::You,
        ]
        .into_iter()
        .chain(SettingsPage::ALL.map(Self::Settings))
    }

    pub(super) const fn tab(self) -> Tab {
        match self {
            Self::YourParties | Self::Party | Self::PartyMembers => Tab::Parties,
            Self::Room | Self::RoomMembers => Tab::Room,
            Self::Channels | Self::Channel => Tab::Chat,
            Self::You | Self::Settings(_) => Tab::You,
        }
    }

    pub(super) fn is_root(self) -> bool {
        self == self.tab().root()
    }

    /// Where the page is in the history of its tab.
    pub(super) const fn path(self) -> &'static str {
        match self {
            Self::YourParties | Self::Room | Self::Channels | Self::You => "/",
            Self::Party => "/party",
            Self::PartyMembers | Self::RoomMembers => "/members",
            Self::Channel => "/channel",
            Self::Settings(SettingsPage::Profile) => "/profile",
            Self::Settings(SettingsPage::Keys) => "/keys",
            Self::Settings(SettingsPage::VoiceAndAudio) => "/voice",
            Self::Settings(SettingsPage::VideoAndSharing) => "/video",
            Self::Settings(SettingsPage::Hotkeys) => "/hotkeys",
            Self::Settings(SettingsPage::AppAndNotifications) => "/app",
            Self::Settings(SettingsPage::Appearance) => "/appearance",
            Self::Settings(SettingsPage::Storage) => "/storage",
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
            Layer::Mentions | Layer::ChatDrawer | Layer::Editing | Layer::Replying => {
                matches!(self, Self::Channel)
            }
            Layer::Stream => matches!(self, Self::Room),
            Layer::HotkeyCapture => matches!(self, Self::Settings(SettingsPage::Hotkeys)),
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

    /// The table: what is in the middle of the party. A list of rooms must
    /// not keep a stream coming.
    const fn center(self) -> CenterView {
        match self.tab() {
            Tab::Room => CenterView::Room,
            Tab::Parties | Tab::Chat | Tab::You => CenterView::Chat,
        }
    }

    /// The table: the page of the settings. The page of the user begins
    /// with their name and picture, and is not the one that listens to the
    /// microphone, which the state begins with.
    const fn settings_page(self) -> Option<SettingsPage> {
        match self {
            Self::You => Some(SettingsPage::Profile),
            Self::Settings(page) => Some(page),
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
    /// The party whose voice room the user is in.
    pub(super) room_of: Option<PartyId>,
}

/// What brings the state in step with `place`, with `party` in front:
/// nothing where it is already.
pub(super) fn commands(place: Place, party: Option<PartyId>, shown: &Shown) -> Vec<Command> {
    let view = place.view(party);
    let mut commands = Vec::new();
    if shown.view != view {
        commands.push(Command::ShowView(view));
    }
    if let View::Party(id) = view {
        // Another party comes to the front with its chat.
        let center = if shown.party == party {
            shown.center
        } else {
            CenterView::Chat
        };
        match place.center() {
            // Sent while the room is shown it closes the watched stream;
            // sent outside a room of the party it does nothing.
            CenterView::Room if center != CenterView::Room && shown.room_of == Some(id) => {
                commands.push(Command::ShowRoom);
            }
            CenterView::Chat if center != CenterView::Chat => commands.push(Command::ShowChat),
            CenterView::Room | CenterView::Chat => {}
        }
    }
    if let Some(page) = place
        .settings_page()
        .filter(|page| shown.settings_page != *page)
    {
        commands.push(Command::ShowSettingsPage(page));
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
        (View::Party(_), CenterView::Chat) => Place::Party,
    }
}

#[cfg(test)]
#[path = "places_tests.rs"]
mod tests;
