//! Headless tests of the watched stream on the whole screen: the stream is
//! all the window draws, what lies on it comes and goes with the pointer
//! (fading, and with the pointer of the mouse itself), the cursor parking
//! slot hides it all for a pointer that rests there, and Escape and the button of the bar go
//! back into the window.
//!
//! Making the window as large as its screen is the shell's part; what is
//! checked here is what the window draws once the stream is to fill it.

mod common;

use std::time::{Duration, Instant};

use common::{HEIGHT, Harness, WIDTH};
use lurq::{layout::quad::QuadContent, node::CursorIcon};
use parties_ui::{
    Command,
    components::stream_fullscreen::{FULLSCREEN_BAR_LINGER, PARKING_REST},
    fixtures::{self, Pictures},
    model::{StreamSource, UserId},
};

/// What the window draws around a stream that is watched in the window.
const WINDOWED: [&str; 6] = [
    "title-bar",
    "left-panel",
    "room-panel",
    "room-header",
    "strip-person-1",
    "stream-pop-out",
];

/// The stream frame of the design, with the stream on the whole screen.
fn fullscreen() -> Harness {
    let mut shell = Harness::stream();
    shell.click("stream-fullscreen");
    assert!(on_whole_screen(&shell));
    shell
}

fn on_whole_screen(shell: &Harness) -> bool {
    shell
        .model
        .snapshot()
        .stream_view
        .is_some_and(|view| view.fullscreen)
}

/// Lets the time of the bar pass.
fn linger(shell: &mut Harness) {
    shell
        .tree
        .tick_timers_at(Instant::now() + FULLSCREEN_BAR_LINGER + Duration::from_millis(50));
    shell.pass();
}

fn press_escape(shell: &mut Harness) {
    shell.tree.key_down(
        "Escape".to_owned(),
        "Escape".to_owned(),
        false,
        false,
        false,
    );
    shell.pass();
}

#[test]
fn the_stream_fills_the_window_and_the_panels_are_gone() {
    let mut shell = Harness::stream();
    for id in WINDOWED {
        assert!(shell.exists(id), "{id} in the window");
    }
    let in_panel = shell.bounds("stream-view");
    assert!(in_panel.2 < WIDTH as f32 && in_panel.3 < HEIGHT as f32);

    shell.click("stream-fullscreen");
    assert!(on_whole_screen(&shell));
    // The stream, and nothing around it.
    assert_eq!(
        shell.bounds("stream-view"),
        (0.0, 0.0, WIDTH as f32, HEIGHT as f32)
    );
    for id in WINDOWED {
        assert!(!shell.exists(id), "{id} on the whole screen");
    }
    assert!(!shell.exists("members-panel"));

    // What lies on the picture is there when it opens: who shares, the
    // bar with its volume, diagnostics and the way back, and the
    // card that was open. All of it inside the window.
    assert_eq!(shell.text("stream-view-owner"), "ivan");
    let bar = shell.bounds("stream-bar");
    assert_eq!((bar.0, bar.2), (12.0, WIDTH as f32 - 24.0));
    assert_eq!(bar.1 + bar.3, HEIGHT as f32 - 12.0);
    for id in [
        "stream-volume",
        "stream-diagnostics-toggle",
        "stream-fullscreen",
    ] {
        let part = shell.bounds(id);
        assert!(
            part.0 >= bar.0 && part.0 + part.2 <= bar.0 + bar.2,
            "{id} in the bar: {part:?}"
        );
        assert!(part.1 >= bar.1 && part.1 + part.3 <= bar.1 + bar.3);
    }
    let card = shell.bounds("stream-diagnostics");
    assert_eq!(card.0 + card.2, WIDTH as f32 - 12.0);
    assert!(card.1 + card.3 < bar.1);

    // It follows the window: as large as the window is.
    shell.tree.resize(1920, 1080);
    shell.pass();
    assert_eq!(shell.bounds("stream-view"), (0.0, 0.0, 1920.0, 1080.0));
}

#[test]
fn what_lies_on_the_stream_leaves_when_the_pointer_stops_and_comes_back_when_it_moves() {
    let mut shell = fullscreen();
    assert!(shell.exists("stream-bar") && shell.exists("stream-view-owner"));

    // The pointer has not moved for as long as the bar lingers.
    linger(&mut shell);
    assert!(!shell.exists("stream-bar"));
    assert!(!shell.exists("stream-view-owner"));
    // The stream stays as large as it was, and the card that was asked
    // for stays on it.
    assert_eq!(
        shell.bounds("stream-view"),
        (0.0, 0.0, WIDTH as f32, HEIGHT as f32)
    );
    assert!(shell.exists("stream-diagnostics"));

    // The pointer moves: everything is back, where it was.
    shell.tree.mouse_move(700.0, 400.0);
    shell.pass();
    let bar = shell.bounds("stream-bar");
    assert_eq!(bar.1 + bar.3, HEIGHT as f32 - 12.0);
    assert!(shell.exists("stream-view-owner"));
    // A pointer over a control of the bar counts as well.
    linger(&mut shell);
    assert!(!shell.exists("stream-bar"));
    shell.tree.mouse_move(bar.0 + 40.0, bar.1 + bar.3 / 2.0);
    shell.pass();
    assert!(shell.exists("stream-bar"));

    // In the window the bar never leaves.
    shell.click("stream-fullscreen");
    assert!(!on_whole_screen(&shell));
    linger(&mut shell);
    assert!(shell.exists("stream-bar") && shell.exists("stream-view-owner"));
}

#[test]
fn escape_and_the_button_of_the_bar_go_back_into_the_window() {
    let windowed = Harness::stream().bounds("stream-view");

    // Escape.
    let mut shell = fullscreen();
    press_escape(&mut shell);
    assert!(!on_whole_screen(&shell));
    // The stream is still on show, where it was before, with the window
    // around it.
    assert_eq!(shell.bounds("stream-view"), windowed);
    for id in WINDOWED {
        assert!(shell.exists(id), "{id} is back");
    }
    // In the window the next Escape leaves the stream for the tiles of
    // the room, which the user stays in.
    press_escape(&mut shell);
    let state = shell.model.snapshot();
    assert!(state.stream_view.is_none());
    assert!(state.me.room.is_some());
    assert!(shell.exists("room"));

    // The button that led there leads back.
    let mut shell = fullscreen();
    shell.click("stream-fullscreen");
    assert!(!on_whole_screen(&shell));
    assert_eq!(shell.bounds("stream-view"), windowed);

    // Also once the bar had left: the pointer brings it back first.
    let mut shell = fullscreen();
    linger(&mut shell);
    shell.tree.mouse_move(300.0, 300.0);
    shell.pass();
    shell.click("stream-fullscreen");
    assert!(!on_whole_screen(&shell));
}

#[test]
fn a_dialog_over_the_stream_takes_escape_first() {
    let mut shell = fullscreen();
    // Something opens a dialog over the stream: here, the join dialog.
    shell.model.dispatch(Command::JoinWithCode);
    shell.pass();
    assert!(shell.model.snapshot().join.is_some());
    assert!(on_whole_screen(&shell), "a dialog lies over the stream");
    press_escape(&mut shell);
    assert!(
        on_whole_screen(&shell),
        "Escape is the dialog's while it is open"
    );
}

#[test]
fn leaving_the_stream_leaves_the_whole_screen() {
    // The room is left.
    let mut shell = fullscreen();
    shell.model.dispatch(Command::LeaveRoom);
    shell.pass();
    assert_eq!(shell.model.snapshot().stream_view, None);
    assert!(shell.exists("title-bar") && shell.exists("left-panel"));
    assert!(!shell.exists("stream-view"));

    // The stream ends: its owner stops sharing.
    let mut shell = fullscreen();
    let mut state = shell.model.snapshot();
    for room in &mut state.voice_rooms {
        room.streams.clear();
    }
    state.stream_view = None;
    shell.model.apply(state);
    shell.pass();
    assert!(shell.exists("title-bar") && shell.exists("room-panel"));
    assert!(!shell.exists("stream-view"));

    // Something else takes the middle of the window while the stream is
    // still on show: the window draws that, with its frame.
    let mut shell = fullscreen();
    shell.model.dispatch(Command::ShowChat);
    shell.pass();
    assert!(shell.exists("title-bar") && shell.exists("chat-panel"));
    assert!(!shell.exists("stream-view"));
}

#[test]
fn another_stream_of_the_same_member_keeps_the_whole_screen() {
    // ivan shares a camera next to his screen.
    let mut state = fixtures::glass_stream(&Pictures::none());
    for room in &mut state.voice_rooms {
        if let Some(screen) = room
            .streams
            .iter()
            .find(|stream| stream.owner == UserId(4))
            .cloned()
        {
            room.streams.push(parties_ui::model::RoomStream {
                source: StreamSource::Camera,
                ..screen
            });
        }
    }
    let mut shell = Harness::with(state);
    shell.click("stream-fullscreen");
    shell
        .model
        .dispatch(Command::WatchStream(UserId(4), StreamSource::Camera));
    shell.pass();
    let view = shell.model.snapshot().stream_view.expect("on show");
    assert_eq!(
        (view.owner, view.source, view.fullscreen),
        (UserId(4), StreamSource::Camera, true)
    );
    assert_eq!(
        shell.bounds("stream-view"),
        (0.0, 0.0, WIDTH as f32, HEIGHT as f32)
    );
}

/// Whether the window hides the pointer where it is.
fn hidden(shell: &Harness) -> bool {
    shell.tree.cursor() == CursorIcon::None
}

/// The middle of the cursor parking slot.
fn slot_middle(shell: &mut Harness) -> (f32, f32) {
    let slot = shell.bounds("cursor-parking-slot");
    (slot.0 + slot.2 / 2.0, slot.1 + slot.3 / 2.0)
}

#[test]
fn the_cursor_parking_slot_is_the_middle_of_the_bar() {
    // In the window there is none: the pointer has the rest of the
    // window to go to.
    let mut windowed = Harness::stream();
    assert!(!windowed.exists("cursor-parking-slot"));
    assert!(!windowed.exists("cursor-parking-mark"));

    let mut shell = fullscreen();
    let slot = shell.bounds("cursor-parking-slot");
    let bar = shell.bounds("stream-bar");
    // The middle of the screen, from the top of the bar to the edge: a
    // pointer thrown down there is in it.
    assert_eq!(slot.0 + slot.2 / 2.0, WIDTH as f32 / 2.0);
    assert_eq!((slot.1, slot.1 + slot.3), (bar.1, HEIGHT as f32));
    // What is drawn of it is level with the bar, above and below, and
    // nothing shows through it.
    let mark = shell.bounds("cursor-parking-mark");
    assert_eq!((mark.0, mark.2), (slot.0, slot.2));
    assert_eq!((mark.1, mark.3), (bar.1, bar.3));
    let quads = shell.quads();
    assert!(
        quads.iter().any(|quad| {
            (quad.x, quad.y, quad.width, quad.height) == mark
                && matches!(&quad.content, QuadContent::Rect { color, .. } if color.a() == 0xFF)
        }),
        "an opaque ground"
    );
    // It says what it is, in words that fit it.
    let words: Vec<(String, f32, f32)> = quads
        .iter()
        .filter_map(|quad| match &quad.content {
            QuadContent::Text { text, .. }
                if quad.x >= mark.0 && quad.x < mark.0 + mark.2 && quad.y >= mark.1 =>
            {
                Some((text.clone(), quad.x, quad.width))
            }
            _ => None,
        })
        .collect();
    let [(said, x, width)] = words.as_slice() else {
        panic!("one line: {words:?}");
    };
    assert_eq!(said, "Cursor parking slot");
    assert!(*x >= mark.0 + 8.0 && x + width <= mark.0 + mark.2 - 8.0);

    // The mark comes and goes with the bar; the slot stays for the
    // pointer to rest in.
    linger(&mut shell);
    assert!(!shell.exists("stream-bar"));
    assert!(!shell.exists("cursor-parking-mark"));
    assert_eq!(shell.bounds("cursor-parking-slot"), slot);
}

/// Lets the pointer rest for as long as the slot asks, and not for as long
/// as the bar lingers.
fn rest(shell: &mut Harness) {
    shell
        .tree
        .tick_timers_at(Instant::now() + PARKING_REST + Duration::from_millis(50));
    shell.pass();
}

/// The controls keep clear of the slot on every width, also with the
/// button of a camera among them.
#[test]
fn the_controls_leave_the_middle_of_the_bar_to_the_slot() {
    let mut shell = fullscreen();
    for width in [1920, 1440, 1024, 800, 640] {
        shell.tree.resize(width, 720);
        shell.pass();
        shell.tree.mouse_move(width as f32 / 2.0, 100.0);
        shell.pass();
        let mark = shell.bounds("cursor-parking-mark");
        assert_eq!(mark.0 + mark.2 / 2.0, width as f32 / 2.0, "at {width}");
        for id in ["stream-back", "stream-mute", "stream-volume"] {
            let part = shell.bounds(id);
            assert!(part.0 + part.2 <= mark.0, "{id} at {width}: {part:?}");
        }
        for id in ["stream-diagnostics-toggle", "stream-fullscreen"] {
            let part = shell.bounds(id);
            assert!(part.0 >= mark.0 + mark.2, "{id} at {width}: {part:?}");
        }
    }
}

#[test]
fn a_pointer_that_crosses_the_parking_slot_is_not_parked() {
    let mut shell = fullscreen();
    let (x, y) = slot_middle(&mut shell);
    for step in [-200.0, -40.0, 0.0, 40.0, 200.0] {
        shell.tree.mouse_move(x + step, y);
        shell.pass();
        assert!(shell.exists("stream-bar") && !hidden(&shell), "at {step}");
    }
    // The rest it did not take in the slot does not count outside.
    rest(&mut shell);
    assert!(shell.exists("stream-bar") && !hidden(&shell));
}

#[test]
fn a_pointer_in_the_parking_slot_hides_itself_and_what_lies_on_the_stream() {
    let mut shell = fullscreen();
    assert!(!hidden(&shell), "the pointer shows as it opens");
    let (x, y) = slot_middle(&mut shell);

    // It rests in the slot: everything goes, without the long wait.
    shell.tree.mouse_move(x - 200.0, y);
    shell.pass();
    assert!(shell.exists("stream-bar"));
    shell.tree.mouse_move(x, y);
    shell.pass();
    rest(&mut shell);
    assert!(!shell.exists("stream-bar"));
    assert!(!shell.exists("stream-view-owner"));
    assert!(!shell.exists("cursor-parking-mark"));
    assert!(hidden(&shell));
    // A hand that trembles on the mouse brings nothing back while the
    // pointer stays in the slot, and the wait changes nothing either.
    shell.tree.mouse_move(x + 3.0, y - 2.0);
    shell.pass();
    linger(&mut shell);
    assert!(!shell.exists("stream-bar"));
    assert!(hidden(&shell));

    // Out of the slot: the pointer and everything else are back.
    shell.tree.mouse_move(x - 200.0, y - 200.0);
    shell.pass();
    assert!(shell.exists("stream-bar") && shell.exists("stream-view-owner"));
    assert!(shell.exists("cursor-parking-mark"));
    assert!(!hidden(&shell));
}

#[test]
fn the_pointer_hides_with_what_lies_on_the_stream_and_shows_with_it() {
    let mut shell = fullscreen();
    shell.tree.mouse_move(700.0, 400.0);
    shell.pass();
    assert!(!hidden(&shell));

    // The pointer stopped for as long as the bar lingers.
    linger(&mut shell);
    assert!(!shell.exists("stream-bar"));
    assert!(hidden(&shell));
    // A report that it moved, from where it already is, is no move.
    shell.tree.mouse_move(700.0, 400.0);
    shell.pass();
    assert!(!shell.exists("stream-bar"));
    assert!(hidden(&shell));
    // It moves.
    shell.tree.mouse_move(710.0, 400.0);
    shell.pass();
    assert!(shell.exists("stream-bar"));
    assert!(!hidden(&shell));

    // Outside the window it is not this window's to hide.
    linger(&mut shell);
    assert!(hidden(&shell));
    shell.tree.mouse_leave_window();
    shell.pass();
    assert!(!hidden(&shell));
    shell.tree.mouse_move(720.0, 400.0);
    shell.pass();

    // Back in the window while the pointer is hidden: it is shown.
    linger(&mut shell);
    assert!(hidden(&shell));
    press_escape(&mut shell);
    assert!(!on_whole_screen(&shell));
    assert!(!hidden(&shell));
    // In the window it stays, however long it rests.
    shell.tree.mouse_move(600.0, 300.0);
    shell.pass();
    linger(&mut shell);
    assert!(!hidden(&shell));
}

#[test]
fn a_hidden_pointer_is_hidden_over_what_stays_on_the_stream() {
    // The small picture of the camera and the card of the diagnostics have
    // pointers of their own, and stay when the bar has left.
    let mut state = fixtures::glass_stream_camera(&Pictures::none());
    state.stream_view.as_mut().expect("the stream").fullscreen = true;
    let mut shell = Harness::with(state);
    shell.model.dispatch(Command::SetStreamDiagnostics(true));
    shell.pass();
    shell.pass();
    for (id, own) in [
        ("stream-camera", CursorIcon::Move),
        ("stream-diagnostics-close", CursorIcon::Pointer),
    ] {
        let (x, y, width, height) = shell.bounds(id);
        let (x, y) = (x + width / 2.0, y + height / 2.0);
        shell.tree.mouse_move(x, y);
        shell.pass();
        assert_eq!(shell.tree.cursor(), own, "{id}");
        linger(&mut shell);
        assert!(shell.exists(id), "{id} stays");
        assert!(hidden(&shell), "{id}");
        // It moves: the pointer is back, and is what is under it says.
        shell.tree.mouse_move(x + 1.0, y);
        shell.pass();
        assert_eq!(shell.tree.cursor(), own, "{id}");
        shell.tree.mouse_move(x, y);
        linger(&mut shell);
    }
    // A press where the hidden pointer rests is a press on what is there.
    assert!(hidden(&shell));
    shell.click("stream-diagnostics-close");
    shell.pass();
    assert!(!shell.exists("stream-diagnostics-close"));
}

#[test]
fn what_lies_on_the_stream_fades_out_and_in() {
    let mut shell = Harness::moving(fixtures::glass_stream(&Pictures::none()));
    shell.click("stream-fullscreen");
    assert!(on_whole_screen(&shell));
    shell.settle();
    let bar = shell.bounds("stream-bar");
    // What the bar draws: its own surface, as wide and as high as it is.
    let bars = |shell: &mut Harness| {
        shell
            .quads()
            .iter()
            .filter(|quad| {
                (quad.x, quad.y, quad.width, quad.height) == bar
                    && matches!(quad.content, QuadContent::Rect { .. })
            })
            .count()
    };
    assert!(bars(&mut shell) > 0);

    // The wait is over: the bar takes no input from now, and is still
    // drawn while it fades.
    shell
        .tree
        .tick_timers_at(Instant::now() + FULLSCREEN_BAR_LINGER + Duration::from_millis(50));
    shell.pass();
    assert!(!shell.exists("stream-bar"));
    shell.advance(100);
    assert!(bars(&mut shell) > 0, "fading, not gone");
    assert!(shell.tree.has_active_timeline());
    shell.settle();
    assert_eq!(bars(&mut shell), 0);
    assert!(
        !shell.tree.has_active_timeline(),
        "a still picture is not drawn again"
    );

    // The pointer moves: the bar is there for it at once, where it was.
    shell.tree.mouse_move(700.0, 400.0);
    shell.pass();
    assert_eq!(shell.bounds("stream-bar"), bar);
    assert!(shell.tree.has_active_timeline());
    shell.settle();
    assert_eq!(shell.bounds("stream-bar"), bar);
    assert!(bars(&mut shell) > 0);
    assert!(!shell.tree.has_active_timeline());
}
