//! The phone and the state of the window in step: what a page tells the
//! state, and where the phone goes when the state moves by itself.

mod common;

use common::phone::Phone;
use parties_ui::{
    Command,
    fixtures::{self, NIGHT_SHIFT, PARTY_OLD_GUILD, Pictures},
    model::{CenterView, PartyId, SettingsPage, ShellState, View},
};

fn party() -> ShellState {
    fixtures::glass_shell(&Pictures::none())
}

#[test]
fn a_page_tells_the_state_what_it_shows() {
    let mut phone = Phone::new(party());
    assert_eq!(phone.window.model.center(), CenterView::Lists, "no chat");
    phone.press("phone-tab-room");
    assert_eq!(phone.sent(), [Command::ShowRoom]);
    phone.press("phone-open-members");
    phone.press("phone-back");
    assert_eq!(phone.sent(), [], "still the room");
    phone.press("phone-tab-chat");
    assert_eq!(phone.sent(), [Command::ShowLists]);
    phone.press("phone-tab-you");
    assert_eq!(
        phone.sent(),
        [
            Command::ShowSettingsPage(SettingsPage::Profile),
            Command::ShowView(View::Settings)
        ]
    );
    phone.press("phone-tab-room");
    assert_eq!(
        phone.sent(),
        [
            Command::ShowView(View::Party(NIGHT_SHIFT)),
            Command::ShowRoom
        ]
    );
}

#[test]
fn the_chat_is_in_the_middle_only_while_its_channel_is_in_front() {
    let mut phone = Phone::new(party());
    let channel = phone.window.model.selected_channel();
    phone.sent();
    phone.press("phone-tab-chat");
    assert_eq!(phone.sent(), [], "a list as the page of the party is");
    phone.press(&format!("phone-chat-{}", channel.0));
    assert_eq!(phone.sent(), [Command::SelectChannel(channel)]);
    assert_eq!(phone.window.model.center(), CenterView::Chat);
    phone.press("phone-open-members");
    assert_eq!(phone.sent(), [Command::ShowLists], "over the messages");
    phone.press("phone-back");
    assert_eq!(phone.sent(), [Command::ShowChat]);
    // To the settings and back: the page is still open in its tab.
    phone.press("phone-tab-you");
    assert_eq!(phone.sent()[0], Command::ShowLists);
    phone.press("phone-tab-chat");
    let party = Command::ShowView(View::Party(NIGHT_SHIFT));
    assert_eq!(phone.sent(), [party, Command::ShowChat]);
    phone.press("phone-back");
    assert_eq!(phone.sent(), [Command::ShowLists]);
}

#[test]
fn a_watched_stream_stays_when_the_room_is_opened_again() {
    let mut phone = Phone::new(fixtures::glass_stream(&Pictures::none()));
    assert!(phone.exists("phone-room"), "the phone begins at the stream");
    phone.press("phone-open-members");
    phone.press("phone-tab-room");
    phone.press("phone-tab-room");
    assert_eq!(phone.sent(), []);
    assert!(phone.window.model.snapshot().stream_view.is_some());
}

#[test]
fn a_tab_that_is_tapped_brings_the_state_back_in_step() {
    let mut phone = Phone::new(party());
    phone.press("phone-tab-room");
    phone.sent();
    // As when the user left the room and the server refused it.
    phone.change(|state| state.center = CenterView::Chat);
    assert_eq!(phone.sent(), []);
    phone.press("phone-tab-room");
    assert_eq!(phone.sent(), [Command::ShowRoom]);
    phone.press("phone-tab-room");
    assert_eq!(phone.sent(), [], "in step there is nothing to say");
}

#[test]
fn a_party_that_takes_the_front_from_another_shows_its_page() {
    // One that was tapped earlier has connected. The user is on a page of
    // the party in front until then, and goes on talking in its room.
    let old_guild_connects = |state: &mut ShellState| {
        state.switcher.connected = Some(PARTY_OLD_GUILD);
        state.switcher.view = View::Party(PARTY_OLD_GUILD);
        state.party.name = "Old Guild".to_owned();
        if let Some(room) = &mut state.me.room {
            room.party = Some("Night Shift".to_owned());
        }
    };
    let pages: [(&str, &[&str]); 5] = [
        ("Members", &["phone-open-members"]),
        ("General", &["phone-tab-room"]),
        ("Members", &["phone-tab-room", "phone-open-members"]),
        ("Chat", &["phone-tab-chat"]),
        ("Night Shift", &[]),
    ];
    for (title, way) in pages {
        let mut phone = Phone::new(party());
        for button in way {
            phone.press(button);
        }
        assert_eq!(phone.title(), title);
        phone.change(old_guild_connects);
        assert!(phone.exists("phone-party"), "from {title}, {way:?}");
        assert!(!phone.exists("phone-members"), "from {title}, {way:?}");
        assert_eq!(phone.title(), "Old Guild");
        assert!(phone.exists("phone-voice-strip"), "the user still talks");
        // The pages of the other party are gone from every tab.
        phone.press("phone-back");
        assert!(phone.exists("phone-parties"), "from {title}, {way:?}");
        phone.press("phone-tab-room");
        assert!(!phone.exists("phone-back"), "from {title}, {way:?}");
    }
}

#[test]
fn a_party_that_connects_shows_its_page() {
    let mut phone = Phone::new(fixtures::glass_home(&Pictures::none()));
    assert!(phone.exists("phone-parties"));
    let connect = |id: PartyId| {
        move |state: &mut ShellState| {
            state.switcher.connected = Some(id);
            state.switcher.view = View::Party(id);
        }
    };
    phone.change(connect(PARTY_OLD_GUILD));
    assert!(phone.exists("phone-party"), "no page of the party");

    // Also from another tab: a join from a link.
    phone.press("phone-tab-you");
    phone.change(connect(NIGHT_SHIFT));
    assert!(phone.exists("phone-party") && !phone.exists("phone-you"));
}

#[test]
fn the_party_that_left_the_front_takes_its_pages_with_it() {
    let mut phone = Phone::new(party());
    phone.press("phone-tab-room");
    phone.press("phone-open-members");
    phone.change(|state| {
        state.switcher.connected = None;
        state.switcher.view = View::Home;
        state.me.room = None;
    });
    phone.press("phone-tab-room");
    assert!(phone.exists("phone-room") && phone.title() == "Room");
    phone.press("phone-tab-parties");
    assert!(phone.exists("phone-parties") && !phone.exists("phone-party"));
}

#[test]
fn the_first_run_ends_at_the_parties() {
    let mut phone = Phone::new(fixtures::glass_welcome(&Pictures::none()));
    phone.change(|state| state.onboarding = None);
    assert!(phone.exists("phone-parties") && phone.exists("phone-tabs"));
    assert!(!phone.exists("phone-first-start"));
}

/// While no party is in front, the state shows the home for the room and the
/// chat, and something else for the user's own pages: going from one to the
/// other brings no party.
#[test]
fn going_from_you_to_the_chat_opens_no_party() {
    for tab in ["phone-tab-chat", "phone-tab-room"] {
        let mut state = fixtures::glass_home(&Pictures::none());
        state.switcher.connected = None;
        let mut phone = Phone::new(state);
        phone.press("phone-tab-you");
        phone.press(tab);
        phone.press("phone-tab-parties");
        assert!(phone.exists("phone-parties"), "{tab}");
        assert!(!phone.exists("phone-party"), "{tab}");
    }
}
