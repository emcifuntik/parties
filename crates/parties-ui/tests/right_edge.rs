//! Headless tests of what stands at the right edge of a row: it stays
//! there when the rest of the row gives way. (A row that had to give way
//! does not grow a space again: once a part of it went entirely, a space
//! before the buttons would leave them in the middle of the row.)

mod common;

use common::{Harness, close};
use parties_ui::{
    fixtures::{self, Pictures},
    model::ShellState,
};

/// The smallest window, and one between it and the design's.
const NARROW: [(u32, u32); 2] = [(1020, 640), (1180, 700)];

/// How far the right side of `inner` is from the right side of `outer`.
fn gap(shell: &mut Harness, inner: &str, outer: &str) -> f32 {
    let (inner, outer) = (shell.bounds(inner), shell.bounds(outer));
    (outer.0 + outer.2) - (inner.0 + inner.2)
}

/// `state` in a window of `size`.
fn sized(state: ShellState, size: (u32, u32)) -> Harness {
    let mut shell = Harness::with(state);
    shell.tree.resize(size.0, size.1);
    shell.pass();
    shell.pass();
    shell
}

/// The pairs of `state` hold the gap they have in the design's window at
/// every narrow size, with the names of the fixtures and with the longest
/// names a party admits.
fn holds(name: &str, state: &ShellState, pairs: &[(&str, &str)]) {
    let mut designed = Harness::with(state.clone());
    for (inner, outer) in pairs {
        let wanted = gap(&mut designed, inner, outer);
        let designed_width = designed.bounds(outer).2;
        for long in [false, true] {
            let state = if long {
                fixtures::with_long_names(state.clone())
            } else {
                state.clone()
            };
            for size in NARROW {
                let mut shell = sized(state.clone(), size);
                let found = gap(&mut shell, inner, outer);
                // The row is narrower than designed: something gave way.
                assert!(
                    shell.bounds(outer).2 < designed_width - 100.0,
                    "{name}: {outer} is as wide as in the design"
                );
                assert!(
                    close(found, wanted),
                    "{name}, {}x{}, long names: {long}: {inner} ends {found} px before the \
                     end of {outer}, {wanted} px in the design",
                    size.0,
                    size.1
                );
            }
        }
    }
}

#[test]
fn the_buttons_of_a_header_stay_at_its_right_edge() {
    let pictures = Pictures::none();
    holds(
        "chat",
        &fixtures::glass_shell(&pictures),
        &[("chat-members", "chat-header")],
    );
    holds(
        "room",
        &fixtures::glass_room(&pictures),
        &[("room-members", "room-header")],
    );
}

#[test]
fn the_button_of_a_stream_tile_stays_at_its_right_edge() {
    holds(
        "room",
        &fixtures::glass_room(&Pictures::none()),
        &[("stage-stream-4-watch", "stage-stream-4")],
    );
}

#[test]
fn the_buttons_over_a_stream_stay_at_the_right_edge_of_the_bar() {
    holds(
        "stream",
        &fixtures::glass_stream(&Pictures::none()),
        &[("stream-fullscreen", "stream-bar")],
    );
}
