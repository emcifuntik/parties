//! Headless tests of the interface's motion: a change of state is drawn in
//! steps, and ends exactly where a window without motion puts it.
//!
//! Each test drives two windows through the same clicks. The moving one
//! has a clock the test steps ([`Harness::moving`]): somewhere inside the
//! motion the thing that changes must be between where it was and where
//! it goes. The still one ([`Harness::with`], reduced motion) has it in
//! place at once, and that place is where the moving one comes to rest.
//! A window at rest runs nothing: it is not drawn again.

mod common;

use common::Harness;
use lurq::layout::quad::{Quad, QuadContent};
use parties_ui::{
    Command,
    fixtures::{self, Pictures},
    model::{PartySettingsPage, SettingsPage, ShellState},
};

/// Somewhere inside every motion of the interface, in milliseconds.
const INSIDE: u64 = 60;

/// Where the text that contains `needle` is drawn, and how large (its
/// scale): once for each time it is drawn.
fn drawn(shell: &mut Harness, needle: &str) -> Vec<(f32, f32, f32)> {
    shell
        .quads()
        .iter()
        .filter_map(|quad| match &quad.content {
            QuadContent::Text { text, .. } if text.contains(needle) => {
                Some((quad.x, quad.y, quad.transform.a))
            }
            _ => None,
        })
        .collect()
}

/// The one place the text that contains `needle` is drawn at.
fn place(shell: &mut Harness, needle: &str) -> (f32, f32, f32) {
    let found = drawn(shell, needle);
    assert_eq!(found.len(), 1, "{needle:?} is drawn once: {found:?}");
    found[0]
}

fn appearance() -> ShellState {
    fixtures::glass_settings(&Pictures::none(), SettingsPage::Appearance)
}

/// Where the knob of the switch in the row `id` is drawn: the left edge
/// of the one square the row draws.
fn knob(shell: &mut Harness, id: &str) -> f32 {
    let row = shell.bounds(id);
    let square = |quad: &&Quad| {
        quad.y >= row.1
            && quad.y + quad.height <= row.1 + row.3
            && quad.x >= row.0
            && quad.x + quad.width <= row.0 + row.2
            && (quad.width - quad.height).abs() < 0.01
            && matches!(quad.content, QuadContent::Rect { .. })
    };
    let quads = shell.quads();
    let squares: Vec<f32> = quads.iter().filter(square).map(|quad| quad.x).collect();
    assert_eq!(squares.len(), 1, "one knob in {id}: {squares:?}");
    squares[0]
}

fn between(value: f32, from: f32, to: f32) -> bool {
    let (low, high) = if from < to { (from, to) } else { (to, from) };
    value > low + 0.5 && value < high - 0.5
}

#[test]
fn a_switch_slides_to_where_a_still_one_stands() {
    const ROW: &str = "settings-reduce-transparency";
    let mut still = Harness::with(appearance());
    let off = knob(&mut still, ROW);
    still.click(ROW);
    let on = knob(&mut still, ROW);
    assert!(on > off + 10.0, "the knob crosses the track: {off} to {on}");

    let mut moving = Harness::moving(appearance());
    assert_eq!(knob(&mut moving, ROW), off);
    moving.click(ROW);
    // The state changed with the click; only the knob takes its time.
    assert!(moving.has_class(ROW, "on"));
    assert_eq!(knob(&mut moving, ROW), off, "it starts where it was");
    moving.advance(INSIDE);
    let inside = knob(&mut moving, ROW);
    assert!(between(inside, off, on), "{inside} between {off} and {on}");
    assert!(moving.tree.has_active_timeline());
    moving.settle();
    assert_eq!(knob(&mut moving, ROW), on);
    assert!(!moving.tree.has_active_timeline(), "at rest nothing runs");

    // And back, also when the click comes in the middle of the way.
    moving.click(ROW);
    moving.advance(INSIDE);
    moving.click(ROW);
    moving.advance(20);
    let turned = knob(&mut moving, ROW);
    assert!(between(turned, off, on), "it turns where it is: {turned}");
    moving.settle();
    assert_eq!(knob(&mut moving, ROW), on);
}

#[test]
fn the_members_panel_slides_and_the_chat_ends_where_it_stands_without_motion() {
    let mut still = Harness::new();
    let beside = still.bounds("chat-panel");
    let members = still.bounds("members-panel");
    still.click("chat-members");
    let alone = still.bounds("chat-panel");
    assert!(!still.exists("members-panel"));
    assert!(alone.2 > beside.2 + 200.0);

    let mut moving = Harness::moving(fixtures::glass_shell(&Pictures::none()));
    assert_eq!(moving.bounds("chat-panel"), beside);
    // The panel leaves: the chat grows into its place step by step.
    moving.click("chat-members");
    assert!(
        !moving.exists("members-panel"),
        "what leaves takes no input"
    );
    moving.advance(INSIDE);
    let growing = moving.bounds("chat-panel").2;
    assert!(between(growing, beside.2, alone.2), "{growing}");
    moving.settle();
    assert_eq!(moving.bounds("chat-panel"), alone);
    assert!(!moving.tree.has_active_timeline());

    // The panel comes back: it slides in from the edge of the window.
    moving.click("chat-members");
    assert!(moving.exists("members-panel"));
    moving.advance(INSIDE);
    let shrinking = moving.bounds("chat-panel").2;
    assert!(between(shrinking, beside.2, alone.2), "{shrinking}");
    assert!(moving.bounds("members-panel").0 > members.0);
    moving.settle();
    assert_eq!(moving.bounds("chat-panel"), beside);
    assert_eq!(moving.bounds("members-panel"), members);
    assert!(!moving.tree.has_active_timeline());
}

#[test]
fn a_dialog_grows_in_and_shrinks_out_over_a_window_that_stays() {
    const TITLE: &str = "Join a party";
    let mut still = Harness::home();
    still.click("home-join");
    let dialog = still.bounds("join-dialog");
    let title = place(&mut still, TITLE);
    assert_eq!(title.2, 1.0);

    let mut moving = Harness::moving(fixtures::glass_home(&Pictures::none()));
    moving.click("home-join");
    // The dialog is there and takes the keyboard from the first frame.
    assert_eq!(moving.bounds("join-dialog"), dialog);
    assert!(moving.exists("join-code-input"));
    let small = place(&mut moving, TITLE);
    assert!(small.2 < 1.0, "it starts smaller: {small:?}");
    moving.advance(INSIDE);
    let growing = place(&mut moving, TITLE);
    assert!(growing.2 > small.2 && growing.2 < 1.0, "{growing:?}");
    moving.settle();
    assert_eq!(place(&mut moving, TITLE), title);
    assert_eq!(moving.bounds("join-dialog"), dialog);
    assert!(!moving.tree.has_active_timeline());

    // It closes at once for the user, and is drawn a little longer.
    moving.model.dispatch(Command::CancelJoin);
    moving.pass();
    assert!(!moving.exists("join-dialog"));
    assert!(moving.model.snapshot().join.is_none());
    moving.advance(INSIDE);
    let leaving = place(&mut moving, TITLE);
    assert!(leaving.2 < 1.0, "it shrinks away: {leaving:?}");
    moving.settle();
    assert!(drawn(&mut moving, TITLE).is_empty());
    assert!(!moving.tree.has_active_timeline());
}

#[test]
fn a_notice_slides_in_and_the_ones_under_one_that_leaves_move_up() {
    const WORDS: &str = "Fingerprint copied";
    let mut still = Harness::home();
    still.model.dispatch(Command::CopyFingerprint);
    still.pass();
    let first = place(&mut still, WORDS);
    still.model.dispatch(Command::CopyFingerprint);
    still.pass();
    let both = drawn(&mut still, WORDS);
    assert_eq!(both.len(), 2);
    let second = both[1];
    assert!(second.1 > first.1 + 40.0);

    let mut moving = Harness::moving(fixtures::glass_home(&Pictures::none()));
    moving.model.dispatch(Command::CopyFingerprint);
    moving.pass();
    moving.advance(INSIDE);
    let arriving = place(&mut moving, WORDS);
    assert!(
        arriving.1 < first.1,
        "it comes down from above: {arriving:?}"
    );
    moving.settle();
    assert_eq!(place(&mut moving, WORDS), first);

    moving.model.dispatch(Command::CopyFingerprint);
    moving.pass();
    moving.settle();
    assert_eq!(drawn(&mut moving, WORDS), both);
    assert!(!moving.tree.has_active_timeline());

    // The upper one is sent away: the lower one moves up into its place.
    let upper = moving.model.snapshot().toasts[0].id;
    moving.model.dispatch(Command::DismissToast(upper));
    moving.pass();
    moving.advance(100);
    let lower = drawn(&mut moving, WORDS)
        .into_iter()
        .map(|found| found.1)
        .fold(f32::MIN, f32::max);
    assert!(between(lower, first.1, second.1), "on its way up: {lower}");
    moving.settle();
    assert_eq!(place(&mut moving, WORDS), first);
    assert!(!moving.tree.has_active_timeline());
}

#[test]
fn a_view_comes_in_over_the_one_that_fades_and_ends_where_it_stands_without_motion() {
    const HOME: &str = "Your parties";
    let mut still = Harness::new();
    still.click("switch-home");
    let heading = place(&mut still, HOME);

    let mut moving = Harness::moving(fixtures::glass_shell(&Pictures::none()));
    moving.click("switch-home");
    // The view changed with the click: what was there takes no input.
    assert!(moving.exists("home"));
    assert!(!moving.exists("chat-panel"));
    moving.advance(INSIDE);
    let rising = place(&mut moving, HOME);
    assert!(rising.1 > heading.1, "it rises into place: {rising:?}");
    moving.settle();
    assert_eq!(place(&mut moving, HOME), heading);
    assert!(!moving.tree.has_active_timeline());

    // A page of the settings the same.
    let mut still = Harness::settings(SettingsPage::Appearance);
    let voice = Command::ShowSettingsPage(SettingsPage::VoiceAndAudio);
    still.model.dispatch(voice.clone());
    still.pass();
    let page = still.bounds("voice-input-device");
    let mut moving = Harness::moving(appearance());
    moving.model.dispatch(voice);
    moving.pass();
    moving.advance(INSIDE);
    assert!(moving.tree.has_active_timeline());
    assert_eq!(moving.bounds("voice-input-device"), page);
    moving.settle();
    assert_eq!(moving.bounds("voice-input-device"), page);
    assert!(!moving.tree.has_active_timeline());
}

#[test]
fn a_message_that_comes_rises_into_its_place_and_the_ones_that_were_there_stand() {
    const NEW: &str = "a message sent just now";
    let mut still = Harness::new();
    still.model.draft_signal().set(NEW.to_owned());
    still.model.dispatch(Command::SendDraft);
    still.pass();
    let rest = place(&mut still, NEW);

    let mut moving = Harness::moving(fixtures::glass_shell(&Pictures::none()));
    moving.model.draft_signal().set(NEW.to_owned());
    moving.model.dispatch(Command::SendDraft);
    moving.pass();
    moving.advance(20);
    let rising = place(&mut moving, NEW);
    assert!(
        rising.1 > rest.1,
        "from a little lower: {rising:?} to {rest:?}"
    );
    moving.settle();
    assert_eq!(place(&mut moving, NEW), rest);
    assert!(!moving.tree.has_active_timeline());
}

#[test]
fn with_less_motion_everything_is_in_place_at_once() {
    const ROW: &str = "settings-reduce-transparency";
    // The switch of the Appearance page asks for it, and says so.
    let mut shell = Harness::moving(appearance());
    assert!(!shell.model.reduce_motion());
    assert!(!shell.has_class("settings-reduce-motion", "on"));
    shell.click("settings-reduce-motion");
    assert!(shell.model.reduce_motion());
    assert!(shell.model.snapshot().reduce_motion);
    assert!(shell.has_class("settings-reduce-motion", "on"));
    shell.settle();

    // From then on the knob of a switch is where it goes with the click.
    let off = knob(&mut shell, ROW);
    shell.click(ROW);
    let on = knob(&mut shell, ROW);
    assert!(on > off + 10.0, "at once: {off} to {on}");

    // The same from the start, for a window that opens with the setting.
    let mut state = fixtures::glass_shell(&Pictures::none());
    state.reduce_motion = true;
    let mut shell = Harness::moving(state);
    let beside = shell.bounds("chat-panel").2;
    shell.click("chat-members");
    let alone = shell.bounds("chat-panel").2;
    assert!(alone > beside + 200.0, "the panel is gone at once");
    shell.click("chat-members");
    assert_eq!(shell.bounds("chat-panel").2, beside);
    // A dialog still fades, where it stands: it does not grow.
    shell.model.dispatch(Command::JoinWithCode);
    shell.pass();
    assert_eq!(place(&mut shell, "Join a party").2, 1.0);
    shell.settle();
    assert!(!shell.tree.has_active_timeline());
}

#[test]
fn a_window_at_rest_runs_nothing() {
    let pictures = Pictures::none();
    let mut windows = vec![
        ("the chat", fixtures::glass_shell(&pictures)),
        ("Home", fixtures::glass_home(&pictures)),
        ("the room", fixtures::glass_room(&pictures)),
        ("the stream", fixtures::glass_stream(&pictures)),
        ("the join dialog", fixtures::glass_join(&pictures)),
    ];
    for page in SettingsPage::ALL {
        windows.push((
            "a page of the settings",
            fixtures::glass_settings(&pictures, page),
        ));
    }
    for page in PartySettingsPage::ALL {
        windows.push((
            "a page of the party's settings",
            fixtures::glass_party_settings(&pictures, page),
        ));
    }
    for (name, state) in windows {
        // `moving` lets what the window opens with come to rest.
        let shell = Harness::moving(state);
        assert!(
            !shell.tree.has_active_timeline(),
            "{name} is drawn again and again"
        );
    }
}
