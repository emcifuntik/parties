//! What a finger, a second press and the wheel do on the rows of members.

use lurq::app::events::{MouseButton, ScrollPhase, TouchPhase};

use parties_ui::fixtures::{self, Pictures};

use super::window::*;

/// A finger taps the middle of a row.
fn taps(window: &mut Window, row: &str) {
    let (x, y) = window.middle(row);
    for phase in [TouchPhase::Start, TouchPhase::End] {
        window.shell.tree.finger(1, phase, x, y, None);
    }
    window.shell.pass();
}

/// Holds whoever is in `row`, brings them back and lets go of them.
fn holds_and_brings_back(window: &mut Window, row: &str) {
    let (x, y) = window.middle(row);
    window.takes(row);
    window.goes_over("room-3");
    window.goes_to((x, y));
    window.shell.tree.mouse_up(x, y, MouseButton::Left);
    window.shell.pass();
}

#[test]
fn a_finger_opens_the_card_from_either_panel_and_closes_it() {
    for row in ROWS {
        let mut window = Window::new();
        taps(&mut window, row);
        assert_eq!(window.card(), Some(ICE_TROLL), "{row}");
        taps(&mut window, row);
        assert_eq!(window.card(), None, "{row}");
    }
    // Where the mouse opens nothing.
    let mut window = Window::new();
    window.shell.click(ON_THE_RIGHT);
    assert_eq!(window.card(), None);
}

#[test]
fn a_tap_after_a_hold_with_the_mouse_opens_the_card() {
    let mut window = Window::new();
    holds_and_brings_back(&mut window, ON_THE_LEFT);
    assert_eq!(window.card(), None);
    taps(&mut window, ON_THE_LEFT);
    assert_eq!(window.card(), Some(ICE_TROLL));
}

#[test]
fn a_press_right_after_a_hold_of_oneself_does_not_rename() {
    let renames = |window: &Window| window.shell.model.snapshot().renaming.is_some();
    let own = OWN_ROWS[0];
    let mut window = Window::new();
    holds_and_brings_back(&mut window, own);
    window.shell.click(own);
    assert!(!renames(&window));
    // Two clicks of their own still do.
    window.shell.click(own);
    window.shell.click(own);
    assert!(renames(&window));
}

/// The name on the tile is no row: no hold is ever about a press on it.
#[test]
fn a_double_click_on_the_tile_renames_after_a_hold_and_a_press_on_a_row() {
    let mut window = Window::with(fixtures::glass_room(&Pictures::none()));
    holds_and_brings_back(&mut window, ON_THE_LEFT);
    window.shell.click(ON_THE_LEFT);
    assert_eq!(window.card(), Some(ICE_TROLL));
    window.shell.key("Escape");
    assert_eq!(window.card(), None);
    window.shell.click("stage-own-name");
    window.shell.click("stage-own-name");
    assert!(window.shell.model.snapshot().renaming.is_some());
}

#[test]
fn the_wheel_scrolls_the_rooms_wherever_a_held_member_is() {
    let mut window = Window::with(many_rooms());
    let (x, y) = window.middle("room-2");
    let turns = |window: &mut Window, by: f32| {
        window.shell.tree.wheel(x, y, 0.0, by, ScrollPhase::Scroll);
        window.shell.pass();
        window.shell.pass();
    };
    let top = window.shell.bounds("room-1").1;
    window.takes(ON_THE_LEFT);
    window.goes_to((x, y));
    assert!(window.shell.exists("room-2-takes"));

    turns(&mut window, -120.0);
    assert_eq!(window.shell.bounds("room-1").1, top - 120.0);
    assert!(!window.shell.exists("room-2-takes"), "it went from under");
    turns(&mut window, 500.0);
    assert_eq!(window.shell.bounds("room-1").1, top, "no further than that");
    assert!(window.shell.exists("room-2-takes"));

    // Over the chat it is the rooms that scroll too.
    window.goes_over("chat-panel");
    let (x, y) = window.middle("chat-panel");
    let tree = &mut window.shell.tree;
    tree.wheel(x, y, 0.0, -120.0, ScrollPhase::Scroll);
    window.shell.pass();
    assert_eq!(window.shell.bounds("room-1").1, top - 120.0);
    assert!(window.holds());
}
