//! The table between the pages of the phone and the view of the window, row
//! by row, in both directions.

use super::{Place, Shown, Tab, commands, follow, start};
use crate::{
    commands::Command,
    model::{CenterView, Dialog, Layer, PartyId, Popup, SettingsPage, View},
};

const FRONT: PartyId = PartyId(1);
const OTHER: PartyId = PartyId(2);

/// The user in a room of the party in front, with a channel in view.
const CHAT: Shown = Shown {
    view: View::Party(FRONT),
    party: Some(FRONT),
    center: CenterView::Chat,
    settings_page: SettingsPage::VoiceAndAudio,
    room_of: Some(FRONT),
};

const ROOM: Shown = Shown {
    center: CenterView::Room,
    ..CHAT
};

const LISTS: Shown = Shown {
    center: CenterView::Lists,
    ..CHAT
};

const HOME: Shown = Shown {
    view: View::Home,
    ..LISTS
};

const SETTINGS: Shown = Shown {
    view: View::Settings,
    ..LISTS
};

const PARTY_VIEW: View = View::Party(FRONT);
const PARTY: Command = Command::ShowView(PARTY_VIEW);

fn told(place: Place, shown: &Shown) -> Vec<Command> {
    commands(place, shown.party, shown)
}

#[test]
fn the_parties_are_home() {
    let home = Command::ShowView(View::Home);
    assert_eq!(told(Place::YourParties, &HOME), []);
    for shown in [LISTS, SETTINGS] {
        assert_eq!(
            told(Place::YourParties, &shown),
            std::slice::from_ref(&home)
        );
    }
    for shown in [CHAT, ROOM] {
        assert_eq!(
            told(Place::YourParties, &shown),
            [Command::ShowLists, home.clone()]
        );
    }
}

#[test]
fn a_list_of_a_party_is_the_party_without_its_chat() {
    for place in [
        Place::Party,
        Place::PartyMembers,
        Place::Channels,
        Place::ChannelMembers,
    ] {
        assert_eq!(told(place, &LISTS), [], "{place:?}");
        assert_eq!(told(place, &CHAT), [Command::ShowLists], "{place:?}");
        assert_eq!(told(place, &ROOM), [Command::ShowLists], "{place:?}");
        assert_eq!(told(place, &HOME), [PARTY], "{place:?}");
        assert_eq!(told(place, &SETTINGS), [PARTY], "{place:?}");
    }
}

#[test]
fn a_channel_is_the_party_with_its_chat() {
    assert_eq!(told(Place::Channel, &CHAT), []);
    for shown in [LISTS, ROOM] {
        assert_eq!(told(Place::Channel, &shown), [Command::ShowChat]);
    }
    for shown in [HOME, SETTINGS] {
        assert_eq!(told(Place::Channel, &shown), [PARTY, Command::ShowChat]);
    }
}

#[test]
fn the_room_and_its_members_are_the_party_with_its_room() {
    for place in [Place::Room, Place::RoomMembers] {
        // Sent again it would close the stream that is watched.
        assert_eq!(told(place, &ROOM), []);
        for shown in [CHAT, LISTS] {
            assert_eq!(told(place, &shown), [Command::ShowRoom]);
        }
        assert_eq!(told(place, &HOME), [PARTY, Command::ShowRoom]);
    }
}

/// What the state shows once it did `command`.
fn after(mut shown: Shown, command: &Command) -> Shown {
    match command {
        Command::ShowView(view) => shown.view = *view,
        Command::ShowRoom => shown.center = CenterView::Room,
        Command::ShowChat => shown.center = CenterView::Chat,
        Command::ShowLists => shown.center = CenterView::Lists,
        Command::ShowSettingsPage(page) => shown.settings_page = *page,
        other => panic!("{other:?} moves nothing the phone shows"),
    }
    shown
}

#[test]
fn no_step_between_two_places_passes_through_the_chat() {
    let has_chat = |shown: &Shown| shown.view == PARTY_VIEW && shown.center == CenterView::Chat;
    for room_of in [None, Some(FRONT), Some(OTHER)] {
        for from in Place::all() {
            let mut start = Shown { room_of, ..HOME };
            for command in told(from, &start) {
                start = after(start, &command);
            }
            assert_eq!(told(from, &start), [], "in step at {from:?}");
            for to in Place::all().filter(|to| *to != from) {
                let mut shown = start;
                for command in told(to, &start) {
                    shown = after(shown, &command);
                    let is_there = has_chat(&shown);
                    assert!(!is_there || to == Place::Channel, "{from:?} to {to:?}");
                }
                assert_eq!(has_chat(&shown), to == Place::Channel, "{from:?} to {to:?}");
            }
        }
    }
}

#[test]
fn the_user_and_their_pages_are_the_settings_with_a_page() {
    let settings = Command::ShowView(View::Settings);
    assert_eq!(
        told(Place::You, &CHAT),
        [
            Command::ShowLists,
            settings.clone(),
            Command::ShowSettingsPage(SettingsPage::Profile)
        ]
    );
    for page in SettingsPage::ALL {
        let place = Place::Settings(page);
        let there = Shown {
            settings_page: page,
            ..SETTINGS
        };
        assert_eq!(told(place, &there), []);
        let away = Shown {
            settings_page: page,
            ..LISTS
        };
        assert_eq!(told(place, &away), std::slice::from_ref(&settings));
    }
    assert_eq!(
        told(Place::Settings(SettingsPage::Keys), &SETTINGS),
        [Command::ShowSettingsPage(SettingsPage::Keys)]
    );
}

#[test]
fn nothing_of_a_party_is_shown_without_one() {
    let none = Shown {
        party: None,
        room_of: None,
        ..HOME
    };
    for place in Place::all().filter(|place| place.tab() != Tab::You) {
        assert_eq!(told(place, &none), [], "{place:?}");
    }
}

#[test]
fn the_room_is_asked_for_only_where_the_user_is_in_one() {
    for room_of in [None, Some(OTHER)] {
        let shown = Shown { room_of, ..LISTS };
        assert_eq!(told(Place::Room, &shown), []);
        // The page says that there is no room, and no chat is under it.
        let shown = Shown { room_of, ..CHAT };
        assert_eq!(told(Place::Room, &shown), [Command::ShowLists]);
    }
}

#[test]
fn a_room_of_another_party_brings_that_party_to_the_front() {
    // The chat of the other party is not on show for a moment either.
    for shown in [CHAT, ROOM] {
        let shown = Shown {
            room_of: Some(OTHER),
            ..shown
        };
        assert_eq!(
            commands(Place::Room, Some(OTHER), &shown),
            [
                Command::ShowLists,
                Command::ShowView(View::Party(OTHER)),
                Command::ShowRoom
            ]
        );
    }
}

#[test]
fn a_party_that_comes_to_the_front_shows_its_page() {
    for place in [
        Place::YourParties,
        Place::You,
        Place::Settings(SettingsPage::Keys),
    ] {
        assert_eq!(follow(place, None, &CHAT), Some(Place::Party), "{place:?}");
    }
    // What shows the party already stays.
    for place in [
        Place::Party,
        Place::PartyMembers,
        Place::Room,
        Place::RoomMembers,
        Place::Channels,
        Place::Channel,
        Place::ChannelMembers,
    ] {
        assert_eq!(follow(place, None, &CHAT), None, "{place:?}");
        assert_eq!(follow(place, CHAT.party, &CHAT), None, "{place:?}");
        // What showed another party does not.
        let elsewhere = Shown {
            room_of: Some(OTHER),
            ..CHAT
        };
        assert_eq!(
            follow(place, Some(OTHER), &elsewhere),
            Some(Place::Party),
            "{place:?}"
        );
    }
}

#[test]
fn a_party_that_comes_to_the_front_with_the_room_of_the_user_shows_the_room() {
    assert_eq!(follow(Place::Room, Some(OTHER), &CHAT), None);
    // From anywhere else nobody asked for the room.
    let place = follow(Place::Channels, Some(OTHER), &CHAT);
    assert_eq!(place, Some(Place::Party));
    // And under the settings a party comes to the front unseen.
    let keys = Place::Settings(SettingsPage::Keys);
    assert_eq!(follow(keys, Some(OTHER), &SETTINGS), None);
}

#[test]
fn a_page_that_waited_for_a_party_stays_when_the_first_comes() {
    for shown in [CHAT, HOME] {
        assert!(shown.party.is_some());
        for place in [Place::Room, Place::Channels] {
            assert_eq!(follow(place, None, &shown), None, "{place:?}");
        }
    }
    // From a page that is of no party there is nothing to fill.
    assert_eq!(follow(Place::You, None, &CHAT), Some(Place::Party));
}

#[test]
fn the_phone_follows_the_view_to_home_and_to_the_settings() {
    assert_eq!(
        follow(Place::Party, HOME.party, &HOME),
        Some(Place::YourParties)
    );
    assert_eq!(follow(Place::Room, None, &SETTINGS), Some(Place::You));
    assert_eq!(follow(Place::YourParties, None, &HOME), None);
    assert_eq!(
        follow(Place::Settings(SettingsPage::Keys), None, &SETTINGS),
        None
    );
    // Without a party the tabs of a party stay, and say so.
    let none = Shown {
        party: None,
        ..HOME
    };
    assert_eq!(follow(Place::Room, None, &none), None);
}

#[test]
fn the_phone_starts_where_the_state_is() {
    assert_eq!(start(&HOME), Place::YourParties);
    assert_eq!(start(&CHAT), Place::Party);
    assert_eq!(start(&LISTS), Place::Party);
    assert_eq!(start(&ROOM), Place::Room);
    assert_eq!(start(&SETTINGS), Place::You);
}

#[test]
fn every_page_is_found_by_its_path() {
    for place in Place::all() {
        assert_eq!(Place::at(place.tab(), place.path()), place);
    }
    assert_eq!(Place::at(Tab::Room, "/nowhere"), Place::Room);
}

#[test]
fn a_layer_of_a_page_is_seen_from_that_page_only() {
    let of_the_channel = [
        Layer::Mentions,
        Layer::ChatDrawer,
        Layer::Editing,
        Layer::Replying,
    ];
    for place in Place::all() {
        for layer in of_the_channel {
            assert_eq!(place.shows(layer), place == Place::Channel, "{place:?}");
        }
        assert_eq!(place.shows(Layer::Stream), place == Place::Room);
        let on_hotkeys = place == Place::Settings(SettingsPage::Hotkeys);
        assert_eq!(place.shows(Layer::HotkeyCapture), on_hotkeys);
        assert!(place.shows(Layer::Dialog(Dialog::Prompt)));
        assert!(place.shows(Layer::Popup(Popup::PartyMenu)));
    }
}
