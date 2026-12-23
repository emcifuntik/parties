//! Every page and sheet with something in it, in windows of several sizes,
//! with ordinary and with long names; and lists too long to be built whole.

mod common;

use std::time::{Duration, Instant};

use common::{
    looks::{self, SIZES, ids, safe_area},
    phone::{Phone, SIZE},
};
use lurq::{
    app::{events::ScrollPhase, window::SafeAreaInsets},
    layout::quad::{Quad, QuadContent},
};
use parties_ui::{
    Command,
    fixtures::{self, NIGHT_SHIFT, Pictures},
    model::{
        Avatar, PartyId, Reconnecting, Role, RoleId, RoleKind, RoomActivity, RoomId, RoomMember,
        ShellState, UserId,
    },
    theme::{Tokens, tokens::RADIUS_PANEL},
};

const LONG: &str = "Donaudampfschifffahrtsgesellschaft der Kapit\u{e4}ne zur See e. V.";

fn party() -> ShellState {
    let mut state = fixtures::glass_shell(&Pictures::none());
    state.party.owned = false;
    state
}

fn long(mut state: ShellState) -> ShellState {
    for party in &mut state.home.parties {
        party.name = LONG.to_owned();
        for room in &mut party.rooms {
            room.name = LONG.to_owned();
            room.people = 128;
        }
    }
    for channel in &mut state.text_channels {
        channel.mentions = 1000;
    }
    for role in &mut state.party_admin.roles.list {
        role.name = "Rechtsschutzversicherungs\u{e4}ltester".to_owned();
    }
    fixtures::with_long_names(state)
}

fn lose(phone: &mut Phone) {
    phone.change(|state| {
        state.reconnecting = Some(Reconnecting {
            party_id: Some(NIGHT_SHIFT),
            party: state.party.name.clone(),
            attempt: 1,
            next_try: String::new(),
            rejoin: Some(state.voice_rooms[0].name.clone()),
        });
    });
}

/// Goes through every page and sheet, and hands each to `look`.
fn walk(
    state: impl Fn() -> ShellState,
    size: (u32, u32),
    prepare: impl Fn(&mut Phone),
    look: impl Fn(&mut Phone, &str),
) {
    let open = || {
        let mut phone = Phone::sized(state(), size, safe_area(size));
        prepare(&mut phone);
        phone
    };
    let mut phone = open();
    look(&mut phone, "the party");
    phone.press("phone-party-more");
    assert!(phone.exists("phone-party-menu"));
    look(&mut phone, "the menu of the party");
    phone.window.model.dispatch(Command::CreatePartyJoinCode);
    phone.settle();
    assert!(phone.exists("phone-code-draft"));
    look(&mut phone, "a new code");
    phone.tap_in_sheet("phone-code-role");
    assert!(phone.exists("phone-choice"));
    look(&mut phone, "the roles for a code");
    phone.tap_in_sheet("phone-option-0");
    phone.window.model.dispatch(Command::AcceptPrompt);
    phone.settle();
    assert!(phone.exists("phone-code-made"));
    look(&mut phone, "a code");

    let mut phone = open();
    lose(&mut phone);
    look(&mut phone, "a lost party");
    phone.press("phone-back");
    look(&mut phone, "the parties");
    phone.long_press("phone-party-1");
    assert!(phone.exists("phone-listed-party"));
    look(&mut phone, "a party of the list");

    let mut phone = open();
    phone.change(|state| state.me.room = None);
    phone.press("phone-tab-room");
    assert!(phone.exists("phone-no-room"));
    look(&mut phone, "no room");
    phone.change(|state| state.home.parties.clear());
    phone.press("phone-tab-parties");
    phone.press("phone-tab-parties");
    assert!(phone.exists("phone-no-parties"));
    look(&mut phone, "no parties");
    phone.change(|state| state.switcher.connected = None);
    phone.press("phone-tab-chat");
    assert!(phone.exists("phone-no-party"));
    look(&mut phone, "no party in front");
}

/// The texts that are cut, but for the one of the voice strip about the lost
/// connection: the frame lets it end in an ellipsis, and the panel over the
/// page says the same whole.
fn cut(phone: &Phone) -> Vec<String> {
    let mut cut = looks::cut(phone);
    cut.retain(|text| text != "Connection lost, trying again");
    cut
}

#[test]
fn every_page_and_sheet_fits_its_window() {
    for size in SIZES {
        walk(
            party,
            size,
            |_| {},
            |phone, what| {
                looks::look(phone, &format!("{what} at {size:?}"), false);
                assert_eq!(bars(phone).len(), 0, "a bar on {what} at {size:?}");
            },
        );
    }
}

#[test]
fn long_names_end_in_an_ellipsis_and_nothing_else_does() {
    for size in SIZES {
        walk(
            || long(party()),
            size,
            |_| {},
            |phone, what| {
                let what = format!("{what} at {size:?}");
                looks::look(phone, &what, true);
                for text in cut(phone) {
                    // What is not a name is shorter than any of them.
                    assert!(text.chars().count() > 30, "{what}: {text:?} is cut");
                }
            },
        );
    }
}

#[test]
fn a_wider_typeface_has_room_on_every_page_and_sheet() {
    let size = (360, 640);
    walk(party, size, Phone::wider_texts, |phone, what| {
        looks::look(phone, what, false);
        let cut = cut(phone);
        assert!(cut.is_empty(), "{what}: {cut:?} is cut");
    });
}

/// The sheet about a new code in a party with `count` roles that can be
/// chosen for it.
fn draft_with_roles(count: u64, size: (u32, u32)) -> Phone {
    let mut state = party();
    let roles = &mut state.party_admin.roles.list;
    let place = roles
        .iter()
        .position(|role| role.kind == RoleKind::Custom)
        .expect("a role of the party's own");
    let role = roles.remove(place);
    roles.retain(|role| role.kind != RoleKind::Custom);
    let more = count - (roles.len() as u64 - 1);
    roles.splice(
        1..1,
        (1..=more).map(|number| Role {
            id: RoleId(1000 + number),
            name: format!("Role {number}"),
            ..role.clone()
        }),
    );
    let mut phone = Phone::sized(state, size, safe_area(size));
    phone.press("phone-party-more");
    phone.tap_in_sheet("phone-party-menu-code");
    phone
}

/// How many of twenty passes of a window nobody touches ask for another.
fn restless(phone: &mut Phone) -> usize {
    (0..20)
        .filter(|_| {
            phone.window.pass();
            phone.window.tree.needs_redraw()
        })
        .count()
}

#[test]
fn a_window_rests_once_a_long_list_was_left() {
    let middle = (195.0, 600.0);
    for (roles, by_back) in [(40, false), (60, false), (60, true)] {
        let mut phone = draft_with_roles(roles, SIZE);
        phone.tap_in_sheet("phone-code-role");
        scroll(&mut phone, middle, 1500.0);
        assert_eq!(restless(&mut phone), 0, "{roles} roles are open");
        if roles > 50 {
            assert!(!phone.exists("phone-option-3"), "the list did not scroll");
        }
        if by_back {
            assert!(phone.back());
        } else {
            phone.tap(middle);
        }
        assert!(phone.exists("phone-code-draft"));
        assert_eq!(restless(&mut phone), 0, "{roles} roles were left");
        phone.tap_in_sheet("phone-code-cancel");
        assert!(!phone.exists("phone-code-draft"));
        assert_eq!(restless(&mut phone), 0, "the sheet of {roles} is gone");
    }

    // The same of a page whose list has nothing left.
    let mut phone = Phone::new(many_rooms(200, 0));
    scroll(&mut phone, (195.0, 400.0), 6000.0);
    phone.change(|state| {
        state.voice_rooms.clear();
        state.text_channels.clear();
    });
    assert!(phone.exists("phone-no-channels"));
    assert_eq!(restless(&mut phone), 0, "the rooms are gone");
}

#[test]
fn a_list_opened_from_a_scrolled_draft_starts_at_its_top() {
    let size = (844, 390);
    let mut phone = draft_with_roles(30, size);
    let (x, _, width, _) = phone.in_sheet("sheet");
    let middle = (x + width / 2.0, 250.0);
    let head = |phone: &mut Phone| {
        let top = phone.in_sheet("sheet").1;
        phone.in_sheet("phone-choice-back").1 - top
    };
    phone.tap_in_sheet("phone-code-role");
    let unscrolled = head(&mut phone);
    phone.tap_in_sheet("phone-choice-back");
    scroll(&mut phone, middle, 1000.0);
    let (_, y, ..) = phone.in_sheet("phone-code-draft");
    assert!(y < 0.0, "the draft did not scroll");
    phone.tap_in_sheet("phone-code-role");
    assert_eq!(head(&mut phone), unscrolled);
}

#[test]
fn the_keyboard_leaves_the_note_of_a_code_in_view() {
    for size in SIZES {
        let mut phone = draft_with_roles(3, size);
        phone.tap_in_sheet("phone-code-note");
        let safe = safe_area(size);
        let covered = safe.bottom + 240.0;
        phone.safe_area(SafeAreaInsets {
            bottom: covered,
            keyboard: 240.0,
            ..safe
        });
        let is_seen = |phone: &mut Phone| {
            let top = phone.in_sheet("sheet").1;
            let (_, y, _, height) = phone.in_sheet("phone-code-note");
            let edge = size.1 as f32 - covered;
            assert!(y >= top && y + height <= edge, "{size:?}: {y} of {edge}");
        };
        is_seen(&mut phone);
        phone.window.key("x");
        phone.settle();
        is_seen(&mut phone);
    }
}

#[test]
fn a_sheet_too_high_for_its_window_scrolls() {
    let size = (844, 390);
    let mut phone = Phone::sized(party(), size, safe_area(size));
    phone.press("phone-party-more");
    phone.window.model.dispatch(Command::CreatePartyJoinCode);
    phone.settle();
    let edge = size.1 as f32 - safe_area(size).bottom;
    let end = |phone: &mut Phone| {
        let (_, y, _, height) = phone.in_sheet("phone-code-cancel");
        y + height
    };
    assert!(end(&mut phone) > edge, "all of it fits");
    let (x, y, width, _) = phone.in_sheet("sheet");
    assert!(y >= 8.0, "the sheet reaches {y}");
    scroll(&mut phone, (x + width / 2.0, 250.0), 1000.0);
    assert!(end(&mut phone) <= edge + 0.01, "the last button is hidden");
}

// --- The scroll bar ---

/// Where a bar of what scrolls is painted: nothing else is as narrow and as
/// high.
fn bars(phone: &Phone) -> Vec<Quad> {
    let mut quads = phone.window.tree.painted_quads();
    quads.retain(|quad| {
        quad.width <= 12.0
            && quad.height >= 30.0
            && quad.opacity > 0.0
            && matches!(quad.content, QuadContent::Rect { color, .. } if color.a() > 0)
    });
    quads
}

#[test]
fn the_bar_of_a_page_is_seen_while_it_scrolls_and_a_sheet_has_none() {
    let begin_to_scroll = |phone: &mut Phone, at: (f32, f32)| {
        assert_eq!(bars(phone).len(), 0, "at rest");
        let tree = &mut phone.window.tree;
        tree.scroll(at.0, at.1, 0.0, -40.0, ScrollPhase::Scroll);
        phone.advance(16);
    };
    // That the bar goes again is the toolkit's, by the clock of the frames a
    // window draws; here none is drawn.
    let mut phone = Phone::new(many_rooms(200, 0));
    begin_to_scroll(&mut phone, (195.0, 400.0));
    let seen = bars(&phone);
    let [bar] = seen.as_slice() else {
        panic!("{} bars while the page scrolls", seen.len());
    };
    let color = Tokens::for_light(phone.window.model.light()).text_faint;
    assert!(matches!(bar.content, QuadContent::Rect { color: found, .. } if found == color));
    assert_eq!(bar.width, 3.0);
    let (x, y, width, height) = phone.bounds("phone-rooms");
    assert_eq!(bar.x + bar.width, x + width - 3.0);
    assert!(bar.y >= y + RADIUS_PANEL);
    assert!(bar.y + bar.height <= y + height - RADIUS_PANEL);

    let mut phone = draft_with_roles(40, SIZE);
    phone.tap_in_sheet("phone-code-role");
    let first = phone.in_sheet("phone-option-0").1;
    begin_to_scroll(&mut phone, (195.0, 600.0));
    assert!(phone.in_sheet("phone-option-0").1 < first, "it scrolled");
    assert_eq!(bars(&phone).len(), 0, "in the sheet");
}

// --- Long lists ---

fn scroll(phone: &mut Phone, at: (f32, f32), by: f32) {
    let tree = &mut phone.window.tree;
    tree.scroll(at.0, at.1, 0.0, -by, ScrollPhase::Scroll);
    phone.settle();
}

/// The number at the end of an id.
fn number(id: &str) -> u64 {
    let number = id.rsplit('-').next().unwrap_or_default();
    number.parse().unwrap_or_else(|_| panic!("{id}"))
}

/// The rows of the list with the ids `start` and a number, from its start
/// to its end: how many are built at most, and that each is once in view.
fn goes_through(phone: &mut Phone, start: &str, count: u64, at_most: usize) {
    let is_row = |id: &String| id[start.len()..].parse::<u64>().is_ok();
    let (_, top, _, height) = phone.bounds("phone-content");
    let bottom = top + height;
    let mut next = 1;
    for _ in 0..500 {
        let built: Vec<String> = ids(phone, start).into_iter().filter(is_row).collect();
        assert!(built.len() <= at_most, "{} rows are built", built.len());
        assert!(!built.is_empty());
        // The rows in view follow the ones seen so far without a gap.
        for id in &built {
            let (_, y, _, height) = phone.bounds(id);
            let in_view = y < bottom && y + height > top;
            if in_view && number(id) == next {
                next += 1;
            }
            assert!(!in_view || number(id) < next, "{id} came before {next}");
        }
        if next > count {
            return;
        }
        scroll(phone, (195.0, 400.0), 300.0);
    }
    panic!("the list ended at {next} of {count}");
}

fn many_rooms(count: u64, people: u64) -> ShellState {
    let mut state = party();
    state.me.room = None;
    let room = state.voice_rooms[2].clone();
    state.voice_rooms = (1..=count)
        .map(|number| {
            let mut room = room.clone();
            room.id = RoomId(number);
            room.name = format!("Room {number}");
            room
        })
        .collect();
    state.voice_rooms[0].members = (1..=people)
        .map(|number| RoomMember {
            user: UserId(number),
            name: format!("Person {number}"),
            avatar: Avatar::monogram("P"),
            activity: RoomActivity::Listening,
        })
        .collect();
    state
}

/// More rows than are ever near a window of 844 pixels: its height and the
/// overscan at both ends, in the lowest rows there are.
const NEAR: usize = 40;

#[test]
fn two_hundred_rooms_are_built_as_they_come_into_view() {
    let mut phone = Phone::new(many_rooms(200, 0));
    goes_through(&mut phone, "phone-room-", 200, NEAR);
    let mut phone = Phone::new(many_rooms(200, 0));
    phone.press("phone-tab-room");
    goes_through(&mut phone, "phone-room-", 200, NEAR);
}

#[test]
fn five_hundred_people_are_built_as_they_come_into_view() {
    let mut phone = Phone::new(many_rooms(1, 500));
    goes_through(&mut phone, "phone-person-", 500, NEAR);
}

#[test]
fn many_parties_are_built_as_they_come_into_view() {
    let parties = |count: u64| {
        let mut state = fixtures::glass_home(&Pictures::none());
        let party = state.home.parties[1].clone();
        state.home.parties = (1..=count)
            .map(|number| {
                let mut party = party.clone();
                party.id = PartyId(number);
                party
            })
            .collect();
        state
    };
    // Forty are few enough to be there at once.
    let mut phone = Phone::new(parties(40));
    goes_through(&mut phone, "phone-party-", 40, 40);
    let mut phone = Phone::new(parties(200));
    goes_through(&mut phone, "phone-party-", 200, NEAR);
}

#[test]
fn the_arrows_reach_a_row_that_is_not_built() {
    let mut phone = Phone::new(many_rooms(200, 0));
    while phone.window.focused().as_deref() != Some("phone-room-1") {
        phone.window.key("Tab");
    }
    assert!(!phone.exists("phone-channel-3"));
    phone.window.key("End");
    phone.settle();
    assert_eq!(phone.window.focused().as_deref(), Some("phone-channel-3"));
    phone.window.key("Home");
    phone.settle();
    assert_eq!(phone.window.focused().as_deref(), Some("phone-room-1"));
}

#[test]
fn the_tab_in_front_scrolls_its_page_to_the_top() {
    let mut state = many_rooms(200, 0);
    state.me.room = None;
    let mut phone = Phone::new(state);
    phone.press("phone-tab-room");
    scroll(&mut phone, (195.0, 500.0), 5000.0);
    assert!(!phone.exists("phone-room-1"));
    phone.press("phone-tab-room");
    // The way up is the toolkit's and goes by the clock on the wall.
    let there = Instant::now() + Duration::from_secs(2);
    phone.window.tree.touch_tick(there);
    phone.settle();
    assert!(phone.exists("phone-room-1"));
}

#[test]
fn a_list_that_becomes_short_is_drawn_at_once() {
    for left in [120, 55, 51] {
        let mut phone = Phone::new(many_rooms(200, 0));
        scroll(&mut phone, (195.0, 400.0), 8000.0);
        phone.begin(|state| state.voice_rooms.truncate(left));
        let (_, top, _, height) = phone.bounds("phone-content");
        let in_view = |phone: &mut Phone, id: &str| {
            let (_, y, _, row) = phone.bounds(id);
            y < top + height && y + row > top
        };
        let mut rows = ids(&phone, "phone-room-");
        rows.retain(|id| in_view(&mut phone, id));
        let first = rows.len();
        phone.settle();
        let mut rows = ids(&phone, "phone-room-");
        rows.retain(|id| in_view(&mut phone, id));
        assert_eq!(first, rows.len(), "with {left} rooms left");
        assert!(first > 5, "{first} of {left} rooms are in view");
    }
}

#[test]
fn a_list_that_becomes_short_stays_in_view() {
    let mut phone = Phone::new(many_rooms(200, 0));
    scroll(&mut phone, (195.0, 400.0), 6000.0);
    phone.change(|state| state.voice_rooms.truncate(60));
    let (_, y, _, height) = phone.bounds("phone-channel-3");
    let end = phone.bounds("phone-rooms");
    assert!(
        y + height <= end.1 + end.3 && y > end.1,
        "the end is at {y}"
    );
    phone.safe_area(SafeAreaInsets::default());
    assert!(phone.exists("phone-channel-3"));
}
