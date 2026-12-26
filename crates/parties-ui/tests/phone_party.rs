//! The page of a party on the phone, the rooms to go into while the user is
//! in none, and what stands over the pages of a party that was lost.

mod common;

use common::{
    close,
    looks::{has_sign, ids, is_filled, painted_in, texts},
    phone::{Phone, SAFE},
};
use parties_ui::{
    Command,
    components::icon::Icon,
    fixtures::{
        self, CHANNEL_CLIPS, CHANNEL_GENERAL, CHANNEL_OFF_TOPIC, NIGHT_SHIFT, PARTY_OLD_GUILD,
        Pictures, ROOM_GENERAL, ROOM_LATE_NIGHT, ROOM_QUIET_FOCUS, USER_TUXICK,
    },
    model::{CenterView, PartyId, Reconnecting, RoomRef, ShellState, UserId},
    theme::Tokens,
};

fn party() -> ShellState {
    fixtures::glass_shell(&Pictures::none())
}

fn no_room() -> ShellState {
    let mut state = party();
    state.me.room = None;
    for room in &mut state.voice_rooms {
        room.members.retain(|person| person.user != USER_TUXICK);
    }
    state
}

// --- The party ---

#[test]
fn the_rooms_show_their_people_and_what_they_do() {
    let mut phone = Phone::new(party());
    assert_eq!(
        ids(&phone, "phone-person-"),
        [1, 2, 4, 3, 5, 6, 7].map(|user| format!("phone-person-{user}"))
    );
    assert_eq!(
        ids(&phone, "phone-room-"),
        [ROOM_GENERAL, ROOM_LATE_NIGHT, ROOM_QUIET_FOCUS]
            .map(|room| format!("phone-room-{}", room.0))
    );
    assert_eq!(texts(&phone, "phone-room-1"), ["General", "5"]);
    // Nobody is in the last one, and a number would say nothing.
    assert_eq!(texts(&phone, "phone-room-3"), ["Quiet focus"]);
    assert!(texts(&phone, "phone-person-1").ends_with(&["tuxick".into(), "(you)".into()]));
    assert!(!texts(&phone, "phone-person-2").contains(&"(you)".to_owned()));

    for (user, sign, lit) in [
        (2, Icon::Speaking, true),
        (4, Icon::Sharing, true),
        (5, Icon::MicOff, false),
        (7, Icon::SpeakerOff, false),
    ] {
        let id = format!("phone-person-{user}");
        assert!(has_sign(&mut phone, &id, sign, lit), "{id}");
        assert!(!has_sign(&mut phone, "phone-person-3", sign, lit));
    }
}

#[test]
fn the_room_of_the_user_is_lit_with_its_people() {
    let mut phone = Phone::new(party());
    assert!(has_sign(&mut phone, "phone-room-1", Icon::Speaker, true));
    assert!(!has_sign(&mut phone, "phone-room-2", Icon::Speaker, true));
    let (_, top, _, height) = phone.bounds("phone-own-room");
    let (_, first, ..) = phone.bounds("phone-room-1");
    let (_, last, _, person) = phone.bounds("phone-person-5");
    assert!(close(top, first) && close(top + height, last + person + 6.0));
    let tokens = Tokens::for_light(phone.window.model.light());
    assert!(is_filled(
        &mut phone,
        "phone-own-room",
        tokens.block_lit.fill
    ));

    // A room of another party is none of these.
    let mut phone = Phone::new(party());
    phone.change(|state| {
        state.me.room = Some(RoomRef {
            party: Some("Old Guild".to_owned()),
            ..RoomRef::here(ROOM_GENERAL, "Lounge", PARTY_OLD_GUILD)
        });
    });
    assert!(!phone.exists("phone-own-room"));
    assert!(!has_sign(&mut phone, "phone-room-1", Icon::Speaker, true));
}

#[test]
fn the_channels_say_what_is_new_in_them() {
    let mut phone = Phone::new(party());
    phone.change(|state| {
        for (channel, mentions) in state.text_channels.iter_mut().zip([0, 0, 120]) {
            channel.unread = mentions > 0;
            channel.mentions = mentions;
        }
        state.text_channels[1].unread = true;
    });
    assert_eq!(texts(&phone, "phone-channel-1"), ["general"]);
    assert!(!phone.exists("phone-channel-1-unread"));
    assert!(phone.exists("phone-channel-2-unread"));
    assert!(!phone.exists("phone-channel-3-unread"));
    assert_eq!(texts(&phone, "phone-channel-3-mentions"), ["99+"]);
}

#[test]
fn a_tap_on_a_room_goes_into_it() {
    let mut phone = Phone::new(party());
    phone.press("phone-room-2");
    assert_eq!(phone.sent(), [Command::JoinRoom(ROOM_LATE_NIGHT)]);
    assert!(phone.exists("phone-room"));
    assert_eq!(phone.title(), "Late night");

    // The one the user is in is only shown.
    phone.press("phone-tab-parties");
    phone.sent();
    phone.press("phone-room-2");
    assert_eq!(phone.sent(), [Command::ShowRoom]);
    assert!(phone.exists("phone-room"));
}

#[test]
fn a_tap_and_a_resting_finger_on_somebody_open_their_card() {
    let mut phone = Phone::new(party());
    let card = [Command::ToggleProfileCard(UserId(6))];
    phone.press("phone-person-6");
    assert_eq!(phone.sent(), card);
    let mut phone = Phone::new(party());
    phone.long_press("phone-person-6");
    assert_eq!(phone.sent(), card);
    let shown = phone.window.model.snapshot().profile_card;
    assert_eq!(shown.map(|card| card.user), Some(UserId(6)));
}

#[test]
fn a_tap_on_a_channel_opens_it_over_the_list_of_the_channels() {
    for (channel, other) in [
        (CHANNEL_GENERAL, CHANNEL_OFF_TOPIC),
        (CHANNEL_CLIPS, CHANNEL_GENERAL),
    ] {
        // High enough for every row to be in view.
        let mut phone = Phone::sized(party(), (430, 1200), SAFE);
        phone.press(&format!("phone-channel-{}", channel.0));
        assert_eq!(phone.sent().first(), Some(&Command::SelectChannel(channel)));
        assert!(phone.exists("phone-chat"));
        assert_eq!(phone.window.model.snapshot().selected_channel, channel);
        assert_eq!(phone.window.model.center(), CenterView::Chat);

        // Another one takes its place: there is one step back to the list.
        phone.press("phone-tab-parties");
        phone.press(&format!("phone-channel-{}", other.0));
        assert_eq!(phone.window.model.snapshot().selected_channel, other);
        phone.press("phone-back");
        assert!(phone.exists("phone-channels") && !phone.exists("phone-chat"));
    }
}

#[test]
fn a_group_without_rows_is_not_there() {
    let mut phone = Phone::new(party());
    phone.change(|state| state.text_channels.clear());
    let texts_of = |phone: &Phone| texts(phone, "phone-rooms");
    assert!(texts_of(&phone).contains(&"Voice rooms".to_owned()));
    assert!(!texts_of(&phone).contains(&"Text channels".to_owned()));

    phone.change(|state| state.voice_rooms.clear());
    assert_eq!(
        texts_of(&phone),
        ["There is nothing here that you may see yet."]
    );
}

#[test]
fn the_arrows_go_through_the_rows_of_a_party() {
    let mut phone = Phone::new(party());
    while phone.window.focused().as_deref() != Some("phone-room-1") {
        phone.window.key("Tab");
    }
    phone.window.key("ArrowDown");
    assert_eq!(phone.window.focused().as_deref(), Some("phone-person-1"));
    phone.window.key("End");
    assert_eq!(phone.window.focused().as_deref(), Some("phone-channel-3"));
}

// --- No room yet ---

#[test]
fn without_a_room_its_page_offers_the_rooms() {
    let mut phone = Phone::new(no_room());
    phone.press("phone-tab-room");
    assert_eq!(phone.title(), "Room");
    assert_eq!(texts(&phone, "phone-no-room").len(), 2);
    assert_eq!(texts(&phone, "phone-room-1"), ["General", "4 people"]);
    assert_eq!(texts(&phone, "phone-room-3"), ["Quiet focus", "Nobody yet"]);
    assert_eq!(ids(&phone, "phone-person-"), [""; 0]);
    phone.sent();

    phone.press("phone-room-3");
    assert_eq!(phone.sent(), [Command::JoinRoom(ROOM_QUIET_FOCUS)]);
    assert!(phone.exists("phone-room") && !phone.exists("phone-no-room"));
    assert_eq!(phone.title(), "Quiet focus");
}

#[test]
fn a_party_without_rooms_says_so() {
    let mut phone = Phone::new(no_room());
    phone.change(|state| state.voice_rooms.clear());
    phone.press("phone-tab-room");
    assert!(phone.exists("phone-no-rooms") && !phone.exists("phone-rooms"));
    let said = texts(&phone, "phone-no-rooms");
    assert_eq!(said, ["This party has no voice rooms yet."]);
}

#[test]
fn who_talks_in_a_room_of_another_party_is_not_told_they_are_in_none() {
    let mut phone = Phone::new(no_room());
    phone.change(|state| {
        state.me.room = Some(RoomRef {
            party: Some("Old Guild".to_owned()),
            ..RoomRef::here(ROOM_GENERAL, "Lounge", PARTY_OLD_GUILD)
        });
    });
    phone.press("phone-tab-room");
    assert!(phone.exists("phone-room-1") && !phone.exists("phone-no-room"));
}

// --- The connection is lost ---

fn lose(phone: &mut Phone, party: PartyId, rejoin: Option<&str>) {
    let rejoin = rejoin.map(str::to_owned);
    phone.change(|state| {
        state.reconnecting = Some(Reconnecting {
            party_id: Some(party),
            party: "Night Shift".to_owned(),
            attempt: 2,
            next_try: String::new(),
            rejoin,
        });
    });
}

#[test]
fn a_lost_party_is_dim_and_deaf_under_what_says_so() {
    // High enough for every row to be in view.
    let mut phone = Phone::sized(party(), (430, 1200), SAFE);
    assert!(!phone.window.has_class("phone-page", "dim"));
    lose(&mut phone, NIGHT_SHIFT, Some("General"));
    assert_eq!(
        phone.window.text("phone-coming-back"),
        "Trying again. You come back to General by yourself."
    );
    let (_, top, _, height) = phone.bounds("phone-connection-lost");
    assert!(top + height < phone.bounds("phone-rooms").1);
    assert!(phone.window.has_class("phone-page", "dim"));
    phone.press("phone-room-2");
    phone.press("phone-person-6");
    phone.press("phone-channel-1");
    assert_eq!(phone.sent(), []);

    // The head is not of the party that was lost: it leads on.
    phone.press("phone-back");
    assert!(phone.exists("phone-parties"));
    assert!(!phone.exists("phone-connection-lost"));

    phone.press(&format!("phone-party-{}", NIGHT_SHIFT.0));
    phone.change(|state| state.reconnecting = None);
    phone.press("phone-tab-parties");
    assert!(!phone.exists("phone-connection-lost"));
}

#[test]
fn the_page_of_a_lost_party_shows_half() {
    // The page has one line and nothing else: only of such a page does the
    // toolkit tell how much of it shows with what it paints.
    let mut state = no_room();
    state.voice_rooms.clear();
    state.me.room = Some(RoomRef {
        party: Some("Old Guild".to_owned()),
        ..RoomRef::here(ROOM_GENERAL, "Lounge", PARTY_OLD_GUILD)
    });
    let mut phone = Phone::new(state);
    phone.press("phone-tab-room");
    let shows = |phone: &mut Phone| {
        let quads = painted_in(phone, "phone-no-rooms");
        quads.iter().map(|quad| quad.opacity).collect::<Vec<_>>()
    };
    assert_eq!(shows(&mut phone), [1.0]);
    lose(&mut phone, NIGHT_SHIFT, None);
    assert_eq!(shows(&mut phone), [0.5]);
    phone.change(|state| state.reconnecting = None);
    assert_eq!(shows(&mut phone), [1.0]);
}

#[test]
fn a_connection_that_is_back_leaves_the_page_as_it_was() {
    let mut phone = Phone::new(party());
    lose(&mut phone, NIGHT_SHIFT, None);
    assert_eq!(
        phone.window.text("phone-coming-back"),
        "Trying again. There is nothing you have to do."
    );
    phone.change(|state| state.reconnecting = None);
    assert!(!phone.exists("phone-connection-lost"));
    assert!(!phone.window.has_class("phone-page", "dim"));
    phone.press("phone-room-2");
    assert_eq!(phone.sent(), [Command::JoinRoom(ROOM_LATE_NIGHT)]);
}

#[test]
fn only_the_pages_of_the_lost_party_say_it() {
    let mut phone = Phone::new(party());
    // Another party of the same name is another party.
    lose(&mut phone, PARTY_OLD_GUILD, None);
    assert!(!phone.exists("phone-connection-lost"));

    lose(&mut phone, NIGHT_SHIFT, None);
    assert!(phone.exists("phone-connection-lost"));
    phone.press("phone-open-members");
    assert!(!phone.exists("phone-connection-lost"), "on the members");
    for (tab, says) in [("room", true), ("chat", false), ("you", false)] {
        phone.press(&format!("phone-tab-{tab}"));
        let found = phone.exists("phone-connection-lost");
        assert_eq!(found, says, "on the tab {tab}");
    }
    // The channel itself is a page of the party, the list of them is not.
    phone.change(|state| state.reconnecting = None);
    phone.press("phone-tab-parties");
    phone.press("phone-tab-parties");
    phone.press(&format!("phone-party-{}", NIGHT_SHIFT.0));
    phone.press("phone-channel-1");
    lose(&mut phone, NIGHT_SHIFT, None);
    assert!(phone.exists("phone-chat") && phone.exists("phone-connection-lost"));
}

#[test]
fn who_comes_back_to_a_room_is_not_offered_others() {
    let mut phone = Phone::new(no_room());
    phone.press("phone-tab-room");
    lose(&mut phone, NIGHT_SHIFT, Some("General"));
    assert!(phone.exists("phone-connection-lost"));
    assert!(!phone.exists("phone-no-room") && !phone.exists("phone-rooms"));
    lose(&mut phone, NIGHT_SHIFT, None);
    assert!(phone.exists("phone-no-room"));
    phone.sent();
    phone.press("phone-room-2");
    assert_eq!(phone.sent(), []);
    // The panel keeps clear of the head.
    let (_, y, ..) = phone.bounds("phone-connection-lost");
    assert!(close(y, SAFE.top + 60.0 + 4.0), "{y}");
}
