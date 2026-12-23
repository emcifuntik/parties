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
use lurq::{
    app::events::ScrollPhase,
    layout::quad::{Quad, QuadContent},
};
use parties_ui::{
    Command,
    fixtures::{self, Pictures},
    model::{AppSwitch, PartySettingsPage, SettingsPage, ShellState, UserId},
};
#[cfg(feature = "window")]
use parties_ui::{Shell, ShellModel, components::pop_out::PopOutProps, theme, window};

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

/// The toolkit moves what the wheel of a mouse turns: the switch reaches it
/// too, and lets go of it again.
#[test]
fn with_less_motion_the_wheel_goes_where_it_goes_at_once() {
    let turned = |reduce: bool| {
        let mut state = fixtures::glass_home_with(&Pictures::none(), 40);
        state.reduce_motion = reduce;
        let mut shell = Harness::moving(state);
        let (x, y, width, height) = shell.bounds("home-parties-list");
        let before = shell.bounds("party-1").1;
        shell.tree.wheel(
            x + width / 2.0,
            y + height / 2.0,
            0.0,
            -120.0,
            ScrollPhase::Scroll,
        );
        shell.pass();
        (shell, before)
    };
    let (mut still, before) = turned(true);
    assert_eq!(still.bounds("party-1").1, before - 120.0, "at once");
    let (mut moving, before) = turned(false);
    assert!(moving.bounds("party-1").1 > before - 120.0, "on its way");

    still.model.dispatch(Command::SetReduceMotion(false));
    still.pass();
    assert!(!still.app.theme().reduced_motion());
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

/// How many times the text that contains `needle` is drawn.
fn times(shell: &mut Harness, needle: &str) -> usize {
    drawn(shell, needle).len()
}

/// The colour the first text `needle` is drawn in (the panels are drawn
/// from the left), as its red, green and blue.
fn colour(shell: &mut Harness, needle: &str) -> (u8, u8, u8) {
    let found: Vec<(u8, u8, u8)> = shell
        .quads()
        .iter()
        .filter_map(|quad| match &quad.content {
            QuadContent::Text { text, style, .. } if text == needle => {
                Some((style.color.r(), style.color.g(), style.color.b()))
            }
            _ => None,
        })
        .collect();
    assert!(!found.is_empty(), "{needle:?} is drawn");
    found[0]
}

#[test]
fn a_permission_switch_slides_also_when_its_row_gains_a_mark() {
    // The row of a permission that differs from what is saved shows
    // "Changed" before its switch: the switch is the same element with
    // the mark and without it, and slides.
    const ROW: &str = "role-perm-connect";
    let roles = || fixtures::glass_party_settings(&Pictures::none(), PartySettingsPage::Roles);
    let mut still = Harness::with(roles());
    let before = knob(&mut still, ROW);
    still.click(ROW);
    let after = knob(&mut still, ROW);
    assert!((after - before).abs() > 10.0, "the knob crosses the track");

    let mut moving = Harness::moving(roles());
    moving.click(ROW);
    assert_eq!(knob(&mut moving, ROW), before, "it starts where it was");
    moving.advance(INSIDE);
    let inside = knob(&mut moving, ROW);
    assert!(
        between(inside, before, after),
        "{inside} between {before} and {after}"
    );
    moving.settle();
    assert_eq!(knob(&mut moving, ROW), after);
    assert!(!moving.tree.has_active_timeline());
}

#[test]
fn the_middle_panel_keeps_what_leaves_while_the_room_comes_in() {
    const CHAT: &str = "Welcome, Nadia";
    const ROOM: &str = "Listening";
    let mut moving = Harness::moving(fixtures::glass_shell(&Pictures::none()));
    assert_eq!((times(&mut moving, CHAT), times(&mut moving, ROOM)), (1, 0));
    let panel = moving.bounds("chat-panel");
    moving.model.dispatch(Command::ShowRoom);
    moving.pass();
    // The panel is the room's with the command; the chat is still drawn
    // on its way out, under the room on its way in.
    assert_eq!(moving.bounds("room-panel"), panel);
    moving.advance(INSIDE);
    assert_eq!((times(&mut moving, CHAT), times(&mut moving, ROOM)), (1, 1));
    assert!(moving.tree.has_active_timeline());
    moving.settle();
    assert_eq!((times(&mut moving, CHAT), times(&mut moving, ROOM)), (0, 1));
    assert!(!moving.tree.has_active_timeline());
}

#[test]
fn a_step_of_the_first_run_comes_in_over_the_one_before_it() {
    const FIRST: &str = "Your identity is a key";
    const RESTORE: &str = "Restore your identity";
    let mut still = Harness::with(fixtures::glass_welcome(&Pictures::none()));
    still.click("create-restore");
    let heading = place(&mut still, RESTORE);

    let mut moving = Harness::moving(fixtures::glass_welcome(&Pictures::none()));
    moving.click("create-restore");
    moving.advance(INSIDE);
    assert_eq!(times(&mut moving, FIRST), 1, "the first step is leaving");
    let rising = place(&mut moving, RESTORE);
    assert!(rising.1 > heading.1, "it rises into place: {rising:?}");
    moving.settle();
    assert_eq!(times(&mut moving, FIRST), 0);
    assert_eq!(place(&mut moving, RESTORE), heading);
    assert!(!moving.tree.has_active_timeline());
}

#[test]
fn the_overlay_comes_in_and_leaves_with_a_movement() {
    const TITLE: &str = "diagnostics-overlay-title";
    let mut moving = Harness::moving(fixtures::glass_overlay(&Pictures::none()));
    let rest = moving.bounds(TITLE);
    let close = Command::SetAppSwitch(AppSwitch::DiagnosticsOverlay, false);
    moving.model.dispatch(close);
    moving.pass();
    moving.advance(INSIDE);
    // Closed with the command, and drawn while it leaves.
    assert!(moving.tree.has_active_timeline());
    assert_eq!(times(&mut moving, "Diagnostics"), 1);
    moving.settle();
    assert_eq!(times(&mut moving, "Diagnostics"), 0);
    assert!(!moving.tree.has_active_timeline());

    let open = Command::SetAppSwitch(AppSwitch::DiagnosticsOverlay, true);
    moving.model.dispatch(open);
    moving.pass();
    moving.advance(INSIDE);
    assert!(moving.tree.has_active_timeline());
    moving.settle();
    assert_eq!(moving.bounds(TITLE), rest);
    assert!(!moving.tree.has_active_timeline());
}

/// A time at which a row that leaves a list is giving its place back.
const ROW_CLOSING: u64 = 240;

#[test]
fn a_member_who_leaves_a_list_gives_the_place_back_in_steps() {
    // From the room in the channel list, and from the members panel: the
    // rows below move up as the row fades, and end where a window without
    // motion has them.
    let start = fixtures::glass_room(&Pictures::none());
    let (mut room, mut panel) = (start.clone(), start.clone());
    let gone = UserId(2);
    room.voice_rooms[0].members.retain(|one| one.user != gone);
    panel.members.groups[1]
        .members
        .retain(|one| one.user != gone);
    for (below, gone) in [("room-2", room), ("member-3", panel)] {
        let mut still = Harness::with(start.clone());
        let before = still.bounds(below).1;
        still.model.apply(gone.clone());
        still.pass();
        let after = still.bounds(below).1;
        assert!(before - after > 20.0, "{below}: {before} to {after}");

        let mut moving = Harness::moving(start.clone());
        assert_eq!(moving.bounds(below).1, before);
        moving.model.apply(gone);
        moving.pass();
        // The row fades in its place first: nothing under it moved yet.
        moving.advance(INSIDE);
        assert_eq!(moving.bounds(below).1, before);
        moving.advance(ROW_CLOSING - INSIDE);
        let inside = moving.bounds(below).1;
        assert!(between(inside, before, after), "{below}: {inside}");
        moving.settle();
        assert_eq!(moving.bounds(below).1, after);
        assert!(!moving.tree.has_active_timeline());
    }
}

#[test]
fn a_text_blends_to_the_colour_of_its_new_state() {
    // The channel that stops being the current one: its name goes from
    // the colour of what is chosen to the colour of the rest.
    const NAME: &str = "clips-and-links";
    let mut still = Harness::with(fixtures::glass_shell(&Pictures::none()));
    let chosen = colour(&mut still, NAME);

    let mut moving = Harness::moving(fixtures::glass_shell(&Pictures::none()));
    assert_eq!(colour(&mut moving, NAME), chosen);
    moving.click("channel-3");
    moving.advance(INSIDE);
    let inside = colour(&mut moving, NAME);
    moving.settle();
    let rest = colour(&mut moving, NAME);
    assert!(rest.0 < chosen.0, "dimmer at rest: {chosen:?} to {rest:?}");
    assert!(
        inside.0 < chosen.0 && inside.0 > rest.0,
        "{inside:?} between {chosen:?} and {rest:?}"
    );
    assert!(!moving.tree.has_active_timeline());
}

// The tree of a window of its own is the desktop window's.
#[cfg(feature = "window")]
#[test]
fn a_window_opens_complete() {
    // What the window does before it is shown (`window::open_complete`):
    // after it nothing is on its way in, and everything is where a window
    // at rest has it.
    const HOME: &str = "Your parties";
    let mut still = Harness::with(fixtures::glass_home(&Pictures::none()));
    let heading = place(&mut still, HOME);

    let mut app = lurq::app::App::new();
    theme::install(&mut app);
    app.theme().set_reduced_motion(Some(false));
    let mut tree = window::tree();
    let model = ShellModel::new(fixtures::glass_home(&Pictures::none()));
    tree.mount_root::<Shell>(&mut app, model);
    window::open_complete(&mut tree, &mut app, None);
    // The first frame the window draws, at the wall clock.
    tree.pass_headless(&mut app);
    assert!(!tree.has_active_timeline(), "nothing is on its way in");
    let layout = tree.last_layout().expect("a pass was made");
    let found: Vec<(f32, f32, f32)> = tree
        .resolve_quads(layout)
        .iter()
        .filter_map(|quad| match &quad.content {
            QuadContent::Text { text, .. } if text.contains(HOME) => {
                Some((quad.x, quad.y, quad.opacity))
            }
            _ => None,
        })
        .collect();
    assert_eq!(found, vec![(heading.0, heading.1, 1.0)]);
}

// The tree of a window of its own is the desktop window's.
#[cfg(feature = "window")]
#[test]
fn the_window_of_a_popped_out_stream_opens_complete() {
    // What the shell mounts into the tree of that window before the window
    // is made (`window::mount_pop_out`): laid out at the size it opens
    // with, and nothing on its way in at its first frame.
    let mut app = lurq::app::App::new();
    theme::install(&mut app);
    app.theme().set_reduced_motion(Some(false));
    let mut tree = window::tree();
    let model = ShellModel::new(fixtures::glass_pop_out(&Pictures::none()));
    window::mount_pop_out(&mut app, &mut tree, PopOutProps::plain(model), (480, 270));
    // The first frame the window draws, at the wall clock.
    tree.pass_headless(&mut app);
    assert!(!tree.has_active_timeline(), "nothing is on its way in");
    let root = tree
        .get_element_by_id_mut("pop-out")
        .and_then(|root| root.bounds())
        .expect("the root is laid out");
    assert_eq!((root.width, root.height), (480.0, 270.0));
}
