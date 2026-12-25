//! Headless tests of the diagnostics: the card of a watched stream, the
//! card of a share of the user over the tiles of the room, and the
//! overlay. The trees are built and laid out without a window, on the
//! numbers of the fixture, and driven with the pointer.

mod common;

use common::{Harness, WIDTH, close};
use parties_ui::{
    Command,
    fixtures::{self, Pictures, USER_TUXICK},
    model::{
        AppSwitch, GRAPH_SAMPLES, HotkeyAction, SettingsPage, StreamSource, UNKNOWN, UserId, View,
    },
};

/// The width of a card: the column of the graphs, a minute of bars wide,
/// the wider one of the readings, the room between them and the padding.
const CARD_WIDTH: f32 = 532.0;
/// The height of the bars of a graph.
const GRAPH_BARS: f32 = 28.0;

/// The readings a card of the fixture shows, by the id of each value.
fn shows(shell: &mut Harness, id: &str, rows: &[(&str, &str)]) {
    for (key, value) in rows {
        assert_eq!(shell.text(&format!("{id}-{key}")), *value, "{id}-{key}");
    }
}

#[test]
fn the_card_of_a_watched_stream_lies_on_its_picture_with_every_group() {
    let mut shell = Harness::stream();
    let (x, y, width, _) = shell.bounds("stream-diagnostics");
    let (picture_x, picture_y, picture_width, picture_height) = shell.bounds("stream-view");
    // At the top right of the picture, inside it.
    assert!(close(width, CARD_WIDTH));
    assert!(close(x + width, picture_x + picture_width - 12.0));
    assert!(close(y, picture_y + 12.0));
    let (_, card_y, _, card_height) = shell.bounds("stream-diagnostics");
    let (_, bar_y, _, _) = shell.bounds("stream-bar");
    assert!(
        card_y + card_height <= bar_y,
        "the card ends above the bar of controls: {} > {bar_y}",
        card_y + card_height
    );
    assert!(card_height < picture_height);
    assert_eq!(shell.text("stream-diagnostics-title"), "Diagnostics");

    for group in ["picture", "sound", "timing", "network"] {
        assert!(
            shell.exists(&format!("stream-diagnostics-{group}")),
            "{group}"
        );
    }
    shows(
        &mut shell,
        "stream-diagnostics",
        &[
            ("picture-size", "2560 \u{d7} 1440"),
            ("picture-codec", "AV1"),
            ("picture-decoder", "NVDEC, hardware"),
            ("picture-source", "graphics card"),
            ("picture-received", "21604"),
            ("picture-decoded", "21598"),
            ("picture-shown", "21571"),
            ("picture-lost", "3"),
            ("picture-dropped", "30"),
            ("picture-drop-awaiting-keyframe", "3"),
            ("picture-drop-picture-superseded", "27"),
            ("picture-keyframes", "9"),
            ("picture-requests", "1 sent"),
            ("sound-packets", "17980"),
            ("sound-lost", "4"),
            ("sound-concealed", "2"),
            ("sound-late", "0"),
            ("sound-buffer", "60 ms"),
            ("timing-jitter", "21 ms"),
            ("timing-delay", "34 ms"),
            ("timing-decode", "2.1 ms, longest 6.4 ms"),
            ("timing-sync", "+3 ms"),
            ("network-bitrate", "8.2 Mbps"),
            ("network-loss", "0.0 %"),
            ("network-rtt", "24 ms"),
            ("summary", "1 freeze in the last minute, longest 840 ms"),
            ("freeze-0", "12 s ago \u{b7} 840 ms \u{b7} network"),
        ],
    );
    // The two columns stand side by side: the graphs on the left, the
    // picture on the right.
    let (graph_x, graph_y, graph_width, _) = shell.bounds("stream-diagnostics-graph-fps");
    let (group_x, group_y, group_width, _) = shell.bounds("stream-diagnostics-picture");
    assert!(close(graph_width, 239.0) && close(group_width, 257.0));
    assert!(close(group_x, graph_x + 239.0 + 12.0));
    assert!(close(graph_y, group_y));
    // A value stands at the right edge of its column, its digits under
    // those of the rows above and below.
    let (value_x, _, value_width, _) = shell.bounds("stream-diagnostics-picture-received");
    assert!(close(value_x + value_width, group_x + group_width));
}

#[test]
fn a_graph_holds_a_minute_of_bars_and_marks_the_second_of_a_freeze() {
    let mut shell = Harness::stream();
    for (key, now, top) in [
        ("fps", "60", "60 fps"),
        ("bitrate", "8.2 Mbps", "10 Mbps"),
        ("delay", "34 ms", "50 ms"),
        ("loss", "0.0 %", "5 %"),
    ] {
        let id = format!("stream-diagnostics-graph-{key}");
        assert_eq!(shell.text(&format!("{id}-now")), now, "{key}");
        assert_eq!(shell.text(&format!("{id}-top")), top, "{key}");
        // Sixty bars, one a second, and not one more.
        assert!(shell.exists(&format!("{id}-bar-0")), "{key}");
        assert!(shell.exists(&format!("{id}-bar-{}", GRAPH_SAMPLES - 1)));
        assert!(!shell.exists(&format!("{id}-bar-{GRAPH_SAMPLES}")));
        // The bars fill the box from its left edge to its right one and
        // stand on its bottom.
        let (box_x, box_y, box_width, box_height) = shell.bounds(&format!("{id}-bars"));
        assert!(close(box_height, GRAPH_BARS));
        let (first_x, _, bar_width, _) = shell.bounds(&format!("{id}-bar-0"));
        let (last_x, last_y, _, last_height) =
            shell.bounds(&format!("{id}-bar-{}", GRAPH_SAMPLES - 1));
        assert!(close(bar_width, 3.0));
        assert!(close(first_x, box_x), "{key}: {first_x} != {box_x}");
        assert!(close(last_x + bar_width, box_x + box_width));
        assert!(close(last_y + last_height, box_y + box_height));
        assert!((1.0..=GRAPH_BARS).contains(&last_height));
    }
    // The stream froze 12 seconds ago: that second has few pictures, and
    // its bar is marked.
    let frozen = format!("stream-diagnostics-graph-fps-bar-{}", GRAPH_SAMPLES - 12);
    assert!(shell.has_class(&frozen, "marked"));
    let (_, _, _, height) = shell.bounds(&frozen);
    assert!(close(height, 8.0), "{height}");
    let calm = format!("stream-diagnostics-graph-fps-bar-{}", GRAPH_SAMPLES - 13);
    assert!(!shell.has_class(&calm, "marked"));
    let (_, _, _, height) = shell.bounds(&calm);
    assert!(height > 24.0, "{height}");
    // A second without a lost frame still has a bar: a pixel high.
    let (_, _, _, height) = shell.bounds("stream-diagnostics-graph-loss-bar-0");
    assert!(close(height, 1.0));

    // A state that holds more than a minute is drawn as a minute: the
    // newest sixty.
    let mut state = shell.model.snapshot();
    let card = state.diagnostics.stream.as_mut().expect("the card is open");
    let fps = card
        .graphs
        .iter_mut()
        .find(|graph| graph.key == "fps")
        .unwrap();
    fps.samples.extend([1000; 25]);
    fps.marks.clear();
    shell.model.apply(state);
    shell.pass();
    assert!(shell.exists(&format!(
        "stream-diagnostics-graph-fps-bar-{}",
        GRAPH_SAMPLES - 1
    )));
    assert!(!shell.exists(&format!("stream-diagnostics-graph-fps-bar-{GRAPH_SAMPLES}")));
    let (_, _, _, newest) = shell.bounds(&format!(
        "stream-diagnostics-graph-fps-bar-{}",
        GRAPH_SAMPLES - 1
    ));
    assert!(close(newest, GRAPH_BARS));
}

#[test]
fn the_card_of_a_stream_closes_and_opens_with_its_buttons() {
    let mut shell = Harness::stream();
    assert!(shell.exists("stream-diagnostics"));
    assert!(shell.has_class("stream-diagnostics-toggle", "on"));
    shell.click("stream-diagnostics-close");
    assert!(!shell.exists("stream-diagnostics"));
    assert!(!shell.has_class("stream-diagnostics-toggle", "on"));
    let state = shell.model.snapshot();
    assert!(!state.stream_view.expect("still watched").diagnostics_open);
    assert!(state.diagnostics.stream.is_none());
    assert!(!state.diagnostics.any());

    shell.click("stream-diagnostics-toggle");
    assert!(shell.exists("stream-diagnostics"));
    assert!(shell.model.snapshot().diagnostics.stream.is_some());
    // Leaving the stream takes its card along.
    shell.model.dispatch(Command::ShowRoom);
    shell.pass();
    assert!(!shell.exists("stream-diagnostics"));
    assert!(shell.model.snapshot().diagnostics.stream.is_none());
}

#[test]
fn a_reading_that_is_not_known_is_drawn_as_a_dash() {
    let mut shell = Harness::stream();
    let mut state = shell.model.snapshot();
    let card = state.diagnostics.stream.as_mut().expect("the card is open");
    for group in &mut card.groups {
        for row in &mut group.rows {
            UNKNOWN.clone_into(&mut row.value);
        }
    }
    for graph in &mut card.graphs {
        UNKNOWN.clone_into(&mut graph.now);
        graph.samples.clear();
        graph.marks.clear();
    }
    shell.model.apply(state);
    shell.pass();
    for id in [
        "stream-diagnostics-picture-received",
        "stream-diagnostics-sound-buffer",
        "stream-diagnostics-timing-sync",
        "stream-diagnostics-network-rtt",
        "stream-diagnostics-graph-fps-now",
    ] {
        assert_eq!(shell.text(id), "\u{2014}", "{id}");
    }
    // A graph without a sample has its box and no bar.
    assert!(shell.exists("stream-diagnostics-graph-fps-bars"));
    assert!(!shell.exists("stream-diagnostics-graph-fps-bar-0"));
}

#[test]
fn the_card_of_a_share_lies_over_the_tiles_and_lets_presses_through_beside_it() {
    let mut shell = Harness::with(fixtures::glass_share_diagnostics(&Pictures::none()));
    let me = USER_TUXICK.0;
    assert!(shell.exists("share-diagnostics"));
    assert!(!shell.exists("stream-diagnostics"));
    let (x, y, width, height) = shell.bounds("share-diagnostics");
    let (panel_x, panel_y, panel_width, panel_height) = shell.bounds("room-panel");
    assert!(close(width, CARD_WIDTH));
    assert!(x > panel_x && x + width < panel_x + panel_width);
    assert!(y > panel_y && y + height < panel_y + panel_height);
    assert_eq!(shell.text("share-diagnostics-title"), "Diagnostics");
    for group in ["encoder", "frames", "network", "sound"] {
        assert!(
            shell.exists(&format!("share-diagnostics-{group}")),
            "{group}"
        );
    }
    shows(
        &mut shell,
        "share-diagnostics",
        &[
            ("encoder-size", "1920 \u{d7} 1080"),
            ("encoder-captured", "2560 \u{d7} 1440"),
            ("encoder-codec", "AV1"),
            ("encoder-encoder", "NVENC, hardware"),
            ("encoder-target", "60 fps, 6.0 Mbps"),
            ("encoder-limit", "60 fps, 8.0 Mbps, 1080p"),
            ("encoder-ceiling", "60 fps, 6.0 Mbps"),
            ("encoder-scaling", "on the graphics card"),
            ("frames-captured", "43214"),
            ("frames-paced", "12"),
            ("frames-encoded", "43190"),
            ("frames-sent", "43188"),
            ("frames-dropped", "26"),
            ("frames-drop-pacing", "12"),
            ("frames-drop-admission", "14"),
            ("frames-keyframes", "14"),
            ("frames-requests", "3"),
            ("frames-encode", "4.2 ms, longest 9.0 ms"),
            ("network-bitrate", "5.8 Mbps"),
            ("network-goodput", "5.7 Mbps"),
            ("network-queue", "12 ms"),
            ("network-flight", "148 KB, peak 512 KB"),
            ("network-loss", "0.4 %"),
            ("network-rtt", "24 ms"),
            ("network-decreases", "2"),
            ("sound-state", "on"),
            ("sound-packets", "36011"),
            ("sound-unsent", "0"),
            ("summary", "Nothing holds this share back"),
            // What holds the share back stands under it, whole.
            ("note", "Sent at 1080p: the limit of your roles"),
        ],
    );
    for key in ["fps", "bitrate", "queue", "loss"] {
        assert!(shell.exists(&format!(
            "share-diagnostics-graph-{key}-bar-{}",
            GRAPH_SAMPLES - 1
        )));
    }

    // The tile of the share has the button of its card, lit while the
    // card is open; the stream of somebody else has none.
    let button = format!("stage-stream-{me}-diagnostics");
    assert!(shell.has_class(&button, "on"));
    assert!(!shell.exists("stage-stream-4-diagnostics"));
    shell.click("share-diagnostics-close");
    assert!(!shell.exists("share-diagnostics"));
    assert!(!shell.has_class(&button, "on"));
    assert!(shell.model.snapshot().diagnostics.share.is_none());
    shell.click(&button);
    assert!(shell.exists("share-diagnostics"));
    assert_eq!(
        shell
            .model
            .snapshot()
            .diagnostics
            .share
            .map(|card| card.source),
        Some(StreamSource::Screen)
    );
    // The same button would close it again, where the card does not lie
    // over it; the command it sends does.
    assert!(shell.has_class(&button, "on"));
    shell.model.dispatch(Command::SetShareDiagnostics(None));
    shell.pass();
    assert!(!shell.exists("share-diagnostics"));
    shell.click(&button);
    assert!(shell.exists("share-diagnostics"));

    // A press beside the card reaches the tile under the layer the card
    // lies in: ivan's stream opens, and the card of the share gives way.
    let (tile_x, _, tile_width, _) = shell.bounds("stage-stream-4");
    let (card_x, _, _, _) = shell.bounds("share-diagnostics");
    assert!(
        tile_x + tile_width / 2.0 < card_x,
        "the middle of the tile is beside the card"
    );
    shell.click("stage-stream-4");
    let state = shell.model.snapshot();
    assert_eq!(
        state.stream_view.map(|view| view.owner),
        Some(UserId(4)),
        "the press reached the tile"
    );
    assert!(state.diagnostics.share.is_none());
    assert!(!shell.exists("share-diagnostics"));
}

#[test]
fn the_card_of_a_share_closes_when_the_share_stops() {
    let mut shell = Harness::with(fixtures::glass_share_diagnostics(&Pictures::none()));
    assert!(shell.exists("share-diagnostics"));
    shell
        .model
        .dispatch(Command::ToggleStream(StreamSource::Screen));
    shell.pass();
    assert!(!shell.model.snapshot().me.streams.screen);
    assert!(shell.model.snapshot().diagnostics.share.is_none());
    assert!(!shell.exists("share-diagnostics"));
    // Without a share there is no card to open.
    shell
        .model
        .dispatch(Command::SetShareDiagnostics(Some(StreamSource::Screen)));
    shell.pass();
    assert!(!shell.exists("share-diagnostics"));
}

#[test]
fn the_overlay_lies_over_the_window_and_shows_the_session() {
    let mut shell = Harness::with(fixtures::glass_overlay(&Pictures::none()));
    let (x, y, width, height) = shell.bounds("diagnostics-overlay");
    // Under the title bar, at the right edge.
    assert!(close(width, CARD_WIDTH));
    assert!(close(x + width, WIDTH as f32 - 12.0));
    assert!(close(y, 60.0));
    assert!(height > 300.0 && y + height <= 900.0 - 12.0, "{height}");
    assert_eq!(shell.text("diagnostics-overlay-title"), "Diagnostics");
    for group in ["connection", "server", "microphone", "voice", "process"] {
        assert!(
            shell.exists(&format!("diagnostics-overlay-{group}")),
            "{group}"
        );
    }
    shows(
        &mut shell,
        "diagnostics-overlay",
        &[
            ("connection-party", "Night Shift"),
            ("connection-state", "connected"),
            ("connection-address", "IPv4"),
            ("connection-rtt", "24 ms, least 18 ms"),
            ("connection-down", "9.8 Mbps"),
            ("connection-up", "6.1 Mbps"),
            ("connection-loss-up", "0.4 %"),
            ("connection-loss-down", "0.0 %"),
            ("connection-window", "148 KB"),
            ("connection-bandwidth", "12.4 Mbps"),
            ("connection-queued", "0 datagrams"),
            ("connection-mtu", "1452 bytes"),
            ("server-rtt", "25 ms"),
            ("server-queued", "12 KB of 512 KB"),
            ("server-dropped", "0"),
            ("server-reset", "0"),
            ("microphone-level", "-23 dB"),
            ("microphone-gate", "open"),
            ("microphone-sent", "15120 packets"),
            ("microphone-unsent", "3 packets"),
            ("microphone-echo", "on"),
            ("microphone-denoise", "on"),
            ("voice-received", "48211 packets"),
            ("voice-lost", "19"),
            ("voice-late", "4"),
            ("voice-dropped", "0"),
            // No platform says how much memory the process holds: a dash,
            // not a zero.
            ("process-memory", "186 MB"),
            (
                "freeze-0",
                "12 s ago \u{b7} ivan \u{b7} 840 ms \u{b7} network",
            ),
        ],
    );
    // Who is heard, one row each.
    for (user, row) in [
        (2, ["IceTroll", "16210", "4", "6", "1", "80 ms"]),
        (4, ["ivan", "14987", "11", "14", "3", "100 ms"]),
        (5, ["Sara", "9120", "2", "3", "0", "80 ms"]),
        (6, ["Maks", "7894", "2", "2", "0", "60 ms"]),
    ] {
        let id = format!("diagnostics-overlay-voice-{user}");
        for (key, value) in ["name", "packets", "lost", "concealed", "late", "buffer"]
            .into_iter()
            .zip(row)
        {
            assert_eq!(shell.text(&format!("{id}-{key}")), value, "{id}-{key}");
        }
    }
    // The numbers of the voices stand in columns.
    let (first_x, _, first_width, _) = shell.bounds("diagnostics-overlay-voice-2-buffer");
    let (other_x, _, other_width, _) = shell.bounds("diagnostics-overlay-voice-6-buffer");
    assert!(close(first_x + first_width, other_x + other_width));
    // Every stream sent and received: whose and in what format, and
    // under them how it goes.
    assert_eq!(
        shell.text("diagnostics-overlay-stream-0-name"),
        "You \u{b7} screen"
    );
    assert_eq!(
        shell.text("diagnostics-overlay-stream-0-format"),
        "1080p AV1, NVENC"
    );
    assert_eq!(
        shell.text("diagnostics-overlay-stream-0-text"),
        "60 fps \u{b7} 5.8 Mbps \u{b7} queue 12 ms \u{b7} 26 dropped"
    );
    assert_eq!(
        shell.text("diagnostics-overlay-stream-1-name"),
        "ivan \u{b7} screen"
    );
    assert_eq!(
        shell.text("diagnostics-overlay-stream-1-text"),
        "60 fps \u{b7} 8.2 Mbps \u{b7} delay 34 ms \u{b7} 3 lost \u{b7} 1 freeze"
    );
    // Nothing of a stream is wider than the overlay: its lines end
    // inside it.
    let (overlay_x, _, overlay_width, _) = shell.bounds("diagnostics-overlay");
    for id in [
        "diagnostics-overlay-stream-0-format",
        "diagnostics-overlay-stream-0-text",
        "diagnostics-overlay-stream-1-format",
        "diagnostics-overlay-stream-1-text",
    ] {
        let (x, _, width, _) = shell.bounds(id);
        assert!(x + width <= overlay_x + overlay_width - 12.0 + 0.5, "{id}");
    }
    assert!(!shell.exists("diagnostics-overlay-stream-2"));
    for key in ["down", "up", "rtt", "loss"] {
        assert!(shell.exists(&format!(
            "diagnostics-overlay-graph-{key}-bar-{}",
            GRAPH_SAMPLES - 1
        )));
    }
}

#[test]
fn the_overlay_takes_no_press_but_on_its_close_button() {
    let mut shell = Harness::with(fixtures::glass_overlay(&Pictures::none()));
    // The members panel is under the overlay: a press on a member goes
    // through to it.
    let (member_x, member_y, member_width, member_height) = shell.bounds("member-1");
    let (x, y, width, height) = shell.bounds("diagnostics-overlay");
    let middle = (
        member_x + member_width / 2.0,
        member_y + member_height / 2.0,
    );
    assert!(
        middle.0 > x && middle.0 < x + width && middle.1 > y && middle.1 < y + height,
        "the member is under the overlay"
    );
    assert!(shell.model.snapshot().profile_card.is_none());
    shell.right_click("member-1");
    assert!(
        shell.model.snapshot().profile_card.is_some(),
        "the press went through the overlay"
    );
    assert!(shell.exists("diagnostics-overlay"), "and the overlay stays");

    // Its close button turns the switch of the App page off.
    let mut shell = Harness::with(fixtures::glass_overlay(&Pictures::none()));
    assert!(
        shell
            .model
            .snapshot()
            .app
            .is_on(AppSwitch::DiagnosticsOverlay)
    );
    shell.click("diagnostics-overlay-close");
    assert!(!shell.exists("diagnostics-overlay"));
    let state = shell.model.snapshot();
    assert!(!state.app.is_on(AppSwitch::DiagnosticsOverlay));
    assert!(state.diagnostics.overlay.is_none());
}

#[test]
fn the_switch_of_the_app_page_and_the_hotkey_show_and_hide_the_overlay() {
    // The page says what the switch does, and the Hotkeys page what the
    // hotkey does: both name the overlay.
    assert_eq!(AppSwitch::DiagnosticsOverlay.title(), "Show overlay");
    assert_eq!(
        AppSwitch::DiagnosticsOverlay.hint(),
        "Traffic, packet loss and freezes, live."
    );
    assert_eq!(
        HotkeyAction::DiagnosticsOverlay.title(),
        "Show diagnostics overlay"
    );

    let mut shell = Harness::settings(SettingsPage::AppAndNotifications);
    assert!(!shell.exists("diagnostics-overlay"));
    assert!(!shell.has_class("app-diagnostics-overlay", "on"));
    // The switch.
    shell.click("app-diagnostics-overlay");
    assert!(shell.has_class("app-diagnostics-overlay", "on"));
    assert!(shell.exists("diagnostics-overlay"));
    assert!(shell.model.snapshot().diagnostics.overlay.is_some());
    // The page stays usable under the overlay: the same switch, pressed
    // again, takes it away.
    shell.click("app-diagnostics-overlay");
    assert!(!shell.has_class("app-diagnostics-overlay", "on"));
    assert!(!shell.exists("diagnostics-overlay"));

    // The hotkey turns the same switch: what the shell sends for it.
    let hotkey = |shell: &mut Harness| {
        let on = shell.model.app().is_on(AppSwitch::DiagnosticsOverlay);
        shell
            .model
            .dispatch(Command::SetAppSwitch(AppSwitch::DiagnosticsOverlay, !on));
        shell.pass();
    };
    hotkey(&mut shell);
    assert!(shell.exists("diagnostics-overlay"));
    assert!(shell.has_class("app-diagnostics-overlay", "on"));
    // The overlay goes with every view.
    shell.model.dispatch(Command::ShowView(View::Home));
    shell.pass();
    assert!(shell.exists("diagnostics-overlay"));
    shell
        .model
        .dispatch(Command::ShowView(View::Party(fixtures::NIGHT_SHIFT)));
    shell.pass();
    assert!(shell.exists("diagnostics-overlay"));
    hotkey(&mut shell);
    assert!(!shell.exists("diagnostics-overlay"));
    assert!(
        !shell
            .model
            .snapshot()
            .app
            .is_on(AppSwitch::DiagnosticsOverlay)
    );
}

#[test]
fn the_overlay_and_a_card_are_on_show_together() {
    let mut state = fixtures::glass_stream(&Pictures::none());
    state.app.set(AppSwitch::DiagnosticsOverlay, true);
    let mut shell = Harness::with(state);
    // The fixture follows the switch with the first command.
    shell
        .model
        .dispatch(Command::SetAppSwitch(AppSwitch::DiagnosticsOverlay, true));
    shell.pass();
    assert!(shell.exists("stream-diagnostics"));
    assert!(shell.exists("diagnostics-overlay"));
    let state = shell.model.snapshot();
    assert!(state.diagnostics.stream.is_some() && state.diagnostics.overlay.is_some());
    // The card keeps its own close button under the overlay's layer.
    shell.model.dispatch(Command::SetStreamDiagnostics(false));
    shell.pass();
    assert!(!shell.exists("stream-diagnostics"));
    assert!(shell.exists("diagnostics-overlay"));
}
