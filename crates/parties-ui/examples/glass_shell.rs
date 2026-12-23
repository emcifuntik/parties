//! Opens the main window of the Glass design on fixture data.
//!
//! ```text
//! cargo run -p parties-ui --example glass_shell --target-dir target/parties-ui
//! cargo run -p parties-ui --example glass_shell --target-dir target/parties-ui -- --capture target/ui-shots/glass_shell.png
//! ```
//!
//! Options:
//!
//! - `--capture <path>`: save the composed window to a PNG and exit.
//! - `--view home|settings|party|room|stream|join|trust|key-changed`: the view the window starts on (the
//!   party with its chat when omitted; `room` is the party with the voice
//!   room in the middle panel, `stream` the same while a stream is watched, `join` Home with the join
//!   dialog over it, `trust` and `key-changed` Home with the two forms of the check of a party's key).
//!   More views of streams: `share` (the share dialog), `camera-menu` (the menu a camera is turned on from),
//!   `stream-camera` (a watched screen with the camera of its owner in a
//!   corner), `popped-out` (the room while its stream is in a window of
//!   its own), `pop-out` (what that window draws, as the whole of this
//!   one: 480 x 270 unless `--size` says otherwise) and `stream-previews`
//!   (the room with three streams nobody opened, whose tiles show preview
//!   pictures of 16:9, 32:9 and 9:16).
//! - `--page <name>`: the page Settings is on: profile, keys,
//!   voice-and-audio, video-and-sharing, hotkeys, app-and-notifications,
//!   appearance or storage. It implies `--view settings`.
//! - `--parties <n>`: Home with that many saved parties (the four of the design, then made-up ones),
//!   to see the list with many: 7, 12, 40. It implies `--view home`.
//! - `--party-page <name>`: open the settings of the party on a page:
//!   overview, channels, roles, members, join-codes, bans or audit-log, each
//!   as its frame of the design draws it.
//! - `--menu stream|presence`: start with that menu open above the voice block.
//! - `--open party-menu|channel-menu|profile|create-room|create-channel|rename|join-code-ask|join-code|kick`:
//!   start with the menu of the party or of a channel open, with the card of a member, or with one of the small
//!   dialogs: a new voice room, a new text channel, a new name for a room, the join code, the question before a kick.
//! - `--open join`: start with the join dialog open and its field empty,
//!   as the button of Home's "Add a party" opens it (with `--view home`).
//! - `--open diagnostics|share-diagnostics|overlay`: start with the diagnostics on show, on made-up numbers:
//!   the card of the stream the user watches (ivan's screen), the card of the user's own screen share over
//!   the tiles of the room, or the overlay that shows the session as a whole. The overlay goes with any view.
//! - `--open updates-<state>`: a client with an updater, in a state of `fixtures::app::show_updates`.
//! - `--record <dir>`: record frames of the window into `<dir>` and
//!   exit: `frame-00.png` and so on, and `sheet.png`, all of them side by
//!   side in the order they were drawn, with a bar under each that says
//!   how far into the recording it is. This is how a movement is looked
//!   at: what `--act` does starts it, and the frames follow at even steps
//!   of the animations' time, however long a frame takes to save.
//! - `--frames <n>`: how many frames a recording has (12 when omitted).
//! - `--every <ms>`: the animations' time between two frames (20).
//! - `--act "<step> <step> ..."`: what happens before a recording, in
//!   order: `click:<id>`, `hover:<id>`, `down:<id>` and `up` (a press that
//!   is held), `move:<x>,<y>` (logical pixels), `leave` (the pointer
//!   leaves the window), `key:<name>`, `wait:<ms>`, `open:<what>` (as
//!   `--open`), `toast` (a notice) and `freeze`. The animations' clock
//!   stops at `freeze`, or else before the last step: the recording
//!   begins with what the steps after it start.
//! - `--crop <id>[:<margin>]` or `--crop <x>,<y>,<width>,<height>`: record
//!   only the element with that id and so many logical pixels around it
//!   (24 when omitted), as it lies when the clock stops, or that area.
//! - `--tile <px>`: how wide a frame is on the sheet (480 at most when
//!   omitted).
//! - `--reduce-motion`: start with "Reduce motion" on.
//! - `--long-names`: the longest names a party admits everywhere a name is
//!   drawn, in Latin and Cyrillic (`fixtures::with_long_names`).
//! - `--names "<name>|<name>|..."`: other names for the voice rooms and
//!   then the text channels of the party, to see how a script is drawn.
//! - `--light <name>`: Night, Ember, Smoke, Ocean, Dusk, Rose, Honey or Moss.
//! - `--profile`: print the timings of every presented frame, and a summary
//!   at exit (with the GPU time of the frames, where the renderer measures
//!   it). An idle window prints nothing: it does not redraw.
//! - `--size <width>x<height>`: the window's size in logical pixels
//!   (1440x900 when omitted).
//! - `--position <x>,<y>`: where the window opens, in screen coordinates.
//!   Use it to put a capture run on a monitor nobody is looking at.
//! - `--seconds <n>`: close the window after `n` seconds.
//! - `--exercise`: send a command every 250 ms (mute, channel, light), to
//!   measure frames that change something.
//! - `--sweep`: move the pointer in a loop over the message list, the
//!   members, the channels and a menu that is open, to measure frames that
//!   hover changes ask for. The loop polls while it runs, so use it to
//!   measure frames, not idleness.
//! - `--no-blur`: draw the glass without its backdrop blur (the menus are
//!   then opaque), to measure what the blur costs.
//! - `--renderer wgpu|dx12`: wgpu, which the application uses and is the
//!   default, or lurq's own Direct3D 12 renderer (Windows only).
//!
//! The capture is in physical pixels: on a display scaled to 150% the
//! 1440 x 900 window gives a 2160 x 1350 picture. To capture at 100% on such
//! a display, start the example with the environment variable
//! `__COMPAT_LAYER=DpiUnaware` (Windows only).

use std::{
    path::PathBuf,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use lurq::{
    app::{
        ScreenshotRegion, Tree,
        component::Component,
        ctx::{Ctx, Interval, Timeout},
        events::MouseButton,
        profiler::{RecordingOptions, SampleData},
        window::WindowHandle,
        winit_shell::WinitWindow,
    },
    node::Element,
};
use parties_ui::{
    Command, PopOut, Shell, ShellModel,
    commands::AdminCommand,
    components::pop_out::PopOutProps,
    fixtures::{self, CHANNEL_CLIPS, CHANNEL_GENERAL, MESSAGE_SARA, Pictures, ROOM_LATE_NIGHT},
    model::{
        AdminChannel, AppSwitch, ListField, PartySettingsPage, SettingsPage, StreamSource, UserId,
        VoiceBlockMenu,
    },
    theme::LightId,
    window,
};

/// The earliest moment of a capture: the window has been shown and laid out.
const CAPTURE_AFTER: Duration = Duration::from_millis(700);
/// How long the frames that show the decoded pictures get before the capture.
const CAPTURE_SETTLE: Duration = Duration::from_millis(400);
/// How often the harness checks where the capture stands.
const CAPTURE_POLL: Duration = Duration::from_millis(100);
/// How often `--exercise` sends a command.
const EXERCISE_EVERY: Duration = Duration::from_millis(250);
/// How fast `--sweep` moves the pointer, in logical pixels a second: a quick
/// flick, which crosses a list row in about one frame.
const SWEEP_SPEED: f32 = 2400.0;
/// How often `--sweep` reports a pointer position, as a 250 Hz mouse does.
const SWEEP_EVERY: Duration = Duration::from_millis(4);

#[derive(Clone, PartialEq)]
struct HarnessProps {
    model: ShellModel,
    capture: Option<PathBuf>,
    close_after: Option<Duration>,
    exercise: bool,
    /// Draw what the window of a popped-out stream draws, in place of the
    /// shell.
    pop_out: bool,
    /// Where a recording finds the window, to ask it for its frames.
    window: Option<WindowSlot>,
}

/// The window of the harness, for what runs outside its components: the
/// recorder asks it for frames from the loop's tick.
#[derive(Clone, Default)]
struct WindowSlot(Arc<Mutex<Option<WindowHandle>>>);

impl PartialEq for WindowSlot {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

impl WindowSlot {
    fn get(&self) -> Option<WindowHandle> {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    fn set(&self, window: WindowHandle) {
        *self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(window);
    }
}

/// Where a `--capture` run stands.
#[derive(Clone, Copy)]
enum CaptureStage {
    /// Waiting for the first frames and for the pictures to decode.
    Settling,
    /// Every picture is decoded; waiting for the frames that show them.
    Decoded(Instant),
    /// The capture was requested; waiting for the file.
    Requested,
}

/// Wraps the shell with what a run without a human needs: a capture of the
/// frame, a time limit, and commands sent on a timer.
struct Harness {
    _timeouts: Vec<Timeout>,
    _intervals: Vec<Interval>,
    /// Whether the window of a popped-out stream was asked for.
    pop_out_open: std::sync::atomic::AtomicBool,
}

impl Component for Harness {
    type Props = HarnessProps;

    fn create(ctx: &mut Ctx) -> Self {
        let props = ctx.props::<HarnessProps>().clone();
        let mut timeouts = Vec::new();
        let mut intervals = Vec::new();
        if let Some(slot) = &props.window {
            slot.set(ctx.window());
        }

        if let Some(path) = props.capture {
            // Pictures decode on worker threads. Capture once none is
            // pending and the frames that show them have been drawn, then
            // close when the file is there.
            let window = ctx.window();
            // The window opens without the keyboard, and lets go of a key
            // that `--open updates-held` holds: it is held again then.
            let (model, held) = (props.model.clone(), props.model.features_key_held());
            let started = Instant::now();
            let stage = Mutex::new(CaptureStage::Settling);
            let poll = ctx.create_interval(CAPTURE_POLL, move || {
                let mut stage = stage
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                match *stage {
                    CaptureStage::Settling => {
                        let decoded = lurq::images::wait_for_decoded_images(Duration::ZERO);
                        if decoded && started.elapsed() >= CAPTURE_AFTER {
                            model.hold_features_key(held);
                            *stage = CaptureStage::Decoded(Instant::now());
                        }
                    }
                    CaptureStage::Decoded(at) => {
                        if at.elapsed() >= CAPTURE_SETTLE {
                            window.screenshot(path.clone());
                            *stage = CaptureStage::Requested;
                        }
                    }
                    CaptureStage::Requested => {
                        if std::fs::metadata(&path).is_ok_and(|file| file.len() > 0) {
                            window.close();
                        }
                    }
                }
            });
            poll.start();
            intervals.push(poll);
        }

        if let Some(after) = props.close_after {
            let window = ctx.window();
            let close = ctx.create_timeout(after, move || window.close());
            close.start();
            timeouts.push(close);
        }

        if props.exercise {
            let model = props.model.clone();
            let step = Mutex::new(0_u32);
            let exercise = ctx.create_interval(EXERCISE_EVERY, move || {
                let mut step = step
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                model.dispatch(match *step % 4 {
                    0 => Command::ToggleMute,
                    1 => Command::SelectChannel(CHANNEL_GENERAL),
                    2 => Command::SelectChannel(CHANNEL_CLIPS),
                    _ => Command::CycleLight,
                });
                *step += 1;
            });
            exercise.start();
            intervals.push(exercise);
        }

        Self {
            _timeouts: timeouts,
            _intervals: intervals,
            pop_out_open: std::sync::atomic::AtomicBool::new(false),
        }
    }

    fn render(&self, ctx: &mut Ctx) -> impl Into<Element> {
        let props = ctx.props::<HarnessProps>().clone();
        if props.pop_out {
            return ctx.mount::<PopOut>(PopOutProps::plain(props.model));
        }
        // A stream that is popped out gets its window; nothing here keeps
        // that in the proportions of the stream.
        window::follow_pop_out(ctx, &props.model, None, &self.pop_out_open);
        ctx.mount::<Shell>(props.model)
    }
}

/// One straight run of the pointer, in logical pixels, named by the part of
/// the window it crosses.
struct Run {
    over: &'static str,
    from: (f32, f32),
    to: (f32, f32),
}

impl Run {
    fn length(&self) -> f32 {
        (self.to.0 - self.from.0).hypot(self.to.1 - self.from.1)
    }
}

/// The pointer's loop of `--sweep`: where it is at any moment after the
/// window opened.
struct Sweep {
    started: Instant,
    last_move: Option<Instant>,
    /// The part of the window the pointer was last over, to name each once.
    over: Option<&'static str>,
}

impl Sweep {
    fn new() -> Self {
        Self {
            started: Instant::now(),
            last_move: None,
            over: None,
        }
    }

    /// The loop as it lies in the window now. `None` until the window is
    /// laid out.
    fn runs(tree: &mut Tree) -> Option<Vec<Run>> {
        let mut bounds = |id: &str| tree.get_element_by_id_mut(id)?.bounds();
        let messages = bounds("messages")?;
        let members = bounds("members-panel");
        let left = bounds("left-panel")?;
        let (top, bottom) = (messages.y + 8.0, messages.y + messages.height - 8.0);
        // Down the pictures, up the attachments (through the file card's
        // download button, 384 px in), down the right edge.
        let columns = [
            (60.0, top, bottom),
            (384.0, bottom, top),
            (messages.width - 60.0, top, bottom),
        ];
        let mut runs: Vec<Run> = columns
            .into_iter()
            .map(|(column, from, to)| Run {
                over: "the message list",
                from: (messages.x + column, from),
                to: (messages.x + column, to),
            })
            .collect();
        // Down the middle of each side panel: every row, and a menu that is
        // open above the voice block.
        for (over, panel) in [("the members", members), ("the channels", Some(left))] {
            let Some(panel) = panel else { continue };
            let x = panel.x + panel.width / 2.0;
            runs.push(Run {
                over,
                from: (x, panel.y + 8.0),
                to: (x, panel.y + panel.height - 8.0),
            });
        }
        Some(runs)
    }

    /// Moves the pointer to where the loop is now.
    fn tick(&mut self, tree: &mut Tree) {
        let now = Instant::now();
        if self
            .last_move
            .is_some_and(|last| now.duration_since(last) < SWEEP_EVERY)
        {
            return;
        }
        let Some(runs) = Self::runs(tree) else { return };
        self.last_move = Some(now);
        // The pointer jumps from the end of a run to the start of the next.
        let total: f32 = runs.iter().map(Run::length).sum();
        if total <= 0.0 {
            return;
        }
        let mut along = (self.started.elapsed().as_secs_f32() * SWEEP_SPEED) % total;
        for run in runs {
            let length = run.length();
            if along > length {
                along -= length;
                continue;
            }
            if self.over != Some(run.over) {
                self.over = Some(run.over);
                println!(
                    "sweep at {:>7.1} ms: the pointer is over {}",
                    millis(self.started.elapsed()),
                    run.over
                );
            }
            let t = if length > 0.0 { along / length } else { 0.0 };
            // The tree takes the pointer in physical pixels, as the window
            // system gives it.
            let scale = tree.scale_factor();
            tree.mouse_move(
                (run.from.0 + (run.to.0 - run.from.0) * t) * scale,
                (run.from.1 + (run.to.1 - run.from.1) * t) * scale,
            );
            return;
        }
    }
}

/// One step of `--act`.
#[derive(Clone, Debug)]
enum Act {
    Click(String),
    Hover(String),
    Down(String),
    Up,
    Move(f32, f32),
    Leave,
    Key(String),
    Wait(Duration),
    Open(String),
    Toast,
    Freeze,
}

impl Act {
    fn parse(step: &str) -> Self {
        let (name, value) = step.split_once(':').unwrap_or((step, ""));
        let needs = |what: &str| {
            if value.is_empty() {
                usage(&format!("--act {name} needs {what}: {name}:<{what}>"));
            }
            value.to_owned()
        };
        match name {
            "click" => Self::Click(needs("id")),
            "hover" => Self::Hover(needs("id")),
            "down" => Self::Down(needs("id")),
            "up" => Self::Up,
            "move" => {
                let place = needs("x,y");
                let parsed = place
                    .split_once(',')
                    .and_then(|(x, y)| Some((x.trim().parse().ok()?, y.trim().parse().ok()?)));
                match parsed {
                    Some((x, y)) => Self::Move(x, y),
                    None => usage("--act move takes a place: move:<x>,<y>"),
                }
            }
            "leave" => Self::Leave,
            "key" => Self::Key(needs("name")),
            "wait" => match needs("ms").parse() {
                Ok(millis) => Self::Wait(Duration::from_millis(millis)),
                Err(_) => usage("--act wait takes milliseconds: wait:<ms>"),
            },
            "open" => Self::Open(needs("what")),
            "toast" => Self::Toast,
            "freeze" => Self::Freeze,
            other => usage(&format!(
                "unknown step {other}: use click:<id>, hover:<id>, down:<id>, up, move:<x>,<y>, leave, key:<name>, wait:<ms>, open:<what>, toast or freeze"
            )),
        }
    }
}

/// What `--crop` names.
#[derive(Clone, Debug)]
enum Crop {
    Around(String, f32),
    Area(ScreenshotRegion),
}

/// What `--record` and its companions ask for.
#[derive(Clone)]
struct Recording {
    dir: PathBuf,
    frames: usize,
    every: Duration,
    acts: Vec<Act>,
    crop: Option<Crop>,
    tile: Option<u32>,
}

/// How long a step of `--act` gets to be drawn before the next one.
const ACT_SETTLE: Duration = Duration::from_millis(350);
/// The same once the clock of the animations stands: a few turns of the
/// loop, in which what the step started is rendered.
const FROZEN_SETTLE: Duration = Duration::from_millis(120);
/// How long a recording gets on top of what its steps wait for. A window
/// that is never drawn (its screen is off, the driver lost the device)
/// writes no frame: the recording then ends with an error, it does not
/// stay.
const RECORD_LIMIT: Duration = Duration::from_secs(45);
/// The space between the frames of a sheet, the height of the bar under
/// each, and the colours of the sheet, of a bar and of its filled part.
const SHEET_GAP: u32 = 8;
const SHEET_BAR: u32 = 4;
const SHEET_PAPER: [u8; 4] = [40, 40, 46, 255];
const SHEET_BAR_EMPTY: [u8; 4] = [70, 70, 78, 255];
const SHEET_BAR_FILLED: [u8; 4] = [143, 220, 255, 255];
/// The widest a sheet gets, in pixels: more frames make more rows.
const SHEET_WIDTH: u32 = 2400;

/// Where a recording stands.
enum RecordStage {
    /// Waiting for the first frames and for the pictures to decode.
    Settling,
    /// The step at this index runs when its time has come.
    Acting(usize, Instant),
    /// The frame at this index; whether it was asked for.
    Shooting(usize, bool),
    /// Every frame was asked for; the sheet is made once the last is read.
    Composing(Instant),
    Done,
}

/// Records what `--act` starts, from the loop's tick: there the tree takes
/// the pointer and the animations' clock.
struct Recorder {
    recording: Recording,
    model: ShellModel,
    window: WindowSlot,
    started: Instant,
    stage: RecordStage,
    /// The moment the animations' clock stopped at.
    frozen: Option<Instant>,
    region: Option<ScreenshotRegion>,
    /// Where the steps left the pointer, in physical pixels.
    pointer: Option<(f32, f32)>,
}

impl Recorder {
    fn new(recording: Recording, model: ShellModel, window: WindowSlot) -> Self {
        let waits: Duration = recording
            .acts
            .iter()
            .map(|act| match act {
                Act::Wait(wait) => *wait,
                _ => ACT_SETTLE,
            })
            .sum();
        std::thread::spawn(move || {
            std::thread::sleep(RECORD_LIMIT + waits);
            eprintln!("--record: the window drew no frame to record in time");
            std::process::exit(2);
        });
        Self {
            recording,
            model,
            window,
            started: Instant::now(),
            stage: RecordStage::Settling,
            frozen: None,
            region: None,
            pointer: None,
        }
    }

    fn frame_path(&self, frame: usize) -> PathBuf {
        self.recording.dir.join(format!("frame-{frame:02}.png"))
    }

    /// The step the clock stops before: `freeze`, or the last one.
    fn freeze_at(&self) -> usize {
        let acts = &self.recording.acts;
        acts.iter()
            .position(|act| matches!(act, Act::Freeze))
            .unwrap_or(acts.len().saturating_sub(1))
    }

    fn center(tree: &mut Tree, id: &str) -> (f32, f32) {
        let Some(bounds) = tree
            .get_element_by_id_mut(id)
            .and_then(|element| element.bounds())
        else {
            eprintln!("--act: the window has no element with the id {id}");
            std::process::exit(1);
        };
        // The tree takes the pointer in physical pixels.
        let scale = tree.scale_factor();
        (
            (bounds.x + bounds.width / 2.0) * scale,
            (bounds.y + bounds.height / 2.0) * scale,
        )
    }

    fn run(&mut self, tree: &mut Tree, act: &Act) {
        match act {
            Act::Click(id) | Act::Hover(id) | Act::Down(id) => {
                let (x, y) = Self::center(tree, id);
                self.pointer = Some((x, y));
                tree.mouse_move(x, y);
                if !matches!(act, Act::Hover(_)) {
                    tree.mouse_down(x, y, MouseButton::Left);
                }
                if matches!(act, Act::Click(_)) {
                    tree.mouse_up(x, y, MouseButton::Left);
                }
            }
            Act::Up => {
                if let Some((x, y)) = self.pointer {
                    tree.mouse_up(x, y, MouseButton::Left);
                }
            }
            Act::Move(x, y) => {
                let scale = tree.scale_factor();
                self.pointer = Some((x * scale, y * scale));
                tree.mouse_move(x * scale, y * scale);
            }
            Act::Leave => {
                self.pointer = None;
                tree.mouse_leave_window();
            }
            Act::Key(name) => {
                tree.key_down(name.clone(), name.clone(), false, false, false);
                tree.key_up(name.clone(), name.clone(), false, false, false);
            }
            Act::Open(what) => open_at_start(&self.model, what),
            Act::Toast => self.model.dispatch(Command::CopyFingerprint),
            Act::Wait(_) | Act::Freeze => {}
        }
        tree.request_redraw();
    }

    /// The area `--crop` names, as the window is laid out now.
    fn crop(&self, tree: &mut Tree) -> Option<ScreenshotRegion> {
        match self.recording.crop.as_ref()? {
            Crop::Area(region) => Some(*region),
            Crop::Around(id, margin) => {
                let bounds = tree.get_element_by_id_mut(id)?.bounds()?;
                Some(ScreenshotRegion {
                    x: (bounds.x - margin).max(0.0),
                    y: (bounds.y - margin).max(0.0),
                    width: bounds.width + margin * 2.0,
                    height: bounds.height + margin * 2.0,
                })
            }
        }
    }

    fn tick(&mut self, tree: &mut Tree) {
        let now = Instant::now();
        match self.stage {
            RecordStage::Settling => {
                let decoded = lurq::images::wait_for_decoded_images(Duration::ZERO);
                if decoded && self.started.elapsed() >= CAPTURE_AFTER + CAPTURE_SETTLE {
                    self.stage = RecordStage::Acting(0, now);
                }
            }
            RecordStage::Acting(next, due) => {
                if now < due {
                    return;
                }
                if next == self.freeze_at() && self.frozen.is_none() {
                    // From here on the animations are drawn at the times
                    // the frames ask for.
                    self.frozen = Some(now);
                    tree.set_animation_clock(Some(now));
                    self.region = self.crop(tree);
                }
                let Some(act) = self.recording.acts.get(next).cloned() else {
                    if self.frozen.is_none() {
                        self.frozen = Some(now);
                        tree.set_animation_clock(Some(now));
                    }
                    // What a step brought on show is found now.
                    if self.region.is_none() {
                        self.region = self.crop(tree);
                        if self.region.is_none() && self.recording.crop.is_some() {
                            eprintln!("--crop: the window has no such element");
                            std::process::exit(1);
                        }
                    }
                    self.stage = RecordStage::Shooting(0, false);
                    return;
                };
                self.run(tree, &act);
                let settle = match act {
                    Act::Wait(wait) => wait,
                    _ if self.frozen.is_some() => FROZEN_SETTLE,
                    _ => ACT_SETTLE,
                };
                self.stage = RecordStage::Acting(next + 1, now + settle);
            }
            RecordStage::Shooting(frame, asked) => {
                let path = self.frame_path(frame);
                if !asked {
                    let Some(window) = self.window.get() else {
                        return;
                    };
                    let step = u32::try_from(frame).unwrap_or(u32::MAX);
                    let at = self.frozen.unwrap_or(now) + self.recording.every * step;
                    tree.set_animation_clock(Some(at));
                    tree.request_redraw();
                    match self.region {
                        Some(region) => window.screenshot_region(path, region),
                        None => window.screenshot(path),
                    }
                    self.stage = RecordStage::Shooting(frame, true);
                } else if std::fs::metadata(&path).is_ok_and(|file| file.len() > 0) {
                    self.stage = if frame + 1 < self.recording.frames {
                        RecordStage::Shooting(frame + 1, false)
                    } else {
                        RecordStage::Composing(now)
                    };
                }
            }
            RecordStage::Composing(since) => {
                // A frame that is still being written does not decode yet.
                if since.elapsed() < CAPTURE_POLL {
                    return;
                }
                match self.sheet() {
                    Ok(sheet) => {
                        println!(
                            "recorded {} frames, {} ms of the animations apart: {}",
                            self.recording.frames,
                            self.recording.every.as_millis(),
                            sheet.display()
                        );
                        if let Some(region) = self.region {
                            println!(
                                "the area recorded: {},{},{},{}",
                                region.x, region.y, region.width, region.height
                            );
                        }
                    }
                    Err(error) if since.elapsed() < Duration::from_secs(5) => {
                        let _ = error;
                        self.stage = RecordStage::Composing(since);
                        return;
                    }
                    Err(error) => {
                        eprintln!("the sheet could not be made: {error}");
                        std::process::exit(1);
                    }
                }
                tree.set_animation_clock(None);
                self.stage = RecordStage::Done;
                if let Some(window) = self.window.get() {
                    window.close();
                }
            }
            RecordStage::Done => {}
        }
    }

    /// Lays the frames out side by side, row after row, each with a bar
    /// under it that is filled as far as the recording has come.
    fn sheet(&self) -> Result<PathBuf, image::ImageError> {
        let count = self.recording.frames;
        let mut frames = Vec::with_capacity(count);
        for frame in 0..count {
            frames.push(image::open(self.frame_path(frame))?.into_rgba8());
        }
        let Some(first) = frames.first() else {
            return Ok(self.recording.dir.clone());
        };
        let tile_width = self
            .recording
            .tile
            .unwrap_or_else(|| first.width().min(480))
            .max(1);
        let tile_height = (first.height() * tile_width).div_ceil(first.width()).max(1);
        let count = u32::try_from(count).unwrap_or(u32::MAX);
        let columns = ((SHEET_WIDTH - SHEET_GAP) / (tile_width + SHEET_GAP)).clamp(1, count);
        let rows = count.div_ceil(columns);
        let cell = (tile_width + SHEET_GAP, tile_height + SHEET_BAR + SHEET_GAP);
        let mut sheet = image::RgbaImage::from_pixel(
            columns * cell.0 + SHEET_GAP,
            rows * cell.1 + SHEET_GAP,
            image::Rgba(SHEET_PAPER),
        );
        for (index, frame) in (0_u32..).zip(&frames) {
            let (x, y) = (
                SHEET_GAP + (index % columns) * cell.0,
                SHEET_GAP + (index / columns) * cell.1,
            );
            let tile = if frame.width() == tile_width {
                frame.clone()
            } else {
                image::imageops::resize(
                    frame,
                    tile_width,
                    tile_height,
                    image::imageops::FilterType::Triangle,
                )
            };
            // Over the paper as it would be over a window: a frame of a
            // window that is see-through keeps its own colours.
            image::imageops::replace(&mut sheet, &tile, i64::from(x), i64::from(y));
            let filled = if count > 1 {
                tile_width * index / (count - 1)
            } else {
                tile_width
            };
            for bar_x in 0..tile_width {
                let color = if bar_x < filled.max(1) {
                    SHEET_BAR_FILLED
                } else {
                    SHEET_BAR_EMPTY
                };
                for bar_y in 0..SHEET_BAR {
                    sheet.put_pixel(x + bar_x, y + tile_height + bar_y, image::Rgba(color));
                }
            }
        }
        let path = self.recording.dir.join("sheet.png");
        sheet.save(&path)?;
        Ok(path)
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Renderer {
    Wgpu,
    Dx12,
}

/// Makes `tree` draw with lurq's own Direct3D 12 renderer.
#[cfg(windows)]
fn use_dx12(tree: &mut Tree) {
    tree.set_render_engine_factory(|| Box::new(lurq::app::dx12_render::Dx12RenderEngine::new()));
}

/// Only Windows has that renderer; `parse_options` refuses it elsewhere.
#[cfg(not(windows))]
fn use_dx12(_tree: &mut Tree) {}

/// The view `--view` names.
#[derive(Clone, Copy, PartialEq, Eq)]
enum StartView {
    Home,
    Settings,
    Party,
    Room,
    Stream,
    Join,
    Trust,
    KeyChanged,
    PartySettings,
    Notices,
    Share,
    CameraMenu,
    StreamCamera,
    PoppedOut,
    PopOut,
    Streams,
    StreamPreviews,
    Welcome,
    Restore,
    Backup,
}

struct Options {
    capture: Option<PathBuf>,
    view: StartView,
    page: SettingsPage,
    /// How many saved parties Home lists; `None` is the four of the design.
    parties: Option<usize>,
    party_page: PartySettingsPage,
    menu: Option<VoiceBlockMenu>,
    open: Option<String>,
    light: LightId,
    profile: bool,
    close_after: Option<Duration>,
    exercise: bool,
    sweep: bool,
    backdrop_blur: bool,
    renderer: Renderer,
    size: Option<(u32, u32)>,
    position: Option<(i32, i32)>,
    record: Option<PathBuf>,
    frames: usize,
    every: Duration,
    acts: Vec<Act>,
    crop: Option<Crop>,
    tile: Option<u32>,
    reduce_motion: bool,
    long_names: bool,
    /// Names for the rooms and channels of the party, in place of the
    /// fixture's.
    names: Vec<String>,
}

fn usage(problem: &str) -> ! {
    eprintln!("{problem}");
    eprintln!(
        "usage: glass_shell [--capture <path>] [--view home|settings|party|room|stream|join|trust|key-changed] [--page <settings page>] [--parties <n>] [--party-page <party settings page>] [--menu \
         stream|presence] [--light <name>] [--profile] [--seconds <n>] [--exercise] [--sweep] [--no-blur] \
         [--renderer wgpu|dx12] [--size <width>x<height>] [--position <x>,<y>] [--reduce-motion] [--long-names] [--names \"<name>|...\"] \
         [--record <dir> [--frames <n>] [--every <ms>] [--act \"<step> ...\"] [--crop <id>[:<margin>]|<x>,<y>,<w>,<h>] [--tile <px>]]"
    );
    std::process::exit(2);
}

fn parse_options() -> Options {
    let mut options = Options {
        capture: None,
        view: StartView::Party,
        page: SettingsPage::default(),
        parties: None,
        party_page: PartySettingsPage::default(),
        menu: None,
        open: None,
        light: LightId::Night,
        profile: false,
        close_after: None,
        exercise: false,
        sweep: false,
        backdrop_blur: true,
        renderer: Renderer::Wgpu,
        size: None,
        position: None,
        record: None,
        frames: 12,
        every: Duration::from_millis(20),
        acts: Vec::new(),
        crop: None,
        tile: None,
        reduce_motion: false,
        long_names: false,
        names: Vec::new(),
    };
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        let mut value = |name: &str| {
            args.next()
                .unwrap_or_else(|| usage(&format!("{name} needs a value")))
        };
        match arg.as_str() {
            "--capture" => options.capture = Some(PathBuf::from(value("--capture"))),
            "--record" => options.record = Some(PathBuf::from(value("--record"))),
            "--frames" => match value("--frames").parse() {
                Ok(frames) if frames > 0 => options.frames = frames,
                _ => usage("--frames takes a number of frames"),
            },
            "--every" => match value("--every").parse() {
                Ok(millis) => options.every = Duration::from_millis(millis),
                Err(_) => usage("--every takes milliseconds"),
            },
            "--act" => {
                let steps = value("--act");
                options
                    .acts
                    .extend(steps.split_whitespace().map(Act::parse));
            }
            "--crop" => {
                let named = value("--crop");
                let numbers: Vec<f32> = named
                    .split(',')
                    .filter_map(|number| number.trim().parse().ok())
                    .collect();
                options.crop = Some(match numbers[..] {
                    [x, y, width, height] if named.split(',').count() == 4 => {
                        Crop::Area(ScreenshotRegion {
                            x,
                            y,
                            width,
                            height,
                        })
                    }
                    _ => match named.split_once(':') {
                        Some((id, margin)) => match margin.parse() {
                            Ok(margin) => Crop::Around(id.to_owned(), margin),
                            Err(_) => usage("--crop takes <id>:<margin> with a number of pixels"),
                        },
                        None => Crop::Around(named, 24.0),
                    },
                });
            }
            "--tile" => match value("--tile").parse() {
                Ok(tile) if tile > 0 => options.tile = Some(tile),
                _ => usage("--tile takes a width in pixels"),
            },
            "--reduce-motion" => options.reduce_motion = true,
            "--long-names" => options.long_names = true,
            "--names" => {
                options.names = value("--names").split('|').map(str::to_owned).collect();
            }
            "--view" => {
                options.view = match value("--view").as_str() {
                    "home" => StartView::Home,
                    "settings" => StartView::Settings,
                    "party" => StartView::Party,
                    "room" => StartView::Room,
                    "stream" => StartView::Stream,
                    "join" => StartView::Join,
                    "trust" => StartView::Trust,
                    "key-changed" => StartView::KeyChanged,
                    "notices" => StartView::Notices,
                    "share" => StartView::Share,
                    "camera-menu" => StartView::CameraMenu,
                    "stream-camera" => StartView::StreamCamera,
                    "popped-out" => StartView::PoppedOut,
                    "pop-out" => StartView::PopOut,
                    "streams" => StartView::Streams,
                    "stream-previews" => StartView::StreamPreviews,
                    "welcome" => StartView::Welcome,
                    "restore" => StartView::Restore,
                    "backup" => StartView::Backup,
                    other => usage(&format!(
                        "unknown view {other}: use home, settings, party, room, stream, stream-camera, stream-previews, popped-out, pop-out, share, camera-menu, join, trust or key-changed"
                    )),
                };
            }
            "--page" => {
                let name = value("--page");
                options.page = SettingsPage::ALL
                    .into_iter()
                    .find(|page| page.slug() == name)
                    .unwrap_or_else(|| usage(&format!("unknown settings page {name}")));
                options.view = StartView::Settings;
            }
            "--parties" => {
                let count: usize = value("--parties")
                    .parse()
                    .ok()
                    .filter(|count| *count <= 1000)
                    .unwrap_or_else(|| usage("--parties takes a number up to 1000"));
                options.parties = Some(count);
                options.view = StartView::Home;
            }
            "--party-page" => {
                let name = value("--party-page");
                options.party_page = PartySettingsPage::ALL
                    .into_iter()
                    .find(|page| page.slug() == name)
                    .unwrap_or_else(|| usage(&format!("unknown party settings page {name}")));
                options.view = StartView::PartySettings;
            }
            "--menu" => {
                options.menu = Some(match value("--menu").as_str() {
                    "stream" => VoiceBlockMenu::Stream,
                    "presence" => VoiceBlockMenu::Presence,
                    other => usage(&format!("unknown menu {other}: use stream or presence")),
                });
            }
            "--open" => options.open = Some(value("--open")),
            "--light" => {
                let name = value("--light");
                options.light = LightId::from_name(&name)
                    .unwrap_or_else(|| usage(&format!("unknown light {name}")));
            }
            "--profile" => options.profile = true,
            "--position" => {
                let text = value("--position");
                options.position = text
                    .split_once(',')
                    .and_then(|(x, y)| Some((x.trim().parse().ok()?, y.trim().parse().ok()?)))
                    .or_else(|| usage("--position takes <x>,<y>"));
            }
            "--seconds" => {
                let seconds: u64 = value("--seconds")
                    .parse()
                    .unwrap_or_else(|_| usage("--seconds takes whole seconds"));
                options.close_after = Some(Duration::from_secs(seconds));
            }
            "--exercise" => options.exercise = true,
            "--sweep" => options.sweep = true,
            "--no-blur" => options.backdrop_blur = false,
            "--renderer" => {
                options.renderer = match value("--renderer").as_str() {
                    "wgpu" => Renderer::Wgpu,
                    "dx12" if cfg!(windows) => Renderer::Dx12,
                    "dx12" => usage("the dx12 renderer is for Windows only"),
                    other => usage(&format!("unknown renderer {other}: use wgpu or dx12")),
                };
            }
            "--size" => {
                let size = value("--size");
                options.size = size
                    .split_once('x')
                    .and_then(|(width, height)| Some((width.parse().ok()?, height.parse().ok()?)))
                    .or_else(|| usage("--size takes <width>x<height>, for example 1020x640"));
            }
            other => usage(&format!("unknown option {other}")),
        }
    }
    options
}

/// What `--profile` collects from the frames the window presented.
///
/// A frame's time has two parts: the work (layout, building the draw list,
/// encoding and submitting it) and the wait (acquiring the swap chain image
/// and presenting, which block on the compositor and the display).
#[derive(Default)]
struct FrameStats {
    frames: u32,
    /// The first frame, which creates the GPU device and compiles shaders.
    first_work: Duration,
    /// Work of each frame after the first.
    work: Vec<Duration>,
    wait: Duration,
    draw_calls: usize,
}

fn millis(duration: Duration) -> f64 {
    duration.as_secs_f64() * 1000.0
}

/// Mean, median and worst of `times`, in milliseconds; zeros when empty.
fn spread(times: &mut [Duration]) -> (f64, f64, f64) {
    times.sort_unstable();
    let (Some(median), Some(worst)) = (times.get(times.len() / 2), times.last()) else {
        return (0.0, 0.0, 0.0);
    };
    let total: Duration = times.iter().sum();
    (
        millis(total) / times.len() as f64,
        millis(*median),
        millis(*worst),
    )
}

/// Opens what `--open` names, the way a person would: with commands.
fn open_at_start(model: &ShellModel, what: &str) {
    let typed = |name: &str| model.prompt_name_signal().set(name.to_owned());
    match what {
        "party-menu" => model.dispatch(Command::TogglePartyMenu),
        "create-room" => {
            model.dispatch(Command::AskCreateChannel { voice: true });
            typed("Strategy");
        }
        "create-channel" => {
            model.dispatch(Command::AskCreateChannel { voice: false });
            typed("strategy-notes");
        }
        "rename" => model.dispatch(Command::AskRenameChannel(AdminChannel::Voice(
            ROOM_LATE_NIGHT,
        ))),
        // The dialog that asks about a new code, and the code it made.
        "join-code-ask" => model.dispatch(Command::CreatePartyJoinCode),
        "join-code" => {
            model.dispatch(Command::CreatePartyJoinCode);
            model.dispatch(Command::AcceptPrompt);
        }
        "profile" => model.dispatch(Command::ToggleProfileCard(UserId(2))),
        "channel-menu" => model.dispatch(Command::OpenChannelMenu(AdminChannel::Voice(
            ROOM_LATE_NIGHT,
        ))),
        "kick" => model.dispatch(Command::Admin(AdminCommand::KickMember(UserId(5)))),
        // The join dialog as Home's button opens it: its field empty.
        "join" => model.dispatch(Command::JoinWithCode),
        "crop" => {
            model.dispatch(Command::ChangePicture);
            model.crop_zoom_signal().set(160);
            model.crop_center_signal().set((0.5, 0.45));
        }
        "phrase" => model.dispatch(Command::ShowRecoveryPhrase),
        // The link of the code the Join codes page just created.
        "qr" => model.dispatch(Command::Admin(AdminCommand::ShowJoinQr)),
        "list" => model.dispatch(Command::OpenList(ListField::InputDevice)),
        "pick-holder" => model.dispatch(Command::Admin(AdminCommand::AddRoleHolder)),
        "pick-roles" => model.dispatch(Command::Admin(AdminCommand::ChangeMemberRoles(UserId(4)))),
        "nickname" => model.dispatch(Command::Admin(AdminCommand::ChangeMemberNickname(UserId(
            4,
        )))),
        "message-menu" => model.dispatch(Command::OpenMessageMenu(MESSAGE_SARA)),
        "pinned" => model.dispatch(Command::TogglePinned),
        "search" => {
            model.dispatch(Command::ToggleSearch);
            model.chat_search_signal().set("the".to_owned());
            model.dispatch(Command::RunSearch);
        }
        // The composer answering a message, with two files attached.
        "reply" => {
            model.dispatch(Command::ReplyTo(MESSAGE_SARA));
            model.dispatch(Command::AttachFile);
            model.dispatch(Command::AttachFile);
            model
                .draft_signal()
                .set("Both are in the pins now".to_owned());
        }
        // The card of the stream the user watches: ivan's screen.
        "diagnostics" => {
            model.dispatch(Command::WatchStream(UserId(4), StreamSource::Screen));
            model.dispatch(Command::SetStreamDiagnostics(true));
        }
        // The card of the user's own screen share, over the tiles.
        "share-diagnostics" => {
            let mut now = model.snapshot();
            fixtures::diagnostics::open_share(&mut now);
            model.apply(now);
        }
        // The overlay, as the switch of the App page and the hotkey show it.
        "overlay" => model.dispatch(Command::SetAppSwitch(AppSwitch::DiagnosticsOverlay, true)),
        // "key-unlock", "key-pin" and the others: a dialog about a key.
        key if key.starts_with("key-") => {
            let name = &key["key-".len()..];
            match fixtures::glass_key_dialog(&Pictures::none(), name) {
                Some(state) => {
                    let mut now = model.snapshot();
                    now.key_dialog = state.key_dialog;
                    model.apply(now);
                }
                None => usage(&format!("unknown dialog about a key: {name}")),
            }
        }
        other if fixtures::app::show_updates(model, other) => {}
        other => usage(&format!(
            "unknown --open {other}: use party-menu, channel-menu, profile, create-room, create-channel, rename, join-code-ask, join-code, kick, join, crop, phrase, qr, list, pick-holder, pick-roles, nickname, message-menu, pinned, search, reply, diagnostics, share-diagnostics, overlay or key-<name>"
        )),
    }
}

fn main() {
    let options = parse_options();

    // The design's pictures are files Pencil generated into the repository's
    // `images/` folder. Without them the fixture falls back to monograms.
    let images = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../images");
    let pictures = Pictures::from_dir(images);
    let mut state = match options.view {
        StartView::Home => match options.parties {
            Some(count) => fixtures::glass_home_with(&pictures, count),
            None => fixtures::glass_home(&pictures),
        },
        StartView::Settings => fixtures::glass_settings(&pictures, options.page),
        StartView::Party => fixtures::glass_shell(&pictures),
        StartView::Room => fixtures::glass_room(&pictures),
        StartView::Stream => fixtures::glass_stream(&pictures),
        StartView::Join => fixtures::glass_join(&pictures),
        StartView::Trust => fixtures::glass_trust(&pictures),
        StartView::KeyChanged => fixtures::glass_key_changed(&pictures),
        StartView::Notices => fixtures::glass_notices(&pictures),
        StartView::Share => fixtures::glass_share(&pictures),
        StartView::CameraMenu => fixtures::glass_camera_menu(&pictures),
        StartView::StreamCamera => fixtures::glass_stream_camera(&pictures),
        StartView::PoppedOut | StartView::PopOut => fixtures::glass_pop_out(&pictures),
        StartView::Streams => fixtures::glass_streams(&pictures),
        StartView::StreamPreviews => fixtures::glass_stream_previews(&pictures),
        StartView::Welcome => fixtures::glass_welcome(&pictures),
        StartView::Restore => fixtures::glass_restore(&pictures),
        StartView::Backup => fixtures::glass_backup(&pictures),
        StartView::PartySettings => fixtures::glass_party_settings(&pictures, options.party_page),
    };
    if options.long_names {
        state = fixtures::with_long_names(state);
    }
    state.light = options.light;
    state.open_menu = options.menu;
    state.backdrop_blur = options.backdrop_blur;
    state.reduce_motion = options.reduce_motion;
    // The rooms first, then the channels, as the list shows them.
    let mut names = options.names.iter();
    for (room, name) in state.voice_rooms.iter_mut().zip(names.by_ref()) {
        room.name.clone_from(name);
    }
    for (channel, name) in state.text_channels.iter_mut().zip(names) {
        channel.name.clone_from(name);
    }
    let model = ShellModel::new(state);
    if let Some(open) = &options.open {
        open_at_start(&model, open);
    }

    if let Some(path) = &options.capture {
        // The harness waits for this file to appear.
        let _ = std::fs::remove_file(path);
    }
    let recording = options.record.as_ref().map(|dir| {
        // The recorder waits for each frame's file to appear.
        let _ = std::fs::remove_dir_all(dir);
        if let Err(error) = std::fs::create_dir_all(dir) {
            usage(&format!(
                "--record: {} cannot be made: {error}",
                dir.display()
            ));
        }
        Recording {
            dir: dir.clone(),
            frames: options.frames,
            every: options.every,
            acts: options.acts.clone(),
            crop: options.crop.clone(),
            tile: options.tile,
        }
    });
    let window_slot = recording.as_ref().map(|_| WindowSlot::default());

    let mut app = window::app();
    let mut tree = window::tree();
    if options.renderer == Renderer::Dx12 {
        use_dx12(&mut tree);
    }
    // A recording of lurq's profiler has the GPU time of the frames, which
    // arrives a frame or more after each of them.
    let profile_recording = options.profile.then(|| {
        let profiling = tree.profiling_handle();
        let session = profiling
            .start_recording(RecordingOptions::default())
            .map(|started| started.id);
        (profiling, session)
    });
    tree.mount_root::<Harness>(
        &mut app,
        HarnessProps {
            model: model.clone(),
            capture: options.capture.clone(),
            close_after: options.close_after,
            exercise: options.exercise,
            pop_out: options.view == StartView::PopOut,
            window: window_slot.clone(),
        },
    );

    // As the client's own window opens: complete, with no way in to play.
    let opens_at = options
        .size
        .or((options.view == StartView::PopOut).then_some((480, 270)));
    window::open_complete(&mut tree, &mut app, opens_at);

    let mut shell = window::frameless(WinitWindow::new(app, tree));
    if options.view == StartView::PopOut {
        // The size a first window of a stream has.
        shell = shell.with_min_size(240, 135).with_size(480, 270);
    }
    if let Some((width, height)) = options.size {
        shell = shell.with_size(width, height);
    }
    if let Some((x, y)) = options.position {
        shell = shell.with_position(x, y);
    }
    let mut shell = shell
        // A run that ends by itself should not take the keyboard from whoever
        // is working.
        .with_start_without_focus(
            options.capture.is_some() || options.close_after.is_some() || recording.is_some(),
        );
    if options.sweep {
        let mut sweep = Sweep::new();
        shell = shell.on_tick(move |tree, _since_last| sweep.tick(tree));
    }
    if let (Some(recording), Some(slot)) = (recording, window_slot) {
        let mut recorder = Recorder::new(recording, model, slot);
        shell = shell.on_tick(move |tree, _since_last| recorder.tick(tree));
    }

    let stats = Arc::new(Mutex::new(FrameStats::default()));
    if options.profile {
        let stats = stats.clone();
        let started = Instant::now();
        shell = shell.on_paint(move |tree, _since_last, report| {
            let profile = tree.last_profile();
            let wait = profile.render.acquire + profile.render.present;
            let work = profile.total.saturating_sub(wait);
            let reasons: Vec<&str> = report.reasons.names().collect();
            println!(
                "frame at {:>7.1} ms: work {:>6.2} ms (layout {:.2}{}, draw list {:.2}, glyphs {:.2}, encode {:.2}, submit {:.2}), wait {:>6.2} ms, {} draw calls, {} quads, {} glyphs, because {}",
                millis(started.elapsed()),
                millis(work),
                millis(profile.layout),
                if profile.layout_recalculated { "" } else { " cached" },
                millis(profile.quad_resolve),
                millis(profile.glyph_rasterize),
                millis(profile.render.encode),
                millis(profile.render.submit),
                millis(wait),
                profile.render.draw_calls,
                profile.quad_count,
                profile.glyph_count,
                if reasons.is_empty() {
                    "nothing".to_owned()
                } else {
                    reasons.join("+")
                },
            );
            let mut stats = stats.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            if stats.frames == 0 {
                stats.first_work = work;
            } else {
                stats.work.push(work);
            }
            stats.frames += 1;
            stats.wait += wait;
            stats.draw_calls = stats.draw_calls.max(profile.render.draw_calls);
        });
    }

    shell.run();

    if options.profile {
        let mut stats = stats
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let (mean, median, worst) = spread(&mut stats.work);
        println!(
            "{} frames. First frame: {:.1} ms of work. After it: mean {mean:.2} ms, median {median:.2} ms, worst {worst:.2} ms of work per frame; mean wait for the display {:.1} ms; at most {} draw calls.",
            stats.frames,
            millis(stats.first_work),
            millis(stats.wait) / f64::from(stats.frames.max(1)),
            stats.draw_calls,
        );
    }

    if let Some((profiling, session)) = profile_recording {
        match session.and_then(|id| profiling.end(id)) {
            Ok(report) => {
                // The first frame is left out here too.
                let mut gpu: Vec<Duration> = report
                    .samples
                    .iter()
                    .filter_map(|sample| match &sample.data {
                        SampleData::Pass(pass) if pass.rendered => Some(pass.gpu),
                        _ => None,
                    })
                    .skip(1)
                    .flatten()
                    .map(|timing| timing.total())
                    .collect();
                let availability = report.build.gpu_timestamps;
                if gpu.is_empty() {
                    println!(
                        "GPU time: not measured ({}).",
                        availability
                            .reason
                            .unwrap_or("no frame's result arrived before the window closed")
                    );
                } else {
                    let frames = gpu.len();
                    let (mean, median, worst) = spread(&mut gpu);
                    println!(
                        "GPU time of {frames} frames after the first ({}): mean {mean:.2} ms, median {median:.2} ms, worst {worst:.2} ms.",
                        availability.adapter_backend.unwrap_or("unknown backend"),
                    );
                }
            }
            Err(error) => println!("GPU time: the profiler gave no report ({error})."),
        }
    }
}
