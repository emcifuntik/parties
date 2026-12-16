//! Headless tests of what the bar of a watched stream offers. A stream is
//! watched as it is sent: nothing in any view of a stream chooses a
//! quality, and no command asks for one.

mod common;

use std::sync::{Arc, Mutex};

use common::Harness;
use lurq::app::{App, Tree, events::MouseButton};
use parties_ui::{
    Command, PopOut, Shell, ShellModel,
    components::pop_out::PopOutProps,
    fixtures::{self, FixtureCore, Pictures},
    model::{CameraInset, Corner, ShellState, StreamSource, StreamStats, StreamView, UserId},
    theme,
};

/// Everything a view of a stream could call a choice of quality.
const QUALITY_IDS: [&str; 4] = [
    "stream-quality",
    "stream-quality-value",
    "pop-out-quality",
    "stream-resolution",
];

/// The views a stream is drawn in, each as a state of the main window.
fn views() -> Vec<(&'static str, ShellState)> {
    let pictures = Pictures::none();
    let mut whole_screen = fixtures::glass_stream(&pictures);
    whole_screen
        .stream_view
        .as_mut()
        .expect("a stream")
        .fullscreen = true;
    let mut own = fixtures::glass_streams(&pictures);
    own.stream_view = fixtures::glass_stream(&pictures)
        .stream_view
        .map(|view| StreamView {
            owner: own.me.user,
            source: StreamSource::Camera,
            has_sound: false,
            ..view
        });
    vec![
        ("the room", fixtures::glass_room(&pictures)),
        ("the grid of streams", fixtures::glass_streams(&pictures)),
        ("a watched stream", fixtures::glass_stream(&pictures)),
        ("a stream on the whole screen", whole_screen),
        (
            "a screen with a camera",
            fixtures::glass_stream_camera(&pictures),
        ),
        (
            "a stream in its own window",
            fixtures::glass_pop_out(&pictures),
        ),
        ("the user's own stream", own),
    ]
}

#[test]
fn no_view_of_a_stream_has_a_choice_of_quality() {
    for (name, state) in views() {
        let mut shell = Harness::with(state);
        shell.pass();
        for id in QUALITY_IDS {
            assert!(!shell.exists(id), "{id} in {name}");
        }
    }
    // Nor has the window of a stream that was popped out, with its
    // controls on show.
    let shell = Harness::with(fixtures::glass_pop_out(&Pictures::none()));
    let mut app = App::new();
    theme::install(&mut app);
    let mut tree = Tree::new();
    tree.resize(480, 270);
    tree.mount_root::<PopOut>(&mut app, PopOutProps::plain(shell.model.clone()));
    tree.pass_headless(&mut app);
    tree.mouse_move(200.0, 150.0);
    tree.pass_headless(&mut app);
    assert!(tree.get_element_by_id("pop-out-controls").is_some());
    for id in QUALITY_IDS {
        assert!(tree.get_element_by_id(id).is_none(), "{id} in the window");
    }
}

#[test]
fn the_stream_on_show_holds_no_quality() {
    // Every field there is: this does not build when the model is given
    // one more, such as a quality to ask for.
    let view = StreamView {
        owner: UserId(4),
        source: StreamSource::Screen,
        volume: 100,
        has_sound: true,
        muted: false,
        diagnostics_open: false,
        fullscreen: false,
        problem: String::new(),
        camera: Some(CameraInset {
            hidden: false,
            corner: Corner::BottomRight,
        }),
        popped_out: false,
        stats: StreamStats {
            fps: 60,
            bitrate: String::new(),
            jitter: String::new(),
            loss: String::new(),
            decode: String::new(),
            rtt: String::new(),
            sync: String::new(),
            freezes: String::new(),
        },
    };
    // What says how a stream is sent is said by the stream, for all who
    // watch alike: its format on its chip.
    let state = fixtures::glass_stream(&Pictures::none());
    assert_eq!(
        state.voice_rooms[0].streams[0].quality,
        "1440p, 60 fps, AV1"
    );
    assert!(!format!("{view:?}").to_lowercase().contains("quality"));
}

/// The main window on `state`, with every command it sends written down
/// before the fixture answers it.
fn recorded(state: ShellState) -> (Harness, Arc<Mutex<Vec<Command>>>) {
    let sent: Arc<Mutex<Vec<Command>>> = Arc::default();
    let core = Mutex::new(FixtureCore::new());
    let model = ShellModel::with_handler(state, {
        let sent = Arc::clone(&sent);
        Arc::new(move |model: &ShellModel, command: Command| {
            sent.lock().expect("a list").push(command.clone());
            let mut state = model.snapshot();
            core.lock().expect("the core").handle(&mut state, command);
            model.apply(state);
        })
    });
    let mut app = App::new();
    theme::install(&mut app);
    let mut tree = Tree::new();
    tree.resize(common::WIDTH, common::HEIGHT);
    tree.mount_root::<Shell>(&mut app, model.clone());
    let mut shell = Harness { app, tree, model };
    shell.pass();
    shell.pass();
    (shell, sent)
}

/// What a command is, without what it carries: "SetStreamMuted".
fn kind(command: &Command) -> String {
    let said = format!("{command:?}");
    said.split(['(', ' ', '{'])
        .next()
        .unwrap_or_default()
        .to_owned()
}

#[test]
fn no_press_on_the_bar_of_a_stream_asks_for_a_quality() {
    let state = fixtures::glass_stream_camera(&Pictures::none());
    let (mut shell, sent) = recorded(state.clone());
    let bar = shell.bounds("stream-bar");
    let y = bar.1 + bar.3 / 2.0;
    // A press every few pixels along the whole bar reaches every control
    // it has, whatever they are. Each starts from the same window.
    let mut x = bar.0 + 2.0;
    while x < bar.0 + bar.2 {
        shell.model.apply(state.clone());
        shell.pass();
        shell.pass();
        shell.tree.mouse_move(x, y);
        shell.tree.mouse_down(x, y, MouseButton::Left);
        shell.tree.mouse_up(x, y, MouseButton::Left);
        shell.pass();
        x += 4.0;
    }
    let mut kinds: Vec<String> = sent.lock().expect("a list").iter().map(kind).collect();
    kinds.sort();
    kinds.dedup();
    // The sound, the camera of who shares, the numbers, a window of its
    // own, the whole screen. Nothing else, and nothing about a quality.
    assert_eq!(
        kinds,
        [
            "PopOutStream",
            "SetStreamCameraShown",
            "SetStreamDiagnostics",
            "SetStreamFullscreen",
            "SetStreamMuted",
        ]
    );
    for command in sent.lock().expect("a list").iter() {
        let said = format!("{command:?}").to_lowercase();
        assert!(!said.contains("quality"), "{said}");
    }
}
