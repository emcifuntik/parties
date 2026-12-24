//! What has just come to the front hears no tap, and a finger that scrolls it
//! all the same: a page that opened, and the page under a sheet that was put
//! away.

mod common;

use common::{
    people::{card, list, open, party_of},
    phone::{Phone, SIZE},
};
use lurq::app::events::TouchPhase;
use parties_ui::{Command, model::UserId};

const ROW: &str = "phone-member-4";

/// The members of a party, whose rows send what they are asked to and get no
/// answer.
fn members() -> Phone {
    let mut phone = open(party_of(list(1..=200, [])), SIZE);
    phone.slow_core();
    phone
}

fn middle(phone: &mut Phone, id: &str) -> (f32, f32) {
    let (x, y, width, height) = phone.bounds(id);
    (x + width / 2.0, y + height / 2.0)
}

fn finger(phone: &mut Phone, phase: TouchPhase, at: (f32, f32)) {
    phone.window.tree.finger(1, phase, at.0, at.1, None);
}

/// A finger that goes up by 120 at once, and how far the list went with it.
fn scrolled(phone: &mut Phone) -> f32 {
    let before = phone.bounds(ROW).1;
    let at = (195.0, 500.0);
    finger(phone, TouchPhase::Start, at);
    for step in 1..=6_u8 {
        let y = at.1 - f32::from(step) * 20.0;
        finger(phone, TouchPhase::Move, (at.0, y));
    }
    phone.window.pass();
    let after = phone.bounds(ROW).1;
    finger(phone, TouchPhase::Cancel, (at.0, at.1 - 120.0));
    before - after
}

/// Members, with the sheet of one of them put away `gap` ago.
fn sheet_put_away(moves: bool, gap: u64) -> Phone {
    let mut phone = members();
    if moves {
        phone.with_motion();
    }
    phone.change(|state| state.profile_card = Some(card(2)));
    assert!(phone.exists("phone-member"));
    phone.begin(|state| state.profile_card = None);
    phone.advance(gap);
    phone.sent();
    phone
}

/// The page of the party with the members over it, which were opened `gap`
/// ago.
fn page_opened(moves: bool, gap: u64) -> Phone {
    let mut phone = Phone::new(party_of(list(1..=200, [])));
    if moves {
        phone.with_motion();
    }
    let at = middle(&mut phone, "phone-open-members");
    phone.touch(at);
    phone.window.pass();
    phone.advance(gap);
    phone.slow_core();
    phone.sent();
    phone
}

const OPENS: [Command; 1] = [Command::ToggleProfileCard(UserId(4))];

#[test]
fn a_row_hears_a_tap_only_once_it_was_on_show() {
    for came in [sheet_put_away, page_opened] {
        for moves in [false, true] {
            for (gap, hears) in [(60, false), (200, false), (390, false), (410, true)] {
                let mut phone = came(moves, gap);
                let at = middle(&mut phone, ROW);
                phone.touch(at);
                phone.window.pass();
                let expected: &[Command] = if hears { &OPENS } else { &[] };
                assert_eq!(phone.sent(), expected, "after {gap} ms, moves: {moves}");
            }
        }
    }
}

/// A finger that landed before is the second of two, whenever it lifts.
#[test]
fn a_finger_that_landed_too_early_presses_nothing_when_it_lifts() {
    for came in [sheet_put_away, page_opened] {
        let mut phone = came(false, 350);
        let at = middle(&mut phone, ROW);
        finger(&mut phone, TouchPhase::Start, at);
        phone.advance(100);
        finger(&mut phone, TouchPhase::End, at);
        phone.window.pass();
        assert_eq!(phone.sent(), []);
        phone.touch(at);
        phone.window.pass();
        assert_eq!(phone.sent(), OPENS, "and the next one is heard");
    }
}

/// The toolkit gives nobody the window while it carries a page or a sheet:
/// with less motion there is nothing to carry.
const SCROLLS: [(bool, u64); 4] = [(false, 40), (false, 200), (false, 350), (true, 390)];

#[test]
fn a_page_that_opened_is_scrolled_as_soon_as_it_stands() {
    for (moves, gap) in SCROLLS {
        let mut phone = page_opened(moves, gap);
        let went = scrolled(&mut phone);
        assert!(went > 60.0, "{went} after {gap} ms, moves: {moves}");
        assert_eq!(phone.sent(), []);
    }
}

#[test]
fn the_page_under_a_sheet_is_scrolled_as_soon_as_the_sheet_is_gone() {
    for (moves, gap) in SCROLLS {
        let mut phone = sheet_put_away(moves, gap);
        let went = scrolled(&mut phone);
        assert!(went > 60.0, "{went} after {gap} ms, moves: {moves}");
        assert_eq!(phone.sent(), []);
    }
}

/// A tap beside a sheet that is on its way out puts nothing away again.
#[test]
fn a_sheet_is_put_away_once() {
    let mut phone = members();
    phone.with_motion();
    phone.change(|state| state.profile_card = Some(card(2)));
    phone.sent();
    let beside = (195.0, 100.0);
    phone.touch(beside);
    phone.window.pass();
    assert_eq!(phone.sent(), [Command::CloseMenus]);
    phone.begin(|state| state.profile_card = None);
    for _ in 0..8 {
        phone.advance(50);
        phone.touch(beside);
        phone.window.pass();
        assert_eq!(phone.sent(), []);
    }
}
