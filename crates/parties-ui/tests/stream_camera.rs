//! Headless tests of the camera on a watched screen: when the member whose
//! screen is on show has a camera on as well, the camera is a small picture
//! in a corner of the stream. It is dragged with the pointer, never leaves
//! the stream's area, goes to the nearest corner when it is let go, and a
//! button of the bar puts it away and brings it back.
//!
//! No window opens: the tree is built and laid out, and driven with the
//! pointer input a person gives it.

mod common;

use common::{Harness, close};
use lurq::app::events::MouseButton;
use lurq::images::StreamingImage;
use lurq::layout::quad::QuadContent;
use parties_ui::{
    Command,
    fixtures::{self, Pictures},
    model::{
        CameraInset, Corner, InsetFrame, InsetMargins, RoomStream, ShellState, StreamSource, UserId,
    },
    view_model::StreamSurface,
};

/// A box: x, y, width, height.
type Bounds = (f32, f32, f32, f32);

/// The room the picture keeps to the edges of the stream while it rests:
/// 12 px to the sides, and clear of who shares (a chip of 34 px, 12 px
/// from the top) and of the bar (46 px, 12 px from the bottom) by 8 px.
const MARGINS: InsetMargins = InsetMargins {
    left: 12.0,
    top: 54.0,
    right: 12.0,
    bottom: 66.0,
};

/// ivan's screen on show, with his camera in a corner of it.
fn watching() -> Harness {
    let mut shell = Harness::with(fixtures::glass_stream_camera(&Pictures::none()));
    // The picture is placed by the size of the stream's area, which the
    // first pass laid out.
    shell.pass();
    shell
}

fn inset(shell: &Harness) -> Option<CameraInset> {
    shell.model.snapshot().stream_view?.camera
}

/// The stream's area and the small picture in it, as the window laid them
/// out: what the arithmetic of the model is given.
fn frame(shell: &mut Harness) -> (Bounds, InsetFrame) {
    let area = shell.bounds("stream-view");
    let small = shell.bounds("stream-camera");
    (
        area,
        InsetFrame {
            area: (area.2, area.3),
            size: (small.2, small.3),
            margins: MARGINS,
        },
    )
}

/// Where the small picture is, counted from the corner of the area.
fn place(shell: &mut Harness) -> (f32, f32) {
    let area = shell.bounds("stream-view");
    let small = shell.bounds("stream-camera");
    (small.0 - area.0, small.1 - area.1)
}

fn near(found: (f32, f32), expected: (f32, f32)) -> bool {
    close(found.0, expected.0) && close(found.1, expected.1)
}

/// Whether `inner` lies inside `outer`.
fn inside(inner: Bounds, outer: Bounds) -> bool {
    inner.0 >= outer.0 - 0.01
        && inner.1 >= outer.1 - 0.01
        && inner.0 + inner.2 <= outer.0 + outer.2 + 0.01
        && inner.1 + inner.3 <= outer.1 + outer.3 + 0.01
}

fn apart(a: Bounds, b: Bounds) -> bool {
    a.0 + a.2 <= b.0 || b.0 + b.2 <= a.0 || a.1 + a.3 <= b.1 || b.1 + b.3 <= a.1
}

/// Takes hold of the small picture in its middle and moves the pointer by
/// `by` in `steps` moves, without letting go.
fn drag(shell: &mut Harness, by: (f32, f32), steps: u32) -> (f32, f32) {
    let small = shell.bounds("stream-camera");
    let from = (small.0 + small.2 / 2.0, small.1 + small.3 / 2.0);
    shell.tree.mouse_move(from.0, from.1);
    shell.tree.mouse_down(from.0, from.1, MouseButton::Left);
    let mut at = from;
    for step in 1..=steps {
        let part = step as f32 / steps as f32;
        at = (from.0 + by.0 * part, from.1 + by.1 * part);
        shell.tree.mouse_move(at.0, at.1);
        shell.pass();
    }
    at
}

fn let_go(shell: &mut Harness, at: (f32, f32)) {
    shell.tree.mouse_up(at.0, at.1, MouseButton::Left);
    shell.pass();
    // The picture rests where the new state has it.
    shell.pass();
}

#[test]
fn the_camera_of_who_shares_the_screen_is_a_small_picture_in_a_corner() {
    let mut shell = watching();
    assert_eq!(
        inset(&shell),
        Some(CameraInset {
            hidden: false,
            corner: Corner::BottomRight,
        })
    );
    let (area, frame) = frame(&mut shell);
    let small = shell.bounds("stream-camera");
    // About a fifth of the stream wide, 16 to 9 until a picture says
    // otherwise, and all of it inside the stream.
    let size = InsetFrame::size_in((area.2, area.3), None);
    assert!(near((small.2, small.3), size), "{small:?} for {size:?}");
    assert!(inside(small, area));
    // It rests in the bottom right corner, beside the edge, and clear of
    // what lies on the stream: the bar under it and the chip of who shares.
    assert!(shell.has_class("stream-camera", "bottom-right"));
    assert!(near(place(&mut shell), frame.rest(Corner::BottomRight)));
    assert!(close(small.0 + small.2, area.0 + area.2 - 12.0));
    let bar = shell.bounds("stream-bar");
    assert!(close(small.1 + small.3, bar.1 - 8.0));
    assert!(apart(small, bar));

    // The bar has its button, lit while the picture is on the stream.
    assert!(shell.has_class("stream-camera-toggle", "on"));
    let toggle = shell.bounds("stream-camera-toggle");
    assert!(inside(toggle, bar));

    // The layer of the picture takes no press of its own: what lies on the
    // stream under it still works.
    assert!(!shell.model.snapshot().stream_view.unwrap().diagnostics_open);
    shell.click("stream-diagnostics-toggle");
    assert!(shell.model.snapshot().stream_view.unwrap().diagnostics_open);
}

#[test]
fn the_small_picture_draws_the_camera_in_its_proportions() {
    let mut shell = watching();
    // Nothing of the camera has arrived: an empty frame, no picture.
    assert!(!shell.exists("stream-camera-live-4"));
    // The camera's first picture, 4 to 3.
    let luma = 192 * 144;
    let image = StreamingImage::new_nv12_manual_redraw(vec![128; luma + luma / 2], 192, 144);
    shell.model.set_stream_surfaces(vec![StreamSurface {
        owner: UserId(4),
        source: StreamSource::Camera,
        image: image.image_data(),
    }]);
    shell.pass();
    shell.pass();
    assert!(shell.exists("stream-camera-live-4"));
    let small = shell.bounds("stream-camera");
    assert!(close(small.3 / small.2, 0.75), "{small:?}");
    // The picture fills its frame, and the frame still rests in its corner.
    let (area, frame) = frame(&mut shell);
    assert!(inside(small, area));
    assert!(near(place(&mut shell), frame.rest(Corner::BottomRight)));
    let painted: Vec<Bounds> = shell
        .tree
        .painted_quads()
        .into_iter()
        .filter(|quad| matches!(quad.content, QuadContent::Video { .. }))
        .map(|quad| (quad.x, quad.y, quad.width, quad.height))
        .collect();
    assert_eq!(
        painted.len(),
        1,
        "the camera, and no screen yet: {painted:?}"
    );
    assert!(inside(painted[0], small));
}

/// The stream frame of the design with other streams in the room.
fn with_streams(change: impl FnOnce(&mut Vec<RoomStream>)) -> ShellState {
    let mut state = fixtures::glass_stream_camera(&Pictures::none());
    let room = state
        .voice_rooms
        .iter_mut()
        .find(|room| room.id == fixtures::ROOM_GENERAL)
        .expect("the room");
    change(&mut room.streams);
    state
}

#[test]
fn only_a_member_who_shares_a_screen_and_a_camera_has_one() {
    // A screen without a camera: no small picture, and no button for one.
    let mut shell = Harness::stream();
    shell.pass();
    assert_eq!(inset(&shell), None);
    assert!(!shell.exists("stream-camera"));
    assert!(!shell.exists("stream-camera-toggle"));

    // The fixture's core decides it the same way when a stream is opened:
    // ivan shares both, Sara a screen alone.
    let mut state = with_streams(|streams| {
        let mut screen = streams[0].clone();
        screen.owner = UserId(3);
        streams.push(screen);
    });
    state.stream_view = None;
    let mut shell = Harness::with(state);
    shell
        .model
        .dispatch(Command::WatchStream(UserId(3), StreamSource::Screen));
    shell.pass();
    shell.pass();
    assert_eq!(inset(&shell), None);
    assert!(!shell.exists("stream-camera"));
    shell
        .model
        .dispatch(Command::WatchStream(UserId(4), StreamSource::Screen));
    shell.pass();
    shell.pass();
    assert!(inset(&shell).is_some());
    assert!(shell.exists("stream-camera"));
    // The camera opened as the stream on show has no second picture.
    shell
        .model
        .dispatch(Command::WatchStream(UserId(4), StreamSource::Camera));
    shell.pass();
    shell.pass();
    assert_eq!(inset(&shell), None);
    assert!(!shell.exists("stream-camera"));
    assert!(!shell.exists("stream-camera-toggle"));
}

#[test]
fn a_drag_moves_the_picture_with_the_pointer() {
    let mut shell = watching();
    let (_, frame) = frame(&mut shell);
    let rest = frame.rest(Corner::BottomRight);
    assert!(!shell.has_class("stream-camera", "dragged"));

    // Up and to the left, a little at a time: the picture is under the
    // pointer all the way.
    let at = drag(&mut shell, (-120.0, -60.0), 6);
    assert!(shell.has_class("stream-camera", "dragged"));
    let found = place(&mut shell);
    assert!(
        near(found, (rest.0 - 120.0, rest.1 - 60.0)),
        "{found:?} from {rest:?}"
    );
    // Nothing is decided until it is let go: the state still has the
    // corner it came from.
    assert_eq!(
        inset(&shell).map(|inset| inset.corner),
        Some(Corner::BottomRight)
    );
    assert!(shell.model.camera_drag_signal().get_untracked().is_some());

    // Let go so near its corner, it goes back to it.
    let_go(&mut shell, at);
    assert!(!shell.has_class("stream-camera", "dragged"));
    assert_eq!(shell.model.camera_drag_signal().get_untracked(), None);
    assert_eq!(
        inset(&shell).map(|inset| inset.corner),
        Some(Corner::BottomRight)
    );
    assert!(near(place(&mut shell), rest));
}

#[test]
fn a_drag_never_takes_the_picture_out_of_the_streams_area() {
    let mut shell = watching();
    let (area, frame) = frame(&mut shell);
    // Far beyond every edge in turn: the picture stops at the edge.
    for (by, expected) in [
        ((-5000.0, -5000.0), (0.0, 0.0)),
        ((5000.0, -5000.0), (frame.area.0 - frame.size.0, 0.0)),
        (
            (5000.0, 5000.0),
            (frame.area.0 - frame.size.0, frame.area.1 - frame.size.1),
        ),
        ((-5000.0, 5000.0), (0.0, frame.area.1 - frame.size.1)),
    ] {
        let mut shell = watching();
        let at = drag(&mut shell, by, 10);
        let small = shell.bounds("stream-camera");
        assert!(inside(small, area), "{small:?} in {area:?} after {by:?}");
        let found = place(&mut shell);
        assert!(near(found, expected), "{found:?} after {by:?}");
        let_go(&mut shell, at);
        let small = shell.bounds("stream-camera");
        assert!(inside(small, area));
    }
    // Every step of a long drag is inside.
    let small = shell.bounds("stream-camera");
    let from = (small.0 + small.2 / 2.0, small.1 + small.3 / 2.0);
    shell.tree.mouse_move(from.0, from.1);
    shell.tree.mouse_down(from.0, from.1, MouseButton::Left);
    for step in 1..=40 {
        let at = (from.0 - 60.0 * step as f32, from.1 + 9.0 * step as f32);
        shell.tree.mouse_move(at.0, at.1);
        shell.pass();
        let small = shell.bounds("stream-camera");
        assert!(inside(small, area), "step {step}: {small:?}");
    }
}

#[test]
fn let_go_the_picture_goes_to_the_nearest_corner_and_rests_there() {
    let mut shell = watching();
    let (area, frame) = frame(&mut shell);
    let (wide, high) = (area.2, area.3);
    // From the bottom right: across the middle to the left, then up, then
    // to the right, and down again.
    for (by, corner) in [
        ((-wide * 0.6, 0.0), Corner::BottomLeft),
        ((0.0, -high * 0.6), Corner::TopLeft),
        ((wide * 0.6, 0.0), Corner::TopRight),
        ((0.0, high * 0.6), Corner::BottomRight),
        // Diagonally across the stream.
        ((-wide * 0.7, -high * 0.7), Corner::TopLeft),
    ] {
        let at = drag(&mut shell, by, 8);
        // Where it is let go, and what the model makes of that.
        let dropped = place(&mut shell);
        assert_eq!(frame.nearest(dropped), corner, "{dropped:?}");
        let_go(&mut shell, at);
        assert_eq!(inset(&shell).map(|inset| inset.corner), Some(corner));
        assert!(shell.has_class("stream-camera", corner.slug()));
        let rested = place(&mut shell);
        assert!(near(rested, frame.rest(corner)), "{corner:?}: {rested:?}");
        // In every corner it is clear of the bar and of who shares.
        let small = shell.bounds("stream-camera");
        assert!(inside(small, area));
        assert!(apart(small, shell.bounds("stream-bar")), "{corner:?}");
        assert!(
            apart(small, shell.bounds("stream-view-owner")),
            "{corner:?}"
        );
    }
}

#[test]
fn the_corner_is_remembered_for_the_next_stream() {
    let mut shell = watching();
    let (area, _) = frame(&mut shell);
    let at = drag(&mut shell, (-area.2 * 0.7, -area.3 * 0.7), 6);
    let_go(&mut shell, at);
    assert_eq!(
        inset(&shell).map(|inset| inset.corner),
        Some(Corner::TopLeft)
    );
    // Back to the tiles, and the stream opened again.
    shell.model.dispatch(Command::CloseStream);
    assert_eq!(shell.model.snapshot().stream_view, None);
    shell
        .model
        .dispatch(Command::WatchStream(UserId(4), StreamSource::Screen));
    shell.pass();
    shell.pass();
    assert_eq!(
        inset(&shell),
        Some(CameraInset {
            hidden: false,
            corner: Corner::TopLeft,
        })
    );
    assert!(shell.has_class("stream-camera", "top-left"));
}

#[test]
fn the_button_of_the_bar_puts_the_picture_away_and_brings_it_back() {
    let mut shell = watching();
    // Somewhere else than where it started, to see that it comes back
    // to where it was.
    shell
        .model
        .dispatch(Command::MoveStreamCamera(Corner::TopRight));
    shell.pass();
    let before = shell.bounds("stream-camera");

    shell.click("stream-camera-toggle");
    assert_eq!(
        inset(&shell),
        Some(CameraInset {
            hidden: true,
            corner: Corner::TopRight,
        })
    );
    assert!(!shell.exists("stream-camera"));
    assert!(!shell.exists("stream-camera-layer"));
    // The button stays, unlit: it is the way back.
    assert!(!shell.has_class("stream-camera-toggle", "on"));

    shell.click("stream-camera-toggle");
    shell.pass();
    assert_eq!(inset(&shell).map(|inset| inset.hidden), Some(false));
    assert!(shell.has_class("stream-camera-toggle", "on"));
    assert_eq!(shell.bounds("stream-camera"), before);
}

#[test]
fn the_picture_leaves_when_the_camera_ends() {
    let mut shell = watching();
    assert!(shell.exists("stream-camera"));
    // In the middle of a drag, the camera ends: the owner of the state
    // says that the stream has no camera any more.
    drag(&mut shell, (-80.0, -40.0), 4);
    assert!(shell.model.camera_drag_signal().get_untracked().is_some());
    let mut state = with_streams(|streams| {
        streams.retain(|stream| stream.source != StreamSource::Camera);
    });
    state.stream_view.as_mut().expect("the stream").camera = None;
    shell.model.apply(state);
    shell.pass();
    assert!(!shell.exists("stream-camera"));
    assert!(!shell.exists("stream-camera-toggle"));
    // The screen is still on show, and the drag is forgotten with the
    // picture it held.
    assert!(shell.exists("stream-bar"));
    assert_eq!(shell.model.camera_drag_signal().get_untracked(), None);
}

#[test]
fn the_picture_is_on_the_stream_on_the_whole_screen_too() {
    let mut shell = watching();
    shell.click("stream-fullscreen");
    shell.pass();
    shell.pass();
    assert!(shell.model.stream_fullscreen());
    let area = shell.bounds("stream-view");
    assert_eq!(
        area,
        (0.0, 0.0, common::WIDTH as f32, common::HEIGHT as f32)
    );
    let small = shell.bounds("stream-camera");
    assert!(inside(small, area));
    assert!(close(small.0 + small.2, area.2 - 12.0));
    assert!(apart(small, shell.bounds("stream-bar")));
}
