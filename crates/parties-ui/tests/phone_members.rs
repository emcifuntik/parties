//! The members of a party: in their groups, found by a part of their name,
//! and still under the eyes of who reads while others come and go.

mod common;

use common::{
    looks::{SIZES, cut, fills, has_icon, ids, ink, look, painted_in, restless, texts},
    people::{list, member, open, party_of},
    phone::{Phone, SIZE},
    room::lose,
};
use lurq::{
    app::events::{ScrollPhase, TouchPhase},
    node::color::Color,
};
use parties_ui::{
    Command,
    components::icon::Icon,
    model::{Member, MemberGroup, Presence, ShellState, UserId},
    theme::Tokens,
};

fn tokens(phone: &Phone) -> Tokens {
    Tokens::for_light(phone.window.model.light())
}

/// The members that are built, by their number, in the order they stand in.
fn built(phone: &Phone) -> Vec<u64> {
    let number = |id: String| id["phone-member-".len()..].parse().ok();
    ids(phone, "phone-member-")
        .into_iter()
        .filter_map(number)
        .collect()
}

/// Where the rows of the members in view are, from the top down.
fn in_view(phone: &mut Phone) -> Vec<(u64, f32)> {
    let (_, top, _, height) = phone.bounds("phone-member-list");
    let rows = built(phone).into_iter();
    let rows = rows.map(|user| (user, phone.bounds(&format!("phone-member-{user}")).1));
    let is_seen = |(_, y): &(u64, f32)| (top..top + height - 56.0).contains(y);
    rows.filter(is_seen).collect()
}

fn write(phone: &mut Phone, name: &str) {
    phone.press("phone-member-search");
    for letter in name.chars() {
        phone.window.key(&letter.to_string());
    }
    phone.settle();
}

/// Four members, one of each presence, of whom the second speaks.
fn four() -> ShellState {
    let mut members = list([1, 2, 3], [4]);
    let online = &mut members.groups[0].members;
    online[1].speaking = true;
    online[1].presence = Presence::Idle;
    online[2].presence = Presence::DoNotDisturb;
    members.hidden = 60;
    party_of(members)
}

#[test]
fn a_member_shows_who_they_are_and_what_they_do() {
    let mut phone = open(four(), SIZE);
    let tokens = tokens(&phone);
    assert_eq!(phone.title(), "Members");
    assert_eq!(phone.window.text("phone-line"), "Night Shift, 64 people");
    assert_eq!(built(&phone), [1, 2, 3, 4]);
    let all = texts(&phone, "phone-member-list");
    for text in ["Online", "3", "Offline", "1", "Show 60 more"] {
        assert!(all.iter().any(|here| here == text), "{text} in {all:?}");
    }
    // Nothing brings the others.
    let (x, y, width, height) = phone.bounds("phone-more-members");
    phone.tap((x + width / 2.0, y + height / 2.0));
    assert_eq!(phone.sent(), []);

    let row = "phone-member-1";
    assert_eq!(phone.bounds(row).3, 56.0);
    let words = texts(&phone, row);
    assert_eq!(words[words.len() - 2..], ["Member 1", "In General"]);
    assert!(ink(&mut phone, row).ends_with(&[tokens.text, tokens.text_muted]));
    let dots = |phone: &mut Phone, user: u64| -> Vec<Color> {
        fills(phone, &format!("phone-member-{user}"), (13.0, 13.0))
    };
    assert_eq!(dots(&mut phone, 1), [tokens.online]);
    assert_eq!(dots(&mut phone, 2), [tokens.idle]);
    assert_eq!(dots(&mut phone, 3), [tokens.do_not_disturb]);
    assert_eq!(dots(&mut phone, 4), []);
    // The ring of a voice is around the picture of 40.
    let rings = |phone: &mut Phone, user: u64| {
        let quads = painted_in(phone, &format!("phone-member-{user}"));
        let ring = quads.into_iter().filter(|quad| quad.width == 44.0);
        ring.filter_map(|quad| quad.border?.top).collect::<Vec<_>>()
    };
    assert_eq!(rings(&mut phone, 1).len(), 0);
    let ring = rings(&mut phone, 2);
    assert_eq!((ring[0].width, ring[0].color), (2.0, tokens.accent));

    // How much of a row shows the toolkit does not tell.
    let mut is_dim = |user: u64| {
        let who = format!("phone-member-{user}-who");
        phone.window.has_class(&who, "dim")
    };
    assert_eq!([1, 2, 3, 4].map(&mut is_dim), [false, false, false, true]);
}

#[test]
fn a_part_of_a_name_finds_its_members_and_nobody_is_said() {
    let mut members = list([11, 12, 21], [13]);
    members.hidden = 5;
    let mut phone = open(party_of(members), SIZE);
    assert!(!phone.exists("phone-member-search-clear"));
    write(&mut phone, "BER 1");
    assert_eq!(built(&phone), [11, 12, 13]);
    // It is not known whom of the others it would find.
    assert!(!phone.exists("phone-more-members"));
    let all = texts(&phone, "phone-member-list");
    assert!(!all.iter().any(|text| text == "3"), "a count in {all:?}");
    write(&mut phone, "2");
    assert_eq!(built(&phone), [12]);
    write(&mut phone, "9");
    assert_eq!(built(&phone), [] as [u64; 0]);
    assert_eq!(texts(&phone, "phone-nobody-found"), ["No one by that name"]);
    let (_, _, width, height) = phone.bounds("phone-member-search-clear");
    assert_eq!((width, height), (44.0, 44.0));

    // All are there again, and the keyboard is for the next name.
    phone.press("phone-member-search-clear");
    assert_eq!(built(&phone).len(), 4);
    let focused = phone.window.focused();
    assert_eq!(focused.as_deref(), Some("phone-member-search"));

    // Nobody is searched for on a page that is opened anew.
    write(&mut phone, "12");
    phone.press("phone-back");
    phone.press("phone-open-members");
    assert_eq!(built(&phone).len(), 4);
    assert_eq!(phone.window.model.member_search(), "");
}

#[test]
fn the_box_of_the_search_is_lit_while_it_is_written_into() {
    let mut phone = open(four(), SIZE);
    let tokens = tokens(&phone);
    let border = |phone: &mut Phone| {
        let (x, y, ..) = phone.bounds("phone-member-search-clear");
        let quads = phone.window.tree.painted_quads().into_iter();
        let mut boxes = quads.filter(|quad| {
            quad.height == 48.0 && quad.y < y && quad.x < x && quad.border.is_some()
        });
        boxes.find_map(|quad| quad.border?.top).unwrap().color
    };
    write(&mut phone, "m");
    assert_eq!(border(&mut phone), tokens.accent);
    assert!(has_icon(
        &mut phone,
        "phone-member-list",
        Icon::Search,
        tokens.text_muted
    ));
}

#[test]
fn a_finger_that_scrolls_the_list_sends_the_keyboard_away() {
    let mut phone = open(party_of(list(1..=100, [])), SIZE);
    phone.press("phone-member-search");
    phone.safe_area(common::phone::KEYBOARD);
    assert!(phone.window.focused().is_some());
    let mut at = |phase, y| phone.window.tree.finger(1, phase, 195.0, y, None);
    at(TouchPhase::Start, 400.0);
    at(TouchPhase::Move, 380.0);
    at(TouchPhase::Move, 340.0);
    at(TouchPhase::End, 340.0);
    phone.settle();
    assert_eq!(phone.window.focused(), None);
}

/// More rows than are near a window: its height and what is built beyond it.
const NEAR: usize = 30;

#[test]
fn of_five_thousand_those_near_the_view_are_built_and_the_sheet_leaves_it() {
    let mut phone = open(party_of(list(1..=3000, 3001..=5000)), SIZE);
    let mut most = 0;
    let mut seen = Vec::new();
    for _ in 0..40 {
        most = most.max(built(&phone).len());
        seen.extend(in_view(&mut phone).into_iter().map(|(user, _)| user));
        phone.scroll((195.0, 400.0), 350.0);
    }
    assert!(most <= NEAR, "{most} rows are built");
    seen.dedup();
    seen.sort_unstable();
    seen.dedup();
    let through: Vec<u64> = (1..=seen.len() as u64).collect();
    assert!(seen.len() > 200 && seen == through, "a gap in {seen:?}");

    // The sheet of a member comes and goes.
    let before = in_view(&mut phone);
    let (user, y) = before[3];
    phone.tap((195.0, y + 20.0));
    assert_eq!(phone.sent(), [Command::ToggleProfileCard(UserId(user))]);
    phone.change(|state| state.profile_card = Some(common::people::card(user)));
    assert!(phone.exists("phone-member"));
    assert_eq!(in_view(&mut phone), before);
    phone.tap((195.0, 120.0));
    assert!(!phone.exists("phone-member"));
    assert_eq!(in_view(&mut phone), before);

    // A list that lost most of its rows shows its end, and not a blank.
    phone.change(|state| state.members = list(1..=80, []));
    let left = in_view(&mut phone);
    assert_eq!(left.last().map(|(user, _)| *user), Some(80));
    assert!(left.len() > 8);
}

/// Where everybody who is still in view has gone, after `change`: that is
/// looked at in the first frame it is drawn in.
fn moved_by(phone: &mut Phone, change: impl FnOnce(&mut ShellState)) -> Vec<f32> {
    let before = in_view(phone);
    phone.begin(change);
    let after = in_view(phone);
    assert!(after.len() + 2 >= before.len(), "a blank: {after:?}");
    let now = |user: u64| after.iter().find(|(here, _)| *here == user);
    let both = before.iter().filter_map(|(user, y)| Some((y, now(*user)?)));
    let mut moved: Vec<f32> = both.map(|(was, (_, is))| (is - was).round()).collect();
    moved.dedup();
    moved
}

fn online(state: &mut ShellState) -> &mut Vec<Member> {
    &mut state.members.groups[0].members
}

#[test]
fn who_is_in_view_stays_there_while_others_come_and_go() {
    // Built whole, and only near the view.
    for people in [40, 4000] {
        let mut phone = open(party_of(list(101..=100 + people, [1, 2, 3])), SIZE);
        phone.scroll((195.0, 400.0), 700.0);
        assert_eq!(restless(&mut phone), 0);
        let first = in_view(&mut phone)[0].0;
        assert!(first > 105);

        // Somebody comes over the view, and many at once.
        let come = |state: &mut ShellState| {
            let new = (5000..5030).map(|user| member(user, Presence::Online, "Online"));
            online(state).splice(1..1, new);
        };
        assert_eq!(moved_by(&mut phone, come), [0.0]);
        // They leave again.
        let leave = |state: &mut ShellState| online(state).retain(|person| person.user.0 < 5000);
        assert_eq!(moved_by(&mut phone, leave), [0.0]);
        // A group comes over all of them.
        let owner = |state: &mut ShellState| {
            let group = MemberGroup {
                title: "Owner".to_owned(),
                count: Some(1),
                members: vec![member(9000, Presence::Online, "Online")],
            };
            state.members.groups.insert(0, group);
        };
        assert_eq!(moved_by(&mut phone, owner), [0.0]);
        phone.change(|state| drop(state.members.groups.remove(0)));
        // The first in view goes offline, to the other end of the list.
        let first = in_view(&mut phone)[0].0;
        let goes = |state: &mut ShellState| {
            online(state).retain(|person| person.user.0 != first);
            let gone = member(first, Presence::Offline, "Offline");
            state.members.groups[1].members.push(gone);
        };
        let moved = moved_by(&mut phone, goes);
        assert_eq!(moved.len(), 1, "{moved:?}");
        assert!(moved[0].abs() <= 56.0);
        // What they do moves nobody.
        let speak = |state: &mut ShellState| {
            for person in online(state) {
                person.speaking = !person.speaking;
            }
        };
        assert_eq!(moved_by(&mut phone, speak), [0.0]);
        assert_eq!(restless(&mut phone), 0);
        assert_eq!(phone.sent(), []);
    }
}

#[test]
fn two_changes_in_one_frame_move_nobody_either() {
    let mut phone = open(party_of(list(101..=4000, [])), SIZE);
    phone.scroll((195.0, 400.0), 3000.0);
    let before = in_view(&mut phone);
    let model = phone.window.model.clone();
    for new in [5001, 5002, 5003] {
        let mut state = model.snapshot();
        online(&mut state).insert(0, member(new, Presence::Online, "Online"));
        model.apply(state);
    }
    phone.window.pass();
    assert_eq!(in_view(&mut phone), before);
}

#[test]
fn a_list_at_its_top_shows_who_comes_first() {
    let mut phone = open(party_of(list(101..=200, [])), SIZE);
    let (_, search, ..) = phone.bounds("phone-member-search");
    phone.change(|state| online(state).insert(0, member(7, Presence::Online, "Online")));
    assert_eq!(in_view(&mut phone)[0].0, 7);
    assert_eq!(phone.bounds("phone-member-search").1, search);
}

#[test]
fn a_member_opens_by_a_tap_and_by_a_finger_that_rests_and_not_by_a_swipe() {
    let mut phone = open(four(), SIZE);
    let opens = [Command::ToggleProfileCard(UserId(3))];
    phone.slow_core();
    phone.press("phone-member-3");
    assert_eq!(phone.sent(), opens);
    phone.long_press("phone-member-3");
    assert_eq!(phone.sent(), opens);
    let (x, y, width, height) = phone.bounds("phone-member-3");
    let middle = y + height / 2.0;
    phone.swipe((x + width - 60.0, middle), (x + 60.0, middle));
    assert_eq!(phone.sent(), []);
}

#[test]
fn the_keyboard_goes_through_the_search_and_the_rows_in_any_state_of_the_list() {
    let mut phone = open(party_of(list(1..=4000, [])), SIZE);
    phone.press("phone-member-search");
    phone.window.key("Tab");
    assert_eq!(phone.window.focused().as_deref(), Some("phone-member-1"));
    phone.window.key("ArrowDown");
    phone.settle();
    assert_eq!(phone.window.focused().as_deref(), Some("phone-member-2"));
    phone.window.key("End");
    phone.settle();
    assert_eq!(phone.window.focused().as_deref(), Some("phone-member-4000"));
    phone.window.key("Enter");
    assert_eq!(
        phone.sent(),
        [Command::ToggleProfileCard(UserId(4000))],
        "Enter presses the row"
    );
}

#[test]
fn a_lost_party_leaves_the_list_to_be_read() {
    let mut phone = open(four(), SIZE);
    lose(&mut phone);
    assert!(phone.exists("phone-member-list"));
    assert!(!phone.window.has_class("phone-page", "dim"));
    phone.sent();
    phone.slow_core();
    phone.press("phone-member-1");
    assert_eq!(phone.sent(), [Command::ToggleProfileCard(UserId(1))]);
    phone.change(|state| {
        state.reconnecting = None;
        state.switcher.connected = None;
        state.switcher.view = parties_ui::model::View::Home;
    });
    assert_eq!(phone.title(), "Your parties");
}

#[test]
fn the_page_fits_every_window_with_long_names_and_wider_texts() {
    const LONG: &str = "Donaudampfschifffahrtsgesellschaft der Kapit\u{e4}ne zur See e. V.";
    for size in SIZES {
        let mut phone = open(four(), size);
        look(&mut phone, "the members", false);
        assert_eq!(cut(&phone), [] as [String; 0], "{size:?}");
        phone.change(|state| {
            for person in state
                .members
                .groups
                .iter_mut()
                .flat_map(|group| &mut group.members)
            {
                LONG.clone_into(&mut person.name);
                LONG.clone_into(&mut person.status);
            }
        });
        look(&mut phone, "the members with long names", true);
        phone.wider_texts();
        look(&mut phone, "the members with wide texts", true);
        assert_eq!(restless(&mut phone), 0);
    }
}

#[test]
fn a_wheel_that_moves_the_list_by_a_little_builds_nothing_twice() {
    let mut phone = open(party_of(list(1..=4000, [])), SIZE);
    phone.scroll((195.0, 400.0), 2000.0);
    let before = in_view(&mut phone);
    let tree = &mut phone.window.tree;
    tree.scroll(195.0, 400.0, 0.0, -20.0, ScrollPhase::Scroll);
    phone.settle();
    let after = in_view(&mut phone);
    let same = after.iter().find(|(user, _)| *user == before[2].0).unwrap();
    assert_eq!((before[2].1 - same.1).round(), 20.0);
}
