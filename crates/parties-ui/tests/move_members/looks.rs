//! How the row of a member looks: with the grip under the pointer, and while
//! the member is held.

use lurq::layout::quad::QuadContent;
use parties_ui::{fixtures::ROOM_LATE_NIGHT, model::MoveUnderWay};

use super::window::*;
use crate::common::Harness;

/// How much of the grip of a row is drawn: nothing of one that is clear, or
/// where there is none. It stands 11 px from the left edge of a row under a
/// room and 8 px from the right edge of one of the members panel, 14 px wide.
fn grip(window: &mut Window, row: &str) -> f32 {
    let (x, y, width, height) = window.shell.bounds(row);
    let from = if row.starts_with("member-") {
        x + width - 8.0 - 14.0
    } else {
        x + 11.0
    };
    let quads = window.shell.quads();
    let drawn = quads.iter().find(|quad| {
        matches!(quad.content, QuadContent::Svg { .. })
            && (from..from + 14.0).contains(&(quad.x + quad.width / 2.0))
            && (y..y + height).contains(&(quad.y + quad.height / 2.0))
            && (quad.x - from).abs() < 3.0
    });
    drawn.map_or(0.0, |quad| quad.opacity)
}

#[test]
fn the_grip_shows_under_the_pointer_and_only_there() {
    let rows = [ON_THE_LEFT, ON_THE_RIGHT, OWN_ROWS[0], OWN_ROWS[1]];
    // Of a window with its motion: the grip comes and goes with a blend.
    let mut window = Window::new();
    window.shell = Harness::on_model(window.shell.model.clone(), true);
    for row in rows {
        window.goes_over("chat-panel");
        window.shell.settle();
        for other in rows {
            assert_eq!(grip(&mut window, other), 0.0, "{other}");
        }
        window.goes_over(row);
        window.shell.settle();
        for other in rows {
            let shown = if other == row { 1.0 } else { 0.0 };
            assert_eq!(grip(&mut window, other), shown, "{other} at {row}");
        }
    }
    // Whoever is in no voice room has none.
    window.goes_over(NADIA);
    window.shell.settle();
    assert_eq!(grip(&mut window, NADIA), 0.0);
}

#[test]
fn a_held_member_looks_held_in_both_panels_and_no_row_changes_its_place() {
    let mut window = Window::new();
    // Seven people in the rooms, each with a row in both panels.
    assert_eq!(window.classed("grip"), 14);
    let before: Vec<_> = ROWS.map(|row| window.shell.bounds(row)).into();
    window.takes(ON_THE_RIGHT);
    for row in ROWS {
        assert!(window.shell.has_class(row, "held"), "{row}");
        assert_eq!(grip(&mut window, row), 0.0, "{row}");
    }
    assert_eq!(window.classed("grip"), 12);
    let held: Vec<_> = ROWS.map(|row| window.shell.bounds(row)).into();
    assert_eq!(before, held, "no row changes its place under the pointer");
}

/// The block of the room a held member is in is dim as a whole: their row in
/// it is as light as those of the others there.
#[test]
fn a_held_row_is_dimmed_once() {
    let mut window = Window::new();
    window.takes(ON_THE_LEFT);
    assert_eq!(window.classed("refuses"), 1);
    assert_eq!(window.classed("dim"), 1, "the row of the members panel");
    window.goes_over("chat-panel");
    window.lets_go_over("chat-panel");
    assert_eq!(window.classed("dim"), 0);

    // On the way the block is whole, and the row alone is dim.
    window.changes(|state| {
        state.moves.under_way = vec![MoveUnderWay {
            user: ICE_TROLL,
            to: ROOM_LATE_NIGHT,
            said: false,
        }];
    });
    assert_eq!(window.classed("refuses"), 0);
    assert_eq!(window.classed("dim"), 2);
}
