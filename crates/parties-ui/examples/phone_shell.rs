//! Opens the application of the phone on fixture data, in a window with the
//! size and the safe area of a phone. The window never takes the focus.
//!
//! ```text
//! cargo run -p parties-ui --example phone_shell -- --position -1200,80 --capture target/ui-shots/phone
//! ```
//!
//! Options:
//!
//! - `--position <x>,<y>`: where the window opens, in screen coordinates.
//!   It has to be said, so that no window lands on the monitor somebody
//!   works at because it was forgotten.
//! - `--capture <folder>`: go through the views one after another in the one
//!   window, save each as `<folder>/<view>.png` and exit. It prints which
//!   pictures it wrote. A view that is not in front in time, or not any more
//!   once its picture is there, gets no picture, and the run ends with an
//!   error; so does one that takes too long as a whole (about 5 seconds a
//!   view).
//! - `--view <name>[,<name>...]`: only these views, in this order. Parts of
//!   all of them can run side by side, each in a window of its own.
//!   `parties`, `no-parties`, `room`, `channels` and `you` are the tabs,
//!   `party` the page of a party with the voice strip under it, `muted` the
//!   same with the microphone off, `no-room` the rooms to go into,
//!   `connection-lost` a party that was lost, `party-menu`, `join-code`,
//!   `join-code-made` and `question` the sheets, `notice` a short notice.
//!   `room-stream` is the room with streams nobody watches, `room-watching`
//!   with one that is watched, `watching-filled` that one over the whole
//!   phone, and `watching-turned` the same after the window was turned on its
//!   side. `going-in` is the room somebody is on the way into, with the line
//!   that says so, `going-in-strip` a party with the same on the strip,
//!   `going-in-elsewhere` with a room of another party, and
//!   `going-in-writing` a channel where a message is begun meanwhile;
//!   `unheard`, `unheard-strip`, `unheard-filled` over a stream and
//!   `unheard-writing` are those of somebody nobody hears in the room.
//!   `chat` is a channel, `chat-writing` the same with a message begun
//!   over the space a keyboard takes (nothing draws the keyboard),
//!   `chat-sheet` with the sheet of a message, `chat-empty` a channel nobody
//!   wrote in, and `chat-files-coming` one whose files the user chose and that
//!   are not here yet. `picture` is a picture of a message at its full size,
//!   `picture-of-several` the second of four, `picture-loading` one that is on
//!   its way over its small copy, `picture-not-loaded` one that did not come,
//!   `picture-saving` one that is being saved, and `picture-turned` the first
//!   after the window was turned on its side. `members` are those of a party
//!   and `member` the sheet of one, `member-music` that of somebody whose music
//!   the user hears, and `member-music-muted` the same once it is muted; `keys`,
//!   `voice` and `appearance` are pages of the tab `you`. The pages of the whole window are `join`, just opened and
//!   over the space of the keyboard, `join-found` with the party of its code,
//!   `trust` and `key-changed` about the key of a party, and `first-start`,
//!   `backup` and `restore` of the first run.
//! - `--size <width>x<height>`: the window in logical pixels (390x844 when
//!   omitted).
//! - `--safe-area <top>x<bottom>`: what the system covers at the upper and
//!   the lower edge (47x34 when omitted). On its side the phone keeps the
//!   upper one at both sides.
//!
//! The mouse is a finger ([`App::emulate`]). A picture is in physical
//! pixels, and its corners are square.

use std::{
    path::{Path, PathBuf},
    sync::{Arc, Mutex, PoisonError},
    time::{Duration, Instant},
};

use lurq::{
    app::{
        App, Device, Tree, component::Component, ctx::Ctx, events::MouseButton,
        window::WindowHandle, winit_shell::WinitWindow,
    },
    images::StreamingImage,
    node::Element,
};
use parties_ui::{
    PhoneShell, ShellModel,
    fixtures::Pictures,
    model::{StreamSource, UserId},
    theme,
    view_model::StreamSurface,
    window,
};

/// These two are shared with the example of the desktop.
#[path = "shared/capture.rs"]
mod capture;
#[path = "shared/drawing.rs"]
mod drawing;
#[path = "phone_shell/held.rs"]
mod held;
#[path = "phone_shell/viewer.rs"]
mod viewer;
#[path = "phone_shell/views.rs"]
mod views;

use capture::{CAPTURE_POLL, Capture, WindowSlot, center};
use held::{Held, Pose};
use views::View;

/// What a run that takes pictures has for the window to open, for each view and
/// for each of its presses: whatever it has, it ends after the sum. A picture
/// alone takes 1.2 seconds, and beside a build a view took up to 3.5.
const TO_OPEN: Duration = Duration::from_secs(5);
const FOR_A_VIEW: Duration = Duration::from_millis(3500);
const FOR_A_PRESS: Duration = Duration::from_millis(1000);

/// How long the window may take to come to what is waited for. A page that
/// came hears no press for less than half a second.
const PATIENCE: Duration = Duration::from_secs(4);

/// How long what is pressed has to stand first: the toolkit gives nobody the
/// pages while it moves them, and does not say when it is done. The slowest of
/// it takes 320 ms.
const STILL: Duration = Duration::from_millis(450);

/// How many frames show what was asked for: one is drawn while it is asked.
const DRAWN: u64 = 2;

/// How long a run with `views` may take.
fn limit(views: &[View]) -> Duration {
    let presses: usize = views.iter().map(|view| view.presses().len()).sum();
    TO_OPEN + FOR_A_VIEW * views.len() as u32 + FOR_A_PRESS * presses as u32
}

/// What the watched screen shows: a picture as a decoder gives the window
/// one, lighter from the left to the right.
fn live_picture() -> StreamSurface {
    let (width, height) = (320_u32, 180_u32);
    let line = (0..width).map(|x| (40 + x / 2) as u8).collect::<Vec<_>>();
    let mut picture = line.repeat(height as usize);
    // Its colours, which are none.
    picture.resize(picture.len() * 3 / 2, 128);
    StreamSurface {
        owner: UserId(4),
        source: StreamSource::Screen,
        image: StreamingImage::new_nv12(picture, width, height).image_data(),
    }
}

/// The phone, and its window for the tick of the loop.
struct Harness;

#[derive(Clone, PartialEq)]
struct HarnessProps {
    model: ShellModel,
    window: WindowSlot,
}

impl Component for Harness {
    type Props = HarnessProps;

    fn create(ctx: &mut Ctx) -> Self {
        ctx.props::<HarnessProps>().window.set(ctx.window());
        Self
    }

    fn render(&self, ctx: &mut Ctx) -> impl Into<Element> {
        let model = ctx.props::<HarnessProps>().model.clone();
        ctx.mount::<PhoneShell>(model)
    }
}

/// Presses the place `at` as a finger does.
fn press(tree: &mut Tree, (x, y): (f32, f32)) {
    tree.mouse_move(x, y);
    tree.mouse_down(x, y, MouseButton::Left);
    tree.mouse_up(x, y, MouseButton::Left);
    tree.mouse_leave_window();
    tree.request_redraw();
}

fn is_there(tree: &mut Tree, id: &str) -> bool {
    tree.get_element_by_id(id).is_some()
}

/// Whether what is in front hears a press: what has just come does not.
fn hears(tree: &mut Tree) -> bool {
    let front = tree.get_element_by_id("phone-front");
    front.is_some_and(|front| !front.has_class("deaf")) && !is_there(tree, "phone-just-came")
}

/// Whether `view` is what the window shows, and nothing is over it.
fn is_in_front(tree: &mut Tree, view: View) -> bool {
    is_there(tree, view.shows()) && is_there(tree, "sheet") == view.is_sheet()
}

/// What the walk waits for, from the frame it asked for it in.
struct Wait {
    since: Instant,
    frame: u64,
    /// Where what is to be pressed stands, and since when.
    stands: Option<((f32, f32), Instant)>,
}

impl Wait {
    fn from_now(tree: &Tree) -> Self {
        Self {
            since: Instant::now(),
            frame: tree.frame_count(),
            stands: None,
        }
    }

    /// Whether the window shows what was asked for and hears a press.
    fn is_drawn(&self, tree: &mut Tree) -> bool {
        tree.frame_count() >= self.frame + DRAWN && hears(tree)
    }

    /// Where `id` is, once it stood there for [`STILL`] and could hear a press.
    fn rests(&mut self, tree: &mut Tree, id: &str) -> Option<(f32, f32)> {
        let at = center(tree, id).filter(|_| self.is_drawn(tree));
        let since = self.stands.filter(|(before, _)| Some(*before) == at);
        self.stands = at.map(|at| since.unwrap_or((at, Instant::now())));
        self.stands
            .filter(|(_, since)| since.elapsed() >= STILL)
            .map(|(at, _)| at)
    }

    fn is_too_long(&self) -> bool {
        self.since.elapsed() > PATIENCE
    }
}

/// Where the walk through the views is.
enum Step {
    /// The view of this number is to be opened.
    Open(usize),
    /// What every view starts from is in the window.
    Start(usize, Wait),
    /// Its state is in the window, and so many of its presses were made.
    Press(usize, usize, Wait),
    /// The last of them was made.
    Arrive(usize, Wait),
    /// Its picture is being taken.
    Take(usize, Capture),
    Done,
}

/// Goes through the views and takes a picture of each, from the loop's
/// tick. Without a folder it opens the first and stays there.
struct Walk {
    views: Vec<View>,
    pictures: Pictures,
    model: ShellModel,
    window: WindowSlot,
    held: Held,
    folder: Option<PathBuf>,
    written: Arc<Mutex<Vec<&'static str>>>,
    step: Step,
    looked: Instant,
}

impl Walk {
    fn tick(&mut self, tree: &mut Tree) {
        let Some(window) = self.window.get() else {
            return;
        };
        // A window that has nothing new to show draws no frame, and frames are
        // what is waited for and what a picture is taken of.
        if !matches!(self.step, Step::Done) {
            tree.request_redraw();
        }
        if self.looked.elapsed() < CAPTURE_POLL {
            return;
        }
        self.looked = Instant::now();
        self.step = match std::mem::replace(&mut self.step, Step::Done) {
            Step::Open(number) => self.open(number, tree, &window),
            Step::Start(number, wait) => self.start(number, wait, tree),
            Step::Press(number, pressed, wait) => self.press(number, pressed, wait, tree, &window),
            Step::Arrive(number, wait) => self.arrive(number, wait, tree),
            Step::Take(number, capture) => self.take(number, capture, tree, &window),
            Step::Done => Step::Done,
        };
    }

    fn open(&self, number: usize, tree: &mut Tree, window: &WindowHandle) -> Step {
        if number == self.views.len() {
            report(&self.written);
            window.close();
            return Step::Done;
        }
        // The view before may have held it in another way.
        self.held.hold(tree, window, Pose::Upright);
        self.model.apply(View::before(&self.pictures));
        Step::Start(number, Wait::from_now(tree))
    }

    fn start(&self, number: usize, wait: Wait, tree: &mut Tree) -> Step {
        let is_ready = wait.is_drawn(tree) && !is_there(tree, "sheet");
        if !is_ready || !self.held.is_upright(tree) {
            return self.go_on(number, wait, "the start", |wait| Step::Start(number, wait));
        }
        self.model.apply(self.views[number].state(&self.pictures));
        Step::Press(number, 0, Wait::from_now(tree))
    }

    fn press(
        &self,
        number: usize,
        pressed: usize,
        mut wait: Wait,
        tree: &mut Tree,
        window: &WindowHandle,
    ) -> Step {
        let view = self.views[number];
        if let Some(id) = view.presses().get(pressed) {
            let Some(at) = wait.rests(tree, id) else {
                return self.go_on(number, wait, id, |wait| Step::Press(number, pressed, wait));
            };
            press(tree, at);
            return Step::Press(number, pressed + 1, Wait::from_now(tree));
        }
        // What the last press led to is drawn before anything rests on it.
        if !wait.is_drawn(tree) {
            return self.go_on(number, wait, "a frame", |wait| {
                Step::Press(number, pressed, wait)
            });
        }
        if let Some(command) = view.rests_on() {
            self.model.dispatch(command);
        }
        viewer::open(&self.model, view);
        if view.pose() != Pose::Upright {
            self.held.hold(tree, window, view.pose());
        }
        Step::Arrive(number, Wait::from_now(tree))
    }

    fn arrive(&self, number: usize, wait: Wait, tree: &mut Tree) -> Step {
        let view = self.views[number];
        if !wait.is_drawn(tree) || !is_in_front(tree, view) {
            return self.go_on(number, wait, view.shows(), |wait| {
                Step::Arrive(number, wait)
            });
        }
        if self.folder.is_none() {
            return Step::Done;
        }
        Step::Take(number, Capture::new(self.path(view)))
    }

    /// Where the picture of `view` goes.
    fn path(&self, view: View) -> PathBuf {
        let folder = self.folder.clone().unwrap_or_default();
        folder.join(format!("{}.png", view.name()))
    }

    fn take(
        &self,
        number: usize,
        mut capture: Capture,
        tree: &mut Tree,
        window: &WindowHandle,
    ) -> Step {
        if !capture.poll(window, || {}) {
            return Step::Take(number, capture);
        }
        let view = self.views[number];
        if !is_in_front(tree, view) {
            let _ = std::fs::remove_file(self.path(view));
            self.fail(number, view.shows());
        }
        self.written
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(view.name());
        Step::Open(number + 1)
    }

    /// Waits on for `what` in the step `again`, but not for ever.
    fn go_on(
        &self,
        number: usize,
        wait: Wait,
        what: &str,
        again: impl FnOnce(Wait) -> Step,
    ) -> Step {
        if wait.is_too_long() {
            self.fail(number, what);
        }
        again(wait)
    }

    /// Ends the run: a picture of something else would pass for the one of
    /// this view.
    fn fail(&self, number: usize, what: &str) -> ! {
        let name = self.views[number].name();
        eprintln!("{name}: {what} is not in the window as it should be");
        report(&self.written);
        std::process::exit(1);
    }
}

fn report(written: &Mutex<Vec<&'static str>>) {
    let written = written.lock().unwrap_or_else(PoisonError::into_inner);
    println!("{} pictures written: {}", written.len(), written.join(", "));
}

/// Ends the run after `limit`, also where the window never draws.
fn end_in_time(limit: Duration, written: Arc<Mutex<Vec<&'static str>>>) {
    std::thread::spawn(move || {
        std::thread::sleep(limit);
        eprintln!("--capture: not every picture was there after {limit:?}");
        report(&written);
        std::process::exit(1);
    });
}

struct Options {
    capture: Option<PathBuf>,
    views: Vec<View>,
    held: Held,
    position: (i32, i32),
}

fn usage(problem: &str) -> ! {
    let views = View::ALL.map(View::name).join("|");
    eprintln!("{problem}");
    eprintln!(
        "usage: phone_shell --position <x>,<y> [--capture <folder>] [--view {views}[,...]] \
         [--size <width>x<height>] [--safe-area <top>x<bottom>]"
    );
    std::process::exit(2);
}

fn parse_options() -> Options {
    let phone = Device::phone().with_safe_area(Device::PHONE_SAFE_AREA);
    let mut position = None;
    let mut options = Options {
        capture: None,
        views: View::ALL.to_vec(),
        held: Held {
            size: phone.size,
            safe_area: (phone.safe_area.top, phone.safe_area.bottom),
        },
        position: (0, 0),
    };
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        let value = args
            .next()
            .unwrap_or_else(|| usage(&format!("{arg} needs a value")));
        match arg.as_str() {
            "--capture" => options.capture = Some(PathBuf::from(value)),
            "--view" => {
                let named = |name: &str| {
                    let view = View::ALL.into_iter().find(|view| view.name() == name);
                    view.unwrap_or_else(|| usage(&format!("unknown view {name}")))
                };
                options.views = value.split(',').map(|name| named(name.trim())).collect();
            }
            "--size" => {
                options.held.size = capture::pair(&value, 'x')
                    .unwrap_or_else(|| usage("--size takes <width>x<height>"));
            }
            "--safe-area" => {
                options.held.safe_area = capture::pair(&value, 'x')
                    .unwrap_or_else(|| usage("--safe-area takes <top>x<bottom>"));
            }
            "--position" => {
                position = capture::pair(&value, ',').or_else(|| usage("--position takes <x>,<y>"));
            }
            other => usage(&format!("unknown option {other}")),
        }
    }
    options.position =
        position.unwrap_or_else(|| usage("--position is needed: say where the window opens"));
    options
}

fn main() {
    let options = parse_options();
    let images = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../images");
    let pictures = Pictures::from_dir(images);
    let views = options.views;
    if let Some(folder) = &options.capture
        && let Err(error) = std::fs::create_dir_all(folder)
    {
        usage(&format!("--capture: the folder cannot be made: {error}"));
    }

    let mut app = App::new();
    theme::install_for_phone(&mut app);
    let safe_area = options.held.safe_area();
    app.emulate(Device {
        size: options.held.size,
        ..Device::phone().with_safe_area(safe_area)
    });
    let mut tree = window::tree();
    tree.window().set_safe_area(safe_area);
    let model = ShellModel::new(View::before(&pictures));
    model.set_stream_surfaces(vec![live_picture()]);
    let slot = WindowSlot::default();
    tree.mount_root::<Harness>(
        &mut app,
        HarnessProps {
            model: model.clone(),
            window: slot.clone(),
        },
    );
    let size = (options.held.size.0 as u32, options.held.size.1 as u32);
    window::open_complete(&mut tree, &mut app, Some(size));

    let shell = WinitWindow::new(app, tree)
        .with_title("Parties")
        .with_size(size.0, size.1)
        .with_decorations(false)
        .with_position(options.position.0, options.position.1)
        .with_start_without_focus(true);
    let written = Arc::default();
    if options.capture.is_some() {
        end_in_time(limit(&views), Arc::clone(&written));
    }
    let mut walk = Walk {
        views,
        pictures,
        model,
        window: slot,
        held: options.held,
        folder: options.capture,
        written,
        step: Step::Open(0),
        looked: Instant::now(),
    };
    shell
        .on_tick(move |tree, _since_last| walk.tick(tree))
        .run();
}
