//! Headless tests of the watched stream on the whole screen: the stream is
//! all the window draws, what lies on it comes and goes with the pointer,
//! and Escape and the button of the bar go back into the window.
//!
//! Making the window as large as its screen is the shell's part; what is
//! checked here is what the window draws once the stream is to fill it.

mod common;

use std::time::{Duration, Instant};

use common::{HEIGHT, Harness, WIDTH};
use parties_ui::{
    Command,
    components::stream_view::FULLSCREEN_BAR_LINGER,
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
    // bar with its volume, quality, diagnostics and the way back, and the
    // card that was open. All of it inside the window.
    assert_eq!(shell.text("stream-view-owner"), "ivan");
    let bar = shell.bounds("stream-bar");
    assert_eq!(bar.0, 12.0);
    assert_eq!(bar.2, WIDTH as f32 - 24.0);
    assert_eq!(bar.1 + bar.3, HEIGHT as f32 - 12.0);
    for id in [
        "stream-volume",
        "stream-quality",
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
    // In the window Escape is not the stream's: it stays on show.
    press_escape(&mut shell);
    assert!(shell.model.snapshot().stream_view.is_some());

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
    shell.model.dispatch(Command::AddPartyByAddress);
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
