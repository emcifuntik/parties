//! Headless tests of the grid of streams of a voice room.

mod common;

use common::{Harness, close};
use parties_ui::{
    Command,
    fixtures::{self, Pictures},
    model::{RoomStream, ShellState, StreamSource, UserId},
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
    assert_eq!((view.owner, view.source), (UserId(3), StreamSource::Screen));
    assert!(!shell.exists("streams-grid"));
}

/// The grid of the fixture with ivan's camera next to his screen.
fn a_screen_and_a_camera_of_one_member() -> ShellState {
    let mut state = fixtures::glass_streams(&Pictures::none());
    for room in &mut state.voice_rooms {
        let Some(at) = room
            .streams
            .iter()
            .position(|stream| stream.owner == UserId(4))
        else {
            continue;
        };
        let camera = RoomStream {
            source: StreamSource::Camera,
            quality: "720p, 30 fps".to_owned(),
            ..room.streams[at].clone()
        };
        room.streams.insert(at + 1, camera);
    }
    state
}

#[test]
fn a_member_who_shares_a_screen_and_a_camera_has_two_tiles_and_each_opens_its_own_stream() {
    let mut shell = Harness::with(a_screen_and_a_camera_of_one_member());
    assert_eq!(shell.text("room-topic"), "2 screens and 3 cameras live");

    // Two tiles of the same size, side by side: the screen keeps the id a
    // member's only stream has, the camera says what it is.
    let screen = shell.bounds("stage-stream-4");
    let camera = shell.bounds("stage-stream-4-camera");
    assert!(close(screen.2, camera.2) && close(screen.3, camera.3));
    assert!(close(screen.1, camera.1), "in one row");
    assert!(close(camera.0, screen.0 + 422.0), "in the next column");
    // A member with one stream has one tile, whatever the stream is.
    assert!(shell.exists("stage-stream-2") && !shell.exists("stage-stream-2-camera"));
    assert!(shell.exists("stage-stream-3") && !shell.exists("stage-stream-3-screen"));

    // The camera opens the camera.
    shell.click("stage-stream-4-camera");
    let view = shell.model.snapshot().stream_view.expect("on show");
    assert_eq!((view.owner, view.source), (UserId(4), StreamSource::Camera));
    assert!(!shell.exists("streams-grid"));
    assert!(shell.exists("stream-view"));

    // Back to the tiles, and the screen opens the screen.
    shell.model.dispatch(Command::ShowRoom);
    shell.pass();
    assert!(shell.exists("streams-grid"));
    shell.click("stage-stream-4");
    let view = shell.model.snapshot().stream_view.expect("on show");
    assert_eq!((view.owner, view.source), (UserId(4), StreamSource::Screen));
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

/// The longest thing a share says about going out lower than it was set.
const NOTE: &str = "Sent at up to 640 kbps and 21 fps: the server refused more";

/// `state` with `note` on the stream `owner` shares into the room.
fn noted(mut state: ShellState, owner: u64, note: &str) -> ShellState {
    for room in &mut state.voice_rooms {
        for stream in &mut room.streams {
            if stream.owner == UserId(owner) {
                note.clone_into(&mut stream.note);
            }
        }
    }
    state
}

/// The streams of `state` as a party tells them to somebody who shares
/// none of them: nobody's number of viewers is known.
fn unknown_audience(mut state: ShellState) -> ShellState {
    for room in &mut state.voice_rooms {
        for stream in &mut room.streams {
            stream.watching = None;
        }
    }
    state
}

#[test]
fn a_stream_whose_viewers_are_not_known_shows_no_number() {
    // One stream on the stage of people: the fixture knows three.
    let mut known = Harness::room();
    assert_eq!(known.text("stage-stream-4-watching"), "3 watching");
    let watch = known.bounds("stage-stream-4-watch");

    // A party tells only the one who shares who watches. For everyone
    // else there is no number, and no "0 watching" in its place; the
    // button stands where it stood.
    let room = fixtures::glass_room(&Pictures::none());
    let mut shell = Harness::with(unknown_audience(room));
    assert!(!shell.exists("stage-stream-4-watching"));
    assert_eq!(shell.bounds("stage-stream-4-watch"), watch);

    // The grid: the same for the badge at the top right of a tile.
    let mut known = streams();
    assert!(known.exists("stage-stream-4-audience"));
    let grid = fixtures::glass_streams(&Pictures::none());
    let mut shell = Harness::with(unknown_audience(grid));
    assert!(!shell.exists("stage-stream-4-audience"));
    assert!(!shell.exists("stage-stream-1-audience"));
}

/// Whether the box `inner` lies inside the box `outer`.
fn inside(inner: (f32, f32, f32, f32), outer: (f32, f32, f32, f32)) -> bool {
    inner.0 >= outer.0
        && inner.1 >= outer.1
        && inner.0 + inner.2 <= outer.0 + outer.2 + 0.01
        && inner.1 + inner.3 <= outer.1 + outer.3 + 0.01
}

#[test]
fn a_share_that_goes_out_lower_than_it_was_set_says_so_on_its_tile() {
    // One stream: the tile on the stage of people. Without a note the
    // line under the name says what the stream is.
    let mut plain = Harness::room();
    assert!(!plain.exists("stage-stream-4-note"));
    let tile = plain.bounds("stage-stream-4");
    let watch = plain.bounds("stage-stream-4-watch");

    let room = fixtures::glass_room(&Pictures::none());
    let mut shell = Harness::with(noted(room, 4, NOTE));
    assert_eq!(shell.text("stage-stream-4-note"), NOTE);
    // The tile and its button stand where they stood: the note takes the
    // place of the line under the name, inside the tile, and ends before
    // what stands to its right.
    assert_eq!(shell.bounds("stage-stream-4"), tile);
    assert_eq!(shell.bounds("stage-stream-4-watch"), watch);
    let note = shell.bounds("stage-stream-4-note");
    assert!(inside(note, tile), "{note:?} in {tile:?}");
    assert!(
        note.0 + note.2 < watch.0,
        "the note ends at {}, the button starts at {}",
        note.0 + note.2,
        watch.0
    );

    // Several streams: the grid. The user's own camera says it in the
    // same place, and the tiles of the others say what they are.
    let mut plain = streams();
    let tile = plain.bounds("stage-stream-1");
    let mut shell = Harness::with(noted(
        fixtures::glass_streams(&Pictures::none()),
        1,
        "Sent at 720p: the limit of your roles",
    ));
    assert_eq!(
        shell.text("stage-stream-1-note"),
        "Sent at 720p: the limit of your roles"
    );
    assert_eq!(shell.bounds("stage-stream-1"), tile);
    assert!(inside(shell.bounds("stage-stream-1-note"), tile));
    assert!(!shell.exists("stage-stream-4-note"));
}

#[test]
fn the_diagnostics_card_has_the_note_whole() {
    // The stream on show with its diagnostics open, as the frame draws it.
    let mut plain = Harness::stream();
    assert!(!plain.exists("stream-diagnostics-note"));
    let card = plain.bounds("stream-diagnostics");

    let stream = fixtures::glass_stream(&Pictures::none());
    let mut shell = Harness::with(noted(stream, 4, NOTE));
    assert_eq!(shell.text("stream-diagnostics-note"), NOTE);
    // The card is as wide as it was and taller by the note, which lies
    // inside its padding, under the numbers, on as many lines as it
    // takes.
    let noted = shell.bounds("stream-diagnostics");
    assert_eq!((noted.0, noted.1, noted.2), (card.0, card.1, card.2));
    assert!(noted.3 > card.3);
    let note = shell.bounds("stream-diagnostics-note");
    assert!(close(note.0, noted.0 + 12.0));
    assert!(close(note.2, noted.2 - 24.0));
    assert!(note.3 >= 14.0, "the note has a line: {} px high", note.3);
    assert!(close(note.1 + note.3, noted.1 + noted.3 - 12.0));
    // The card still ends above the bar of controls.
    let bar = shell.bounds("stream-bar");
    assert!(noted.1 + noted.3 < bar.1);

    // Closed, the card takes the note with it.
    shell.click("stream-diagnostics-close");
    assert!(!shell.exists("stream-diagnostics-note"));
}

#[test]
fn the_diagnostics_card_says_how_the_pictures_keep_time_with_the_sound() {
    // The stream of the fixture: its pictures come 3 ms after its sound.
    let mut shell = Harness::stream();
    assert_eq!(shell.text("stream-diagnostics-timing-sync"), "+3 ms");
    let row = shell.bounds("stream-diagnostics-timing-sync");
    let synced = shell.bounds("stream-diagnostics");
    assert!(inside(row, synced));

    // A stream whose pictures follow no sound keeps the row, with a dash:
    // the card does not change its size with what it knows.
    let mut state = fixtures::glass_stream(&Pictures::none());
    let card = state.diagnostics.stream.as_mut().expect("the card is open");
    let timing = card
        .groups
        .iter_mut()
        .find(|group| group.key == "timing")
        .expect("the timing of the stream");
    let sync = timing
        .rows
        .iter_mut()
        .find(|row| row.key == "sync")
        .expect("the row");
    parties_ui::model::UNKNOWN.clone_into(&mut sync.value);
    let mut plain = Harness::with(state);
    assert_eq!(plain.text("stream-diagnostics-timing-sync"), "\u{2014}");
    assert_eq!(plain.bounds("stream-diagnostics"), synced);
    // The card still ends above the bar of controls.
    let bar = shell.bounds("stream-bar");
    assert!(synced.1 + synced.3 < bar.1);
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
