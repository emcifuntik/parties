//! Headless tests of the grid of streams of a voice room.

mod common;

use common::{Harness, close};
use parties_ui::{
    fixtures::{self, Pictures},
    model::UserId,
};

fn streams() -> Harness {
    Harness::with(fixtures::glass_streams(&Pictures::none()))
}

#[test]
fn from_two_streams_on_the_stage_is_a_grid_of_two_columns() {
    let mut shell = streams();
    assert_eq!(shell.text("room-topic"), "2 screens and 2 cameras live");

    // ivan and Sara share screens, tuxick and IceTroll their cameras: two
    // rows of two tiles in the shape of a picture, in the middle of the
    // panel.
    let tiles: Vec<_> = [4, 3, 1, 2]
        .into_iter()
        .map(|owner| shell.bounds(&format!("stage-stream-{owner}")))
        .collect();
    for (index, tile) in tiles.iter().enumerate() {
        let (column, row) = ((index % 2) as f32, (index / 2) as f32);
        assert!(
            close(tile.0, 304.0 + column * 422.0),
            "column of tile {index}"
        );
        assert!(close(tile.1, 205.0 + row * 297.0), "row of tile {index}");
        assert!(close(tile.2, 410.0));
        assert!(close(tile.3, 285.0));
    }
    // No tile for someone without a stream.
    assert!(!shell.exists("stage-stream-5"));

    // Whoever is speaking is lit.
    assert!(shell.has_class("stage-stream-2", "speaking"));
    assert!(!shell.has_class("stage-stream-4", "speaking"));
}

#[test]
fn a_click_on_a_stream_watches_it_but_not_on_the_own_camera() {
    let mut shell = streams();
    shell.click("stage-stream-1");
    assert_eq!(shell.model.snapshot().stream_view, None);

    shell.click("stage-stream-3");
    let view = shell
        .model
        .snapshot()
        .stream_view
        .expect("the stream is watched");
    assert_eq!(view.owner, UserId(3));
    assert!(!shell.exists("streams-grid"));
}

#[test]
fn the_rows_shrink_in_a_low_window() {
    use parties_ui::theme::metrics::{WINDOW_MIN_HEIGHT, WINDOW_MIN_WIDTH};

    let mut shell = streams();
    shell.tree.resize(WINDOW_MIN_WIDTH, WINDOW_MIN_HEIGHT);
    shell.pass();
    let grid = shell.bounds("streams-grid");
    let panel = shell.bounds("room-panel");
    assert!(grid.1 >= panel.1 + 52.0, "the grid starts under the header");
    assert!(
        grid.1 + grid.3 <= panel.1 + panel.3,
        "the grid ends inside the panel: {} > {}",
        grid.1 + grid.3,
        panel.1 + panel.3
    );
    let tile = shell.bounds("stage-stream-4");
    assert!(tile.3 < 285.0);
}

#[test]
fn one_stream_keeps_the_stage_of_people() {
    let mut shell = Harness::room();
    assert!(!shell.exists("streams-grid"));
    assert_eq!(
        shell.text("room-topic"),
        "Hang out, no agenda. Streams welcome."
    );
    assert!(shell.exists("stage-stream-4-watch"));
}
