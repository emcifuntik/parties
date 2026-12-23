//! "Your parties" on the phone: a row for each party with how the client
//! stands with it, what a tap and a finger that rests do, the way to add
//! one, and the pages of a party while none is in front.

mod common;

use std::time::Duration;

use common::{
    close,
    looks::{self, texts},
    phone::Phone,
};
use lurq::{images::wait_for_decoded_images, layout::quad::QuadContent};
use parties_ui::{
    Command,
    components::icon::Icon,
    fixtures::{self, NIGHT_SHIFT, PARTY_OLD_GUILD, Pictures},
    model::{
        Avatar, PartyCard, PartyId, PartyLink, Picture, Prompt, Reconnecting, ShellState, View,
    },
    theme::Tokens,
};

const CINEMA: PartyId = PartyId(2);
const BASEMENT: PartyId = PartyId(4);

fn home() -> ShellState {
    fixtures::glass_home(&Pictures::none())
}

fn row(party: PartyId) -> String {
    format!("phone-party-{}", party.0)
}

fn state_of(phone: &mut Phone, party: PartyId) -> String {
    phone.window.text(&format!("{}-state", row(party)))
}

fn losing(party: PartyId) -> Reconnecting {
    Reconnecting {
        party_id: Some(party),
        party: String::new(),
        attempt: 1,
        next_try: String::new(),
        rejoin: None,
    }
}

fn change_link(phone: &mut Phone, party: PartyId, link: PartyLink) {
    phone.change(|state| card(state, party).link = link);
}

fn card(state: &mut ShellState, id: PartyId) -> &mut PartyCard {
    let mut parties = state.home.parties.iter_mut();
    parties.find(|party| party.id == id).expect("the party")
}

#[test]
fn every_party_has_a_row_with_how_the_client_stands_with_it() {
    let mut phone = Phone::new(home());
    let parties = phone.window.model.snapshot().home.parties;
    for party in &parties {
        assert!(texts(&phone, &row(party.id)).contains(&party.name));
        let private = format!("{}-private", row(party.id));
        assert_eq!(phone.exists(&private), party.locked, "{}", party.name);
    }
    assert_eq!(state_of(&mut phone, NIGHT_SHIFT), "12 of 64 online");
    assert_eq!(state_of(&mut phone, CINEMA), "7 of 32 online");
    let seen = "Offline, last seen 3 days ago";
    assert_eq!(state_of(&mut phone, PARTY_OLD_GUILD), seen);
    let never = PartyLink::Offline {
        last_seen: PartyLink::NEVER_SEEN.to_owned(),
    };
    change_link(&mut phone, PARTY_OLD_GUILD, never);
    assert_eq!(state_of(&mut phone, PARTY_OLD_GUILD), "Offline");
    change_link(&mut phone, PARTY_OLD_GUILD, PartyLink::OtherServer);
    let other = state_of(&mut phone, PARTY_OLD_GUILD);
    assert_eq!(other, "Answers with another key");

    // One that is connected to for the first time was not lost.
    let first = PartyLink::Reconnecting { attempt: 1 };
    change_link(&mut phone, BASEMENT, first);
    assert_eq!(state_of(&mut phone, BASEMENT), "Connecting");
    phone.change(|state| state.reconnecting = Some(losing(BASEMENT)));
    assert_eq!(state_of(&mut phone, BASEMENT), "Reconnecting");
}

/// The sides of the dot of a row and of the picture of its party.
const DOT: (f32, f32) = (8.0, 8.0);
const TILE: (f32, f32) = (48.0, 48.0);

#[test]
fn the_dot_of_a_row_says_how_the_client_stands_with_the_party() {
    let mut phone = Phone::new(home());
    let tokens = Tokens::for_light(phone.window.model.light());
    let offline = PartyLink::Offline {
        last_seen: PartyLink::NEVER_SEEN.to_owned(),
    };
    let trying = PartyLink::Reconnecting { attempt: 1 };
    for (link, color) in [
        (offline, tokens.text_faint),
        (PartyLink::OtherServer, tokens.do_not_disturb),
        (trying, tokens.idle),
    ] {
        change_link(&mut phone, PARTY_OLD_GUILD, link.clone());
        let dots = looks::fills(&mut phone, &row(PARTY_OLD_GUILD), DOT);
        assert_eq!(dots, [color], "{link:?}");
    }
    for party in [NIGHT_SHIFT, CINEMA] {
        assert_eq!(looks::fills(&mut phone, &row(party), DOT), [tokens.online]);
    }
}

#[test]
fn the_connected_party_is_lit_and_has_its_picture() {
    const PICTURE: &[u8] = include_bytes!("../../../images/graphite-sara-40.png");
    let mut phone = Phone::new(home());
    let tokens = Tokens::for_light(phone.window.model.light());
    let (lit, tile) = (tokens.block_lit.fill, tokens.tile_party.fill);
    for (party, connected) in [(NIGHT_SHIFT, true), (CINEMA, false)] {
        let row = row(party);
        assert_eq!(looks::is_filled(&mut phone, &row, lit), connected);
        let found = looks::fills(&mut phone, &row, TILE);
        let expected = if connected { tile } else { tokens.tile.fill };
        assert_eq!(found, [expected], "{party:?}");
    }

    let pictures = |phone: &mut Phone| {
        let mut quads = looks::painted_in(phone, &row(NIGHT_SHIFT));
        quads.retain(|quad| matches!(quad.content, QuadContent::Image { .. }));
        quads
            .into_iter()
            .map(|quad| (quad.width, quad.height))
            .collect::<Vec<_>>()
    };
    phone.change(|state| card(state, NIGHT_SHIFT).picture = None);
    assert_eq!(pictures(&mut phone), []);
    phone.change(|state| card(state, NIGHT_SHIFT).picture = Some(Picture::from_bytes(PICTURE)));
    // The toolkit decodes on a thread of its own.
    assert!(wait_for_decoded_images(Duration::from_secs(20)));
    phone.settle();
    assert_eq!(pictures(&mut phone), [TILE]);
}

#[test]
fn the_connected_party_shows_three_rooms_with_five_of_their_people() {
    let mut phone = Phone::new(home());
    let people = |count: usize| vec![Avatar::monogram("Z"); count];
    phone.change(|state| {
        let party = card(state, NIGHT_SHIFT);
        let room = party.rooms[0].clone();
        party.rooms = (1..=4)
            .map(|number| {
                let mut room = room.clone();
                room.name = format!("Room {number}");
                room.avatars = people(8);
                room.people = 11;
                room
            })
            .collect();
        party.rooms[1].avatars = people(2);
        party.rooms[1].people = 2;
        // What is left over of a party that is not connected.
        card(state, CINEMA).rooms = vec![room];
    });
    let lines = texts(&phone, &row(NIGHT_SHIFT));
    let count = |text: &str| lines.iter().filter(|line| *line == text).count();
    for number in 1..=3 {
        assert_eq!(count(&format!("Room {number}")), 1);
    }
    assert_eq!(count("Room 4"), 0);
    assert_eq!(count("Z"), 5 + 2 + 5);
    assert_eq!(count("+6"), 2);
    // A line of the party, three of rooms, and what is under them.
    let (_, _, _, height) = phone.bounds(&row(NIGHT_SHIFT));
    assert!(close(height, 72.0 + 3.0 * 32.0 + 8.0), "{height}");
    let (_, _, _, height) = phone.bounds(&row(CINEMA));
    assert!(close(height, 72.0), "{height}");
}

#[test]
fn a_tap_opens_a_party_that_answers_and_tries_one_that_does_not() {
    let mut phone = Phone::new(home());
    phone.press(&row(PARTY_OLD_GUILD));
    assert_eq!(phone.sent(), [Command::RetryParty(PARTY_OLD_GUILD)]);
    assert!(phone.exists("phone-parties"));

    change_link(&mut phone, PARTY_OLD_GUILD, PartyLink::OtherServer);
    phone.press(&row(PARTY_OLD_GUILD));
    assert_eq!(phone.sent(), [Command::RetryParty(PARTY_OLD_GUILD)]);

    let trying = PartyLink::Reconnecting { attempt: 3 };
    change_link(&mut phone, BASEMENT, trying);
    phone.press(&row(BASEMENT));
    assert_eq!(phone.sent(), [], "it is being tried already");
    // One that was lost has its page, whichever of the two says so.
    for in_front in [None, Some(BASEMENT)] {
        let mut phone = Phone::new(home());
        change_link(&mut phone, BASEMENT, PartyLink::Reconnecting { attempt: 1 });
        phone.change(|state| {
            state.switcher.connected = in_front;
            state.reconnecting = Some(losing(BASEMENT));
        });
        phone.press("phone-tab-parties");
        phone.sent();
        phone.press(&row(BASEMENT));
        assert_eq!(phone.sent(), [Command::ShowView(View::Party(BASEMENT))]);
        assert!(phone.exists("phone-party") && phone.exists("phone-connection-lost"));
    }

    for party in [CINEMA, NIGHT_SHIFT] {
        let mut phone = Phone::new(home());
        phone.press(&row(party));
        assert_eq!(phone.sent(), [Command::ShowView(View::Party(party))]);
        assert!(phone.exists("phone-party"));
    }
}

#[test]
fn a_finger_that_rests_on_a_party_opens_its_sheet() {
    let mut phone = Phone::new(home());
    phone.long_press(&row(PARTY_OLD_GUILD));
    // The finger pressed nothing when it lifted.
    assert_eq!(phone.sent(), [Command::ToggleHomeMenu(PARTY_OLD_GUILD)]);
    assert!(phone.exists("phone-listed-party"));
    assert_eq!(phone.window.text("phone-sheet-title"), "Old Guild");
    phone.tap_in_sheet("phone-listed-party-retry");
    assert_eq!(
        phone.sent(),
        [Command::CloseMenus, Command::RetryParty(PARTY_OLD_GUILD)]
    );
    assert!(!phone.exists("phone-listed-party"));

    // One that is connected has nothing to try again.
    phone.long_press(&row(NIGHT_SHIFT));
    assert!(phone.exists("phone-listed-party"));
    assert!(!phone.exists("phone-listed-party-retry"));

    assert!(phone.back());
    assert!(!phone.exists("phone-listed-party") && phone.exists("phone-parties"));
}

#[test]
fn a_party_is_removed_after_a_question() {
    for with_motion in [false, true] {
        let mut phone = Phone::new(home());
        if with_motion {
            phone.with_motion();
        }
        phone.long_press(&row(PARTY_OLD_GUILD));
        phone.sent();
        phone.tap_in_sheet("phone-listed-party-forget");
        assert_eq!(
            phone.sent(),
            [
                Command::CloseMenus,
                Command::AskForgetParty(PARTY_OLD_GUILD)
            ]
        );
        assert!(!phone.exists("phone-listed-party"), "{with_motion}");
        assert!(phone.exists("phone-question"), "{with_motion}");
        assert!(phone.exists(&row(PARTY_OLD_GUILD)), "it is only asked");
        phone.tap_in_sheet("phone-question-accept");
        assert_eq!(phone.sent(), [Command::AcceptPrompt]);
        assert!(!phone.exists(&row(PARTY_OLD_GUILD)));
        assert!(!phone.exists("phone-question"), "{with_motion}");
    }
}

#[test]
fn one_sheet_goes_down_before_the_next_comes_up() {
    let mut phone = Phone::new(home());
    phone.with_motion();
    phone.long_press(&row(PARTY_OLD_GUILD));
    phone.begin(|state| {
        state.home_menu = None;
        state.prompt = Some(Prompt::Confirm(parties_ui::model::Confirm::leave("One")));
    });
    let mut both = 0;
    let mut came = false;
    for _ in 0..60 {
        phone.advance(16);
        let (first, second) = (
            phone.exists("phone-listed-party"),
            phone.exists("phone-question"),
        );
        both += usize::from(first && second);
        assert!(!(came && first), "the first came back");
        came |= second;
    }
    assert!(came, "the second never came");
    assert_eq!(both, 0, "both were up");
}

#[test]
fn a_party_is_added_with_a_code() {
    let mut phone = Phone::new(home());
    phone.press("phone-join");
    assert_eq!(phone.sent(), [Command::JoinWithCode]);

    // Without a party the page says how to get one.
    phone.change(|state| {
        state.join = None;
        state.home.parties.clear();
    });
    assert!(!phone.exists("phone-party-list"));
    assert_eq!(texts(&phone, "phone-no-parties").len(), 2);
    phone.press("phone-join");
    assert_eq!(phone.sent(), [Command::JoinWithCode]);
}

#[test]
fn a_private_party_has_its_lock() {
    let mut phone = Phone::new(home());
    phone.change(|state| {
        card(state, NIGHT_SHIFT).locked = true;
        card(state, CINEMA).locked = false;
    });
    assert!(looks::has_sign(
        &mut phone,
        &row(NIGHT_SHIFT),
        Icon::Lock,
        false
    ));
    assert!(!looks::has_sign(
        &mut phone,
        &row(CINEMA),
        Icon::Lock,
        false
    ));
}

// --- No party in front ---

/// Nothing is connected and nothing is in front.
fn nowhere() -> ShellState {
    let mut state = home();
    state.switcher.connected = None;
    state.me.room = None;
    state
}

#[test]
fn a_page_without_a_party_says_so_and_leads_to_the_parties() {
    for tab in ["phone-tab-room", "phone-tab-chat"] {
        let mut phone = Phone::new(nowhere());
        phone.press(tab);
        assert!(phone.exists("phone-no-party"), "{tab}");
        assert!(!phone.exists("phone-no-room"), "{tab}");
        phone.press("phone-to-parties");
        assert!(phone.exists("phone-party-list"), "{tab}");
    }
}

#[test]
fn the_first_party_fills_the_page_that_waits_for_it() {
    for (tab, page) in [
        ("phone-tab-room", "phone-room"),
        ("phone-tab-chat", "phone-channels"),
    ] {
        // The state shows the party with it, or goes on showing the list.
        for view in [View::Party(NIGHT_SHIFT), View::Home] {
            let mut phone = Phone::new(nowhere());
            phone.press(tab);
            phone.change(|state| {
                state.switcher.connected = Some(NIGHT_SHIFT);
                state.switcher.view = view;
            });
            assert!(phone.exists(page), "{tab}, {view:?}");
            assert!(!phone.exists("phone-no-party"), "{tab}, {view:?}");
            let shown = phone.window.model.snapshot().switcher.view;
            assert_eq!(shown, View::Party(NIGHT_SHIFT), "{tab}");
            phone.press("phone-tab-parties");
            assert!(phone.exists("phone-party"), "{tab}, {view:?}");
            phone.press("phone-back");
            assert!(phone.exists("phone-parties"), "{tab}, {view:?}");
        }
    }
}
