//! Headless tests of a stream in a window of its own: what the main window
//! shows in its place, what the other window draws, and how the two follow
//! one state.
//!
//! No window opens. The second window is a second tree on the same view
//! model, as the shell mounts it; that it stays above the other windows
//! and keeps its proportions while an edge is dragged is the platform's,
//! and what the platform is told is checked here.

mod common;

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use common::{Harness, close};
use lurq::app::{App, Tree, events::MouseButton};
use lurq::images::StreamingImage;
use lurq::layout::quad::QuadContent;
use parties_ui::{
    Command, PopOut, ShellModel,
    components::pop_out::{PopOutProps, TITLE},
    fixtures::{self, Pictures},
    model::{PopOutPlace, Proportions, ShellState, StreamSource, UserId},
    theme,
    view_model::StreamSurface,
};

/// The size the second window has in these tests, in pixels.
const SIZE: (u32, u32) = (480, 270);

/// The window of a popped-out stream, without a window: its tree.
struct Window {
    app: App,
    tree: Tree,
}

impl Window {
    /// A second window on `model`, as the shell mounts it.
    fn on(model: &ShellModel) -> Self {
        Self::with(PopOutProps::plain(model.clone()))
    }

    fn with(props: PopOutProps) -> Self {
        let mut app = App::new();
        theme::install(&mut app);
        let mut tree = Tree::new();
        // As the window gives it to the views; and as still as a window
        // can be, so that what a pass lays out is where it stays.
        theme::motion::install(&mut tree);
        app.theme().set_reduced_motion(Some(true));
        tree.resize(SIZE.0, SIZE.1);
        tree.mount_root::<PopOut>(&mut app, props);
        let mut window = Self { app, tree };
        window.pass();
        window
    }

    fn pass(&mut self) {
        self.tree.pass_headless(&mut self.app);
    }

    fn exists(&mut self, id: &str) -> bool {
        self.tree.get_element_by_id(id).is_some()
    }

    /// Whether the window has asked the toolkit to close it: it does so
    /// in the one place that draws it empty and marked as closed. The
    /// request itself goes to a window these tests do not have.
    fn closed(&mut self) -> bool {
        self.tree
            .get_element_by_id("pop-out")
            .is_some_and(|root| root.has_class("closed"))
            && !self.exists("pop-out-picture")
            && !self.exists("pop-out-controls")
    }

    fn bounds(&mut self, id: &str) -> (f32, f32, f32, f32) {
        let bounds = self
            .tree
            .get_element_by_id_mut(id)
            .unwrap_or_else(|| panic!("no element with id {id}"))
            .bounds()
            .unwrap_or_else(|| panic!("element {id} is not laid out"));
        (bounds.x, bounds.y, bounds.width, bounds.height)
    }

    /// The pointer comes over the window.
    fn hover(&mut self) {
        self.tree.mouse_move(200.0, 150.0);
        self.pass();
    }

    fn click(&mut self, id: &str) {
        let (x, y, width, height) = self.bounds(id);
        let (x, y) = (x + width / 2.0, y + height / 2.0);
        self.tree.mouse_move(x, y);
        self.tree.mouse_down(x, y, MouseButton::Left);
        self.tree.mouse_up(x, y, MouseButton::Left);
        self.pass();
    }

    /// How many live pictures the window paints.
    fn pictures(&self) -> usize {
        pictures(&self.tree)
    }
}

fn pictures(tree: &Tree) -> usize {
    tree.painted_quads()
        .into_iter()
        .filter(|quad| matches!(quad.content, QuadContent::Video { .. }))
        .count()
}

fn popped_out(shell: &Harness) -> bool {
    shell
        .model
        .snapshot()
        .stream_view
        .is_some_and(|view| view.popped_out)
}

/// A live picture of `width` by `height` for the stream `source` of ivan.
fn surface(source: StreamSource, width: u32, height: u32) -> StreamSurface {
    let luma = width as usize * height as usize;
    StreamSurface {
        owner: UserId(4),
        source,
        image: StreamingImage::new_nv12_manual_redraw(vec![128; luma + luma / 2], width, height)
            .image_data(),
    }
}

#[test]
fn the_button_of_the_bar_moves_the_stream_to_a_window_of_its_own() {
    let mut shell = Harness::stream();
    shell
        .model
        .set_stream_surfaces(vec![surface(StreamSource::Screen, 320, 180)]);
    shell.pass();
    assert!(!popped_out(&shell) && !shell.model.stream_popped_out());
    assert_eq!(pictures(&shell.tree), 1, "the stream, in the main window");

    shell.click("stream-pop-out");
    assert!(popped_out(&shell) && shell.model.stream_popped_out());
    // The stream is still the one on show: it is watched once, and the
    // main window says where it is instead of drawing it a second time.
    let view = shell.model.snapshot().stream_view.expect("still on show");
    assert_eq!((view.owner, view.source), (UserId(4), StreamSource::Screen));
    assert_eq!(
        shell.text("stream-popped-out-line"),
        "This stream is in its own window"
    );
    assert_eq!(pictures(&shell.tree), 0, "no picture in the main window");
    assert!(!shell.exists("stream-live-4-screen"));
    // Nothing that lies on the picture is left: no bar, no card, nobody's
    // chip. The people of the room stay under it.
    for id in ["stream-bar", "stream-diagnostics", "stream-view-owner"] {
        assert!(!shell.exists(id), "{id}");
    }
    assert!(shell.exists("strip-person-1"));
    // The place of the stream keeps its size, with the way back in it.
    let area = shell.bounds("stream-view");
    let back = shell.bounds("stream-return");
    assert!(back.0 > area.0 && back.0 + back.2 < area.0 + area.2);
    assert!(back.1 > area.1 && back.1 + back.3 < area.1 + area.3);

    // The other window draws it, alone.
    let mut window = Window::on(&shell.model);
    assert!(window.exists("stream-live-4-screen"));
    assert_eq!(window.pictures(), 1);
    assert_eq!(
        window.bounds("pop-out"),
        (0.0, 0.0, SIZE.0 as f32, SIZE.1 as f32)
    );

    // The way back.
    shell.click("stream-return");
    assert!(!popped_out(&shell));
    assert!(shell.exists("stream-bar") && shell.exists("stream-live-4-screen"));
    assert_eq!(pictures(&shell.tree), 1);
    // Its window has nothing left to draw: it closes.
    window.pass();
    assert_eq!(window.pictures(), 0);
    assert!(window.closed());
}

#[test]
fn a_stream_cannot_be_popped_out_and_on_the_whole_screen_at_once() {
    let mut shell = Harness::stream();
    shell.click("stream-fullscreen");
    assert!(shell.model.stream_fullscreen());
    // The bar of a stream on the whole screen has no such button.
    assert!(!shell.exists("stream-pop-out"));
    // The command takes the stream out of the whole screen.
    shell.model.dispatch(Command::PopOutStream);
    shell.pass();
    assert!(popped_out(&shell) && !shell.model.stream_fullscreen());
    assert!(shell.exists("title-bar"));
    // Nothing is popped out when nothing is on show.
    let room = Harness::room();
    room.model.dispatch(Command::PopOutStream);
    assert_eq!(room.model.snapshot().stream_view, None);
    assert!(!room.model.stream_popped_out());
}

#[test]
fn the_window_shows_the_stream_alone_and_two_controls_while_the_pointer_is_over_it() {
    let shell = Harness::with(fixtures::glass_pop_out(&Pictures::none()));
    shell
        .model
        .set_stream_surfaces(vec![surface(StreamSource::Screen, 320, 180)]);
    let mut window = Window::on(&shell.model);
    // The picture fills the window. Nothing of the room is around it, and
    // no control until the pointer comes.
    assert_eq!(
        window.bounds("pop-out-picture"),
        (0.0, 0.0, SIZE.0 as f32, SIZE.1 as f32)
    );
    for id in [
        "pop-out-controls",
        "stream-bar",
        "stream-view-owner",
        "stream-camera",
        "strip-person-1",
        "title-bar",
    ] {
        assert!(!window.exists(id), "{id}");
    }

    window.hover();
    let controls = window.bounds("pop-out-controls");
    let (back, close_it) = (
        window.bounds("pop-out-return"),
        window.bounds("pop-out-close"),
    );
    // At the top right, inside the window, the way back before the close.
    assert!(close(controls.0 + controls.2, SIZE.0 as f32 - 10.0));
    assert!(close(controls.1, 10.0));
    assert!(back.0 < close_it.0 && close(back.1, close_it.1));
    assert_eq!((back.2, back.3), (30.0, 30.0));

    // They stay while the pointer rests over the window, leave when it
    // leaves, and are back when it comes back.
    window
        .tree
        .tick_timers_at(Instant::now() + Duration::from_secs(60));
    window.pass();
    assert!(window.exists("pop-out-controls"));
    window.tree.mouse_leave_window();
    window.pass();
    assert!(!window.exists("pop-out-controls"));
    window.tree.mouse_move(210.0, 140.0);
    window.pass();
    assert!(window.exists("pop-out-controls"));
}

#[test]
fn the_control_of_the_window_puts_the_stream_back_into_the_main_window() {
    let mut shell = Harness::with(fixtures::glass_pop_out(&Pictures::none()));
    shell
        .model
        .set_stream_surfaces(vec![surface(StreamSource::Screen, 320, 180)]);
    shell.pass();
    let mut window = Window::on(&shell.model);
    assert!(shell.exists("stream-popped-out-line"));
    assert_eq!((pictures(&shell.tree), window.pictures()), (0, 1));

    window.hover();
    window.click("pop-out-return");
    shell.pass();
    assert!(!popped_out(&shell));
    // The stream is where it was, still watched, and drawn once again.
    assert!(shell.model.snapshot().stream_view.is_some());
    assert!(!shell.exists("stream-popped-out-line"));
    assert!(shell.exists("stream-bar"));
    assert_eq!((pictures(&shell.tree), window.pictures()), (1, 0));
    assert!(window.closed());
}

#[test]
fn the_close_control_stops_watching_the_stream() {
    let mut shell = Harness::with(fixtures::glass_pop_out(&Pictures::none()));
    let mut window = Window::on(&shell.model);
    window.hover();
    window.click("pop-out-close");
    shell.pass();
    assert_eq!(shell.model.snapshot().stream_view, None);
    assert!(!shell.model.stream_popped_out());
    // The room shows its tiles again; the window draws nothing.
    assert!(!shell.exists("stream-view"));
    assert!(shell.exists("stage-stream-4"));
    assert!(window.closed());
}

#[test]
fn a_stream_that_ends_while_it_is_popped_out_takes_its_window_with_it() {
    let mut shell = Harness::with(fixtures::glass_pop_out(&Pictures::none()));
    shell
        .model
        .set_stream_surfaces(vec![surface(StreamSource::Screen, 320, 180)]);
    let mut window = Window::on(&shell.model);
    assert_eq!(window.pictures(), 1);
    assert!(!window.closed());

    // ivan stops sharing: the owner of the state says that nothing is on
    // show any more, and that the room has no such stream.
    let mut ended = fixtures::glass_room(&Pictures::none());
    for room in &mut ended.voice_rooms {
        room.streams.clear();
    }
    shell.model.apply(ended);
    shell.model.set_stream_surfaces(Vec::new());
    shell.pass();
    window.pass();
    assert!(!shell.model.stream_popped_out());
    assert_eq!(window.pictures(), 0);
    assert!(window.closed(), "the window closes with its stream");
    // The main window is on the room, without a stream and without the
    // line that said where one was.
    assert!(!shell.exists("stream-popped-out-line") && !shell.exists("stream-view"));

    // The same when the room is left with the stream in its window.
    let mut shell = Harness::with(fixtures::glass_pop_out(&Pictures::none()));
    let mut window = Window::on(&shell.model);
    assert!(window.exists("pop-out"));
    shell.model.dispatch(Command::LeaveRoom);
    shell.pass();
    window.pass();
    assert_eq!(shell.model.snapshot().stream_view, None);
    assert!(window.closed());
}

/// The stream frame with ivan's camera next to his screen, popped out.
fn popped_out_with_a_camera() -> ShellState {
    let mut state = fixtures::glass_stream_camera(&Pictures::none());
    state.stream_view.as_mut().expect("the stream").popped_out = true;
    state
}

#[test]
fn the_window_shows_the_screen_without_the_camera_and_the_camera_alone() {
    // The screen of a member who has a camera on: the window has the
    // screen, and no small picture; nor has the main window, which draws
    // nothing of the stream.
    let mut shell = Harness::with(popped_out_with_a_camera());
    shell.model.set_stream_surfaces(vec![
        surface(StreamSource::Screen, 320, 180),
        surface(StreamSource::Camera, 192, 144),
    ]);
    shell.pass();
    shell.pass();
    let mut window = Window::on(&shell.model);
    window.pass();
    assert!(window.exists("stream-live-4-screen"));
    assert!(!window.exists("stream-camera") && !window.exists("stream-live-4-camera"));
    assert_eq!(window.pictures(), 1);
    assert!(!shell.exists("stream-camera") && !shell.exists("stream-camera-toggle"));
    assert_eq!(pictures(&shell.tree), 0);

    // Back in the main window, the camera is in its corner again.
    shell.model.dispatch(Command::ReturnStream);
    shell.pass();
    shell.pass();
    assert!(shell.exists("stream-camera"));

    // The camera opened as the stream on show goes to the window alone.
    shell
        .model
        .dispatch(Command::WatchStream(UserId(4), StreamSource::Camera));
    shell.model.dispatch(Command::PopOutStream);
    shell.pass();
    let mut window = Window::on(&shell.model);
    assert!(window.exists("stream-live-4-camera"));
    assert!(!window.exists("stream-live-4-screen"));
    assert_eq!(window.pictures(), 1);
}

#[test]
fn another_stream_opened_from_the_room_takes_the_window_over() {
    // Sara shares a screen too.
    let mut state = fixtures::glass_pop_out(&Pictures::none());
    let room = &mut state.voice_rooms[0];
    let mut second = room.streams[0].clone();
    second.owner = UserId(3);
    room.streams.push(second);
    let mut shell = Harness::with(state);
    let mut window = Window::on(&shell.model);

    shell
        .model
        .dispatch(Command::WatchStream(UserId(3), StreamSource::Screen));
    shell.pass();
    window.pass();
    let view = shell.model.snapshot().stream_view.expect("on show");
    assert_eq!(view.owner, UserId(3));
    // It comes on show as the one before was: in the window of its own.
    assert!(view.popped_out);
    assert!(shell.exists("stream-popped-out-line"));
}

#[test]
fn the_window_can_be_moved_by_its_picture_and_resized_by_every_edge() {
    let shell = Harness::with(fixtures::glass_pop_out(&Pictures::none()));
    let mut window = Window::on(&shell.model);
    let (wide, high) = (SIZE.0 as f32, SIZE.1 as f32);
    // A zone along each edge and a square in each corner, which together
    // run round the whole window.
    for (id, expected) in [
        ("pop-out-edge-left", (0.0, 12.0, 6.0, high - 24.0)),
        ("pop-out-edge-right", (wide - 6.0, 12.0, 6.0, high - 24.0)),
        ("pop-out-edge-top", (12.0, 0.0, wide - 24.0, 6.0)),
        ("pop-out-edge-bottom", (12.0, high - 6.0, wide - 24.0, 6.0)),
        ("pop-out-edge-topleft", (0.0, 0.0, 12.0, 12.0)),
        ("pop-out-edge-topright", (wide - 12.0, 0.0, 12.0, 12.0)),
        ("pop-out-edge-bottomleft", (0.0, high - 12.0, 12.0, 12.0)),
        (
            "pop-out-edge-bottomright",
            (wide - 12.0, high - 12.0, 12.0, 12.0),
        ),
    ] {
        assert_eq!(window.bounds(id), expected, "{id}");
    }
    // They follow the window.
    window.tree.resize(640, 360);
    window.pass();
    assert_eq!(
        window.bounds("pop-out-edge-bottomright"),
        (628.0, 348.0, 12.0, 12.0)
    );
    // A press on a control is not a press on the picture: it does not
    // start to move the window, and it does what the control is for.
    window.hover();
    window.click("pop-out-return");
    assert!(
        !shell
            .model
            .snapshot()
            .stream_view
            .is_some_and(|view| view.popped_out)
    );
}

#[test]
fn the_platform_is_told_the_proportions_of_the_picture_until_it_has_the_window() {
    let shell = Harness::with(fixtures::glass_pop_out(&Pictures::none()));
    // The platform finds the window at its third try.
    let told: Arc<Mutex<Vec<Proportions>>> = Arc::default();
    let settle: window_settle::Settle = {
        let told = Arc::clone(&told);
        Arc::new(move |proportions| {
            let mut told = told.lock().expect("a list");
            told.push(proportions);
            told.len() >= 3
        })
    };
    let mut window = Window::with(PopOutProps {
        settle: Some(settle),
        ..PopOutProps::plain(shell.model.clone())
    });
    let told = move || told.lock().expect("a list").clone();
    let step = |window: &mut Window, after: Duration| {
        window.tree.tick_timers_at(Instant::now() + after);
        window.pass();
    };
    // Nothing before the window had the time to open.
    assert!(told().is_empty());
    for tick in 1..=6_u32 {
        step(&mut window, Duration::from_millis(60) * tick);
    }
    // Asked until it said that it has the window, and not again: 16 to 9
    // while no picture has arrived.
    assert_eq!(told(), [Proportions::default(); 3]);

    // The first picture has another shape: the platform is told, once it
    // has the window at the first asking.
    shell
        .model
        .set_stream_surfaces(vec![surface(StreamSource::Screen, 640, 480)]);
    window.pass();
    for tick in 7..=10_u32 {
        step(&mut window, Duration::from_millis(60) * tick);
    }
    let all = told();
    assert_eq!(all.len(), 4, "{all:?}");
    assert_eq!(all[3], Proportions::of(640, 480));

    // A platform that never finds the window is not asked for ever.
    let asked: Arc<Mutex<u32>> = Arc::default();
    let never: window_settle::Settle = {
        let asked = Arc::clone(&asked);
        Arc::new(move |_| {
            *asked.lock().expect("a count") += 1;
            false
        })
    };
    let mut window = Window::with(PopOutProps {
        settle: Some(never),
        ..PopOutProps::plain(shell.model.clone())
    });
    for tick in 1..=200_u32 {
        step(&mut window, Duration::from_millis(60) * tick);
    }
    assert_eq!(*asked.lock().expect("a count"), 40);
}

/// The type of the platform's part, under the name the tests read well
/// with.
mod window_settle {
    pub use parties_ui::components::pop_out::Settle;
}

#[test]
fn the_place_of_the_window_is_remembered_while_the_client_runs() {
    let shell = Harness::with(fixtures::glass_pop_out(&Pictures::none()));
    // Nothing before a window was open.
    assert_eq!(shell.model.pop_out_place(), None);
    // A window nobody placed (this tree) remembers nothing.
    let mut window = Window::on(&shell.model);
    window.pass();
    assert_eq!(shell.model.pop_out_place(), None);

    // The shell places a first window inside the corner of the main one,
    // and the window remembers where it then is.
    let main = PopOutPlace {
        x: 100,
        y: 50,
        width: common::WIDTH,
        height: common::HEIGHT,
    };
    let first = PopOutPlace::first(
        main,
        Proportions::default(),
        PopOutPlace::WIDTH,
        PopOutPlace::INSET,
    );
    assert_eq!(
        first,
        PopOutPlace {
            x: 100 + 1440 - 480 - 24,
            y: 50 + 900 - 270 - 24,
            width: 480,
            height: 270,
        }
    );
    shell.model.set_pop_out_place(first);
    assert_eq!(shell.model.pop_out_place(), Some(first));
    // Clones of the model are one model: the other window sees it.
    assert_eq!(shell.model.clone().pop_out_place(), Some(first));

    // The window is not on the screen in these tests, so it is still where
    // the toolkit made it, which is not where it was sent: that place is
    // not taken for the remembered one.
    let mut window = Window::on(&shell.model);
    window.pass();
    assert_eq!(shell.model.pop_out_place(), Some(first));

    // The system moves it where it was sent: from here on where the
    // window is, is what is remembered.
    window.tree.set_window_position(first.x, first.y);
    window.pass();
    assert_eq!(shell.model.pop_out_place(), Some(first));
    // The user drags it elsewhere, and makes it larger.
    window.tree.set_window_position(40, -700);
    window.pass();
    assert_eq!(
        shell.model.pop_out_place(),
        Some(PopOutPlace {
            x: 40,
            y: -700,
            ..first
        })
    );
    window.tree.resize(640, 360);
    window.pass();
    let moved = PopOutPlace {
        x: 40,
        y: -700,
        width: 640,
        height: 360,
    };
    assert_eq!(shell.model.pop_out_place(), Some(moved));
    // The stream goes back into the main window, and its window with it:
    // the place stays for the next one.
    shell.model.dispatch(Command::ReturnStream);
    window.pass();
    assert_eq!(shell.model.pop_out_place(), Some(moved));
    // The next window is sent there, and is not taken to be anywhere else
    // while the system has it where it opened it.
    shell.model.dispatch(Command::PopOutStream);
    let mut next = Window::on(&shell.model);
    next.tree.set_window_position(300, 300);
    next.pass();
    assert_eq!(
        shell.model.pop_out_place(),
        Some(PopOutPlace {
            x: 300,
            y: 300,
            width: SIZE.0,
            height: SIZE.1,
        }),
        "moved from where it opened: that is where it is"
    );

    // The title is its own: the platform finds the window by it, and must
    // never find the main one, which is "Parties".
    assert_eq!(TITLE, "Parties stream");
}
