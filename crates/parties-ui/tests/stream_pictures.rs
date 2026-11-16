//! Headless tests of the live picture of a stream: a surface the owner of
//! the state gives the view model is what the tile of the stream and the
//! stream view draw.
//!
//! No window opens and nothing is rendered: the tree is built and laid
//! out. What a surface holds is drawn by the toolkit's `Video` node.

mod common;

use common::Harness;
use lurq::images::StreamingImage;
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
