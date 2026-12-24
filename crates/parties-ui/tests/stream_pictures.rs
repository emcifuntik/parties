//! Headless tests of the live picture of a stream: a surface the owner of
//! the state gives the view model is what the tile of the stream and the
//! stream view draw.
//!
//! No window opens and nothing is rendered: the tree is built and laid
//! out. What a surface holds is drawn by the toolkit's `Video` node.

mod common;

use std::time::{Duration, Instant};

use common::Harness;
use lurq::images::StreamingImage;
use lurq::layout::quad::QuadContent;
use parties_ui::Command;
use parties_ui::fixtures::{self, Pictures};
use parties_ui::model::{StreamSource, UserId};
use parties_ui::view_model::StreamSurface;

/// A grey NV12 picture of `width` by `height`, as a surface holds it.
fn picture(width: u32, height: u32) -> StreamingImage {
    let luma = width as usize * height as usize;
    StreamingImage::new_nv12(vec![128; luma + luma / 2], width, height)
}

fn surface(owner: u64, source: StreamSource, image: &StreamingImage) -> StreamSurface {
    StreamSurface {
        owner: UserId(owner),
        source,
        image: image.image_data(),
    }
}

/// A box: x, y, width, height.
type Bounds = (f32, f32, f32, f32);

/// Where the live pictures are painted, in the order they are painted:
/// the box of each, and whether all of the picture is shown in it. The
/// node of a picture is as large as the place it has; the toolkit paints
/// the picture inside that, and what it paints is what a person sees.
fn painted(shell: &Harness) -> Vec<(Bounds, bool)> {
    shell
        .tree
        .painted_quads()
        .into_iter()
        .filter_map(|quad| match quad.content {
            QuadContent::Video { uv_min, uv_max, .. } => Some((
                (quad.x, quad.y, quad.width, quad.height),
                uv_min == [0.0, 0.0] && uv_max == [1.0, 1.0],
            )),
            _ => None,
        })
        .collect()
}

/// The one live picture on show.
fn the_painted(shell: &Harness) -> (Bounds, bool) {
    let painted = painted(shell);
    assert_eq!(painted.len(), 1, "one live picture: {painted:?}");
    painted[0]
}

/// Two lengths that are the same to a tenth of a pixel: the layout divides
/// the panel by three.
fn same(a: f32, b: f32) -> bool {
    (a - b).abs() < 0.1
}

/// The rule of every place a stream is drawn in: the whole picture, as
/// large as fits `frame`, in its middle. Said here a second time, apart
/// from the window, to hold the window to it.
fn fitted((width, height): (u32, u32), frame: Bounds) -> Bounds {
    let (width, height) = (width as f32, height as f32);
    let scale = (frame.2 / width).min(frame.3 / height);
    let (width, height) = (width * scale, height * scale);
    (
        frame.0 + (frame.2 - width) / 2.0,
        frame.1 + (frame.3 - height) / 2.0,
        width,
        height,
    )
}

/// Asserts that the one live picture, of `size`, is painted whole inside
/// `frame`, in its proportions, as large as fits, in the middle.
fn assert_fitted(shell: &Harness, size: (u32, u32), frame: Bounds, what: &str) {
    let (shown, whole) = the_painted(shell);
    assert!(whole, "{what}: nothing of the picture is cut off");
    // Inside the frame.
    assert!(
        shown.0 >= frame.0 - 0.1 && shown.0 + shown.2 <= frame.0 + frame.2 + 0.1,
        "{what}: {shown:?} in {frame:?}"
    );
    assert!(
        shown.1 >= frame.1 - 0.1 && shown.1 + shown.3 <= frame.1 + frame.3 + 0.1,
        "{what}: {shown:?} in {frame:?}"
    );
    // In the proportions of the picture.
    let (wanted, drawn) = (size.0 as f32 / size.1 as f32, shown.2 / shown.3);
    assert!(
        (drawn / wanted - 1.0).abs() < 0.001,
        "{what}: {drawn} for a picture of {wanted}"
    );
    // As large as fits, in the middle.
    let rule = fitted(size, frame);
    assert!(
        same(shown.0, rule.0) && same(shown.1, rule.1),
        "{what}: {shown:?}, the rule gives {rule:?}"
    );
    assert!(
        same(shown.2, rule.2) && same(shown.3, rule.3),
        "{what}: {shown:?}, the rule gives {rule:?}"
    );
}

#[test]
fn a_tile_shows_the_whole_picture_of_a_stream_whatever_its_shape() {
    // ivan (4) shares a window into the room: 420 by 220, the window of
    // the run that showed its tile cropped. A narrow, high window of the
    // client makes the tile taller than wide.
    let mut shell = Harness::room();
    shell.tree.resize(1100, 1300);
    shell.pass();
    let frame = shell.bounds("stage-stream-4-picture");
    assert!(frame.3 > frame.2 * 1.5, "a tall tile: {frame:?}");

    let image = picture(420, 220);
    shell
        .model
        .set_stream_surfaces(vec![surface(4, StreamSource::Screen, &image)]);
    shell.pass();
    assert_fitted(&shell, (420, 220), frame, "a wide window in a tall tile");
    // As wide as the tile, and far from as high: the fill of the tile
    // shows above and below it.
    let (shown, _) = the_painted(&shell);
    assert!(same(shown.2, frame.2) && shown.3 < frame.3 / 2.0);
    assert!(shown.1 > frame.1 + 100.0);
    // The tile itself stands where it stood.
    assert_eq!(shell.bounds("stage-stream-4-picture"), frame);

    // Every other shape, in the tile of the design's frame, which is
    // wider than high.
    shell.tree.resize(common::WIDTH, common::HEIGHT);
    shell.pass();
    let frame = shell.bounds("stage-stream-4-picture");
    assert!(frame.2 > frame.3, "a wide tile: {frame:?}");
    for size in [(420, 220), (640, 120), (1280, 720), (640, 480), (200, 600)] {
        let image = picture(size.0, size.1);
        shell
            .model
            .set_stream_surfaces(vec![surface(4, StreamSource::Screen, &image)]);
        shell.pass();
        assert_fitted(&shell, size, frame, &format!("{size:?}"));
    }
    // A picture higher than wide stands in the middle of the tile, as high
    // as it, with the fill of the tile at its sides.
    let (shown, _) = the_painted(&shell);
    assert!(same(shown.3, frame.3) && shown.0 > frame.0 + 100.0);
}

#[test]
fn a_picture_in_the_proportions_of_its_tile_fills_it() {
    // The grid of streams: tiles in the shape of a picture. In a window of
    // 1434 by 900 the picture of a tile is 407 by 229, which is 16:9 to
    // less than a tenth of a pixel.
    let mut shell = Harness::with(fixtures::glass_streams(&Pictures::none()));
    shell.tree.resize(1434, common::HEIGHT);
    shell.pass();
    // The user's own camera (1), and the screen somebody else shares (3).
    for (owner, source, id) in [
        (1, StreamSource::Camera, "stage-stream-1-picture"),
        (3, StreamSource::Screen, "stage-stream-3-picture"),
    ] {
        let frame = shell.bounds(id);
        assert_eq!((frame.2, frame.3), (407.0, 229.0), "{id}");
        let image = picture(1280, 720);
        shell
            .model
            .set_stream_surfaces(vec![surface(owner, source, &image)]);
        shell.pass();
        assert_fitted(&shell, (1280, 720), frame, id);
        let (shown, _) = the_painted(&shell);
        assert!(
            same(shown.0, frame.0) && same(shown.1, frame.1),
            "{id}: {shown:?} fills {frame:?}"
        );
        assert!(
            same(shown.2, frame.2) && same(shown.3, frame.3),
            "{id}: {shown:?} fills {frame:?}"
        );
    }

    // A picture in exactly the proportions of the tile, in the window of
    // the design: 410 by 229, filled to the last pixel.
    shell.tree.resize(common::WIDTH, common::HEIGHT);
    shell.pass();
    let frame = shell.bounds("stage-stream-1-picture");
    assert_eq!((frame.2, frame.3), (410.0, 229.0));
    let image = picture(820, 458);
    shell
        .model
        .set_stream_surfaces(vec![surface(1, StreamSource::Camera, &image)]);
    shell.pass();
    assert_eq!(the_painted(&shell), (frame, true));
}

#[test]
fn the_stream_view_sizes_the_picture_by_the_rule_of_the_tiles() {
    // The stream frame of the design: ivan's screen on show.
    let mut shell = Harness::stream();
    let frame = shell.bounds("stream-view");
    for size in [(420, 220), (200, 600), (1280, 720)] {
        let image = picture(size.0, size.1);
        shell
            .model
            .set_stream_surfaces(vec![surface(4, StreamSource::Screen, &image)]);
        shell.pass();
        assert_fitted(&shell, size, frame, &format!("{size:?} in the stream view"));
    }
}

#[test]
fn a_surface_is_the_picture_of_its_tile_and_of_the_stream_view() {
    // ivan (4) shares a screen into the room of the fixture.
    let mut shell = Harness::room();
    assert!(!shell.exists("stream-live-4-screen"));
    assert!(!shell.exists("stream-still-4-screen"), "no picture yet");

    let image = picture(320, 180);
    shell
        .model
        .set_stream_surfaces(vec![surface(4, StreamSource::Screen, &image)]);
    shell.pass();
    // The tile draws it over its whole picture box.
    let tile = shell.bounds("stage-stream-4");
    let live = shell.bounds("stream-live-4-screen");
    assert!(live.2 > 100.0 && live.3 > 100.0, "{live:?}");
    assert!(common::close(live.0, tile.0) && common::close(live.2, tile.2));
    assert!(live.1 >= tile.1 && live.1 + live.3 <= tile.1 + tile.3);

    // New pixels of the same surface are not a change of the view model:
    // the same node shows them.
    let luma = 320 * 180;
    image.set_nv12(vec![16; luma + luma / 2]);
    assert_eq!(image.version(), 1);
    assert_eq!(shell.model.stream_surfaces().len(), 1);
    shell.pass();
    assert_eq!(shell.bounds("stream-live-4-screen"), live);

    // Watched, the stream fills the panel, with the same surface.
    shell.click("stage-stream-4-watch");
    assert!(shell.model.snapshot().stream_view.is_some());
    let view = shell.bounds("stream-view");
    let live = shell.bounds("stream-live-4-screen");
    assert!(common::close(live.0, view.0) && common::close(live.1, view.1));
    assert!(common::close(live.2, view.2) && common::close(live.3, view.3));
    // What lies on the picture still does.
    assert!(shell.exists("stream-bar"));

    // A surface of another size is another picture: the view is drawn
    // again with it.
    let larger = picture(640, 360);
    shell
        .model
        .set_stream_surfaces(vec![surface(4, StreamSource::Screen, &larger)]);
    shell.pass();
    assert!(shell.exists("stream-live-4-screen"));

    // Without its surface the stream has no picture again.
    shell.model.set_stream_surfaces(Vec::new());
    shell.pass();
    assert!(!shell.exists("stream-live-4-screen"));
    assert!(shell.exists("stream-view"), "the stream is still on show");
}

#[test]
fn a_picture_that_is_announced_asks_for_no_pass_of_the_main_window() {
    // The toolkit draws the main window for a new picture by itself: the
    // announcement is for the window of a popped-out stream alone.
    for mut shell in [Harness::stream(), Harness::room()] {
        let image = picture(320, 180);
        shell
            .model
            .set_stream_surfaces(vec![surface(4, StreamSource::Screen, &image)]);
        // The second pass is the one the toolkit asks for after it
        // rendered a component in the first.
        shell.pass();
        shell.pass();
        the_painted(&shell);
        // The view of a window that has just opened fades in for 140 ms of
        // the wall clock, which a fast machine is here before: from now on
        // the time stands still, where the fade is over. Whatever began to
        // move after this would not come to an end.
        let later = Instant::now() + Duration::from_secs(1);
        shell.tree.set_animation_clock(Some(later));
        shell.pass();
        assert!(
            !shell.tree.needs_redraw() && !shell.tree.has_active_timeline(),
            "at rest"
        );
        image.set_nv12(vec![16; 320 * 180 * 3 / 2]);
        shell.model.announce_pictures(1);
        assert!(!shell.tree.needs_redraw() && !shell.tree.has_active_timeline());
    }
}

#[test]
fn a_surface_belongs_to_one_stream_of_one_member() {
    // Two screens and two cameras, the user's own camera (1) among them.
    let mut shell = Harness::with(fixtures::glass_streams(&Pictures::none()));
    let image = picture(192, 144);
    shell.model.set_stream_surfaces(vec![
        surface(1, StreamSource::Camera, &image),
        // A surface of a stream nobody shares is drawn nowhere.
        surface(4, StreamSource::Camera, &image),
        surface(99, StreamSource::Screen, &image),
    ]);
    shell.pass();
    assert!(shell.exists("stream-live-1-camera"));
    for other in [
        "stream-live-4-screen",
        "stream-live-4-camera",
        "stream-live-3-screen",
        "stream-live-2-camera",
        "stream-live-99-screen",
    ] {
        assert!(!shell.exists(other), "{other}");
    }
    // The own camera is shown and not opened; a click changes nothing.
    shell
        .model
        .dispatch(Command::WatchStream(UserId(3), StreamSource::Screen));
    shell.pass();
    assert!(
        !shell.exists("stream-live-1-camera"),
        "the stream view of another stream"
    );
}

/// What a stream says while no decoder can be made for it.
const PROBLEM: &str = "This device cannot decode H.265 right now. The stream will switch.";

#[test]
fn a_stream_that_cannot_be_decoded_says_so_where_its_picture_would_be() {
    // The stream frame of the design: ivan's screen on show, with a
    // surface that holds the last picture from before the decoder was lost.
    let mut shell = Harness::stream();
    let image = picture(320, 180);
    shell
        .model
        .set_stream_surfaces(vec![surface(4, StreamSource::Screen, &image)]);
    shell.pass();
    assert!(shell.exists("stream-live-4-screen"));
    assert!(!shell.exists("stream-problem"));
    let view = shell.bounds("stream-view");
    let bar = shell.bounds("stream-bar");

    let mut state = shell.model.snapshot();
    state
        .stream_view
        .as_mut()
        .expect("the stream is on show")
        .problem = PROBLEM.to_owned();
    shell.model.apply(state.clone());
    shell.pass();
    // One line in the middle of the stream, and no picture under it: the
    // last one is not shown as if it were live.
    assert_eq!(shell.text("stream-problem"), PROBLEM);
    assert!(!shell.exists("stream-live-4-screen"));
    let line = shell.bounds("stream-problem");
    assert!(
        common::close(line.0 + line.2 / 2.0, view.0 + view.2 / 2.0),
        "in the middle: {line:?} in {view:?}"
    );
    assert!(common::close(line.1 + line.3 / 2.0, view.1 + view.3 / 2.0));
    assert!(line.3 < 24.0, "one line: {} px high", line.3);
    // The stream and what lies on it stand where they stood.
    assert_eq!(shell.bounds("stream-view"), view);
    assert_eq!(shell.bounds("stream-bar"), bar);
    assert!(line.1 + line.3 < bar.1);

    // A narrow window wraps the line inside the stream.
    shell.tree.resize(
        parties_ui::theme::metrics::WINDOW_MIN_WIDTH,
        parties_ui::theme::metrics::WINDOW_MIN_HEIGHT,
    );
    shell.pass();
    let (view, line) = (shell.bounds("stream-view"), shell.bounds("stream-problem"));
    assert!(line.0 >= view.0 + 24.0 && line.0 + line.2 <= view.0 + view.2 - 24.0);
    assert!(line.1 >= view.1 && line.1 + line.3 <= view.1 + view.3);

    // Pictures arrive again: the line is gone and the picture is back.
    state.stream_view.as_mut().expect("on show").problem.clear();
    shell.model.apply(state);
    shell.pass();
    assert!(!shell.exists("stream-problem"));
    assert!(shell.exists("stream-live-4-screen"));
}
