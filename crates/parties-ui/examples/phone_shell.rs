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
//!   window, save each as `<folder>/<view>.png` and exit. After 45 seconds
//!   the run ends whatever it has; it prints which pictures it wrote.
//! - `--view <name>`: only this view. `parties`, `no-parties`, `room`, `chat`
//!   and `you` are the tabs, `party` the page of a party with the voice strip
//!   under it, `muted` the same with the microphone off, `no-room` the rooms
//!   to go into, `connection-lost` a party that was lost, `party-menu`,
//!   `join-code`, `join-code-made` and `question` the sheets, `notice` a
//!   short notice.
//! - `--size <width>x<height>`: the window in logical pixels (390x844 when
//!   omitted).
//! - `--safe-area <top>x<bottom>`: what the system covers at the upper and
//!   the lower edge (47x34 when omitted).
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
        window::SafeAreaInsets, winit_shell::WinitWindow,
    },
    node::Element,
};
use parties_ui::{
    Command, PhoneShell, ShellModel,
    fixtures::{self, Pictures},
    model::{Confirm, Prompt, Reconnecting, ShellState},
    theme, window,
};

/// Shared with the example of the desktop.
#[path = "shared/capture.rs"]
mod capture;

use capture::{CAPTURE_POLL, Capture, WindowSlot, center};

/// A run that takes pictures ends after this, whatever it has. A picture
/// takes about 2 seconds: 1.2 of them are waits ([`CAPTURE_POLL`] before the
/// press of its tab, then `CAPTURE_AFTER` and `CAPTURE_SETTLE`), the rest is
/// the drawing and the file. The fourteen views take 28 seconds that way.
const LIMIT: Duration = Duration::from_secs(45);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum View {
    Parties,
    NoParties,
    Party,
    PartyMenu,
    JoinCode,
    JoinCodeMade,
    ConnectionLost,
    Room,
    Chat,
    You,
    Muted,
    NoRoom,
    Question,
    Notice,
}

impl View {
    const ALL: [Self; 14] = [
        Self::Parties,
        Self::NoParties,
        Self::Party,
        Self::PartyMenu,
        Self::JoinCode,
        Self::JoinCodeMade,
        Self::ConnectionLost,
        Self::Room,
        Self::Chat,
        Self::You,
        Self::Muted,
        Self::NoRoom,
        Self::Question,
        Self::Notice,
    ];

    const fn name(self) -> &'static str {
        match self {
            Self::Parties => "parties",
            Self::NoParties => "no-parties",
            Self::Party => "party",
            Self::PartyMenu => "party-menu",
            Self::JoinCode => "join-code",
            Self::JoinCodeMade => "join-code-made",
            Self::ConnectionLost => "connection-lost",
            Self::Room => "room",
            Self::Chat => "chat",
            Self::You => "you",
            Self::Muted => "muted",
            Self::NoRoom => "no-room",
            Self::Question => "question",
            Self::Notice => "notice",
        }
    }

    fn state(self, pictures: &Pictures) -> ShellState {
        if matches!(self, Self::Parties | Self::NoParties) {
            let mut state = fixtures::glass_home(pictures);
            if self == Self::NoParties {
                state.home.parties.clear();
            }
            return state;
        }
        let mut state = fixtures::glass_shell(pictures);
        // With every row the menu can have: an owner cannot leave.
        state.party.owned = false;
        match self {
            Self::PartyMenu => return after(state, &[Command::TogglePartyMenu]),
            Self::JoinCode => return after(state, &[Command::CreatePartyJoinCode]),
            Self::JoinCodeMade => {
                return after(
                    state,
                    &[Command::CreatePartyJoinCode, Command::AcceptPrompt],
                );
            }
            Self::ConnectionLost => {
                state.reconnecting = Some(Reconnecting {
                    party_id: state.switcher.connected,
                    party: state.party.name.clone(),
                    attempt: 1,
                    next_try: String::new(),
                    rejoin: state.me.room.as_ref().map(|room| room.name.clone()),
                });
            }
            Self::Muted => state.me.muted = true,
            Self::NoRoom => state.me.room = None,
            Self::Question => {
                state.prompt = Some(Prompt::Confirm(Confirm::leave(&state.party.name)));
            }
            Self::Notice => {
                state.toasts = fixtures::glass_notices(pictures).toasts;
                state.toasts.truncate(1);
            }
            Self::Parties | Self::NoParties | Self::Party | Self::Room | Self::Chat | Self::You => {
            }
        }
        state
    }

    /// The tab that is pressed to get there from the page the state opens.
    const fn tab(self) -> Option<&'static str> {
        match self {
            Self::Room | Self::NoRoom => Some("phone-tab-room"),
            Self::Chat => Some("phone-tab-chat"),
            Self::You => Some("phone-tab-you"),
            _ => None,
        }
    }
}

/// `state` after `commands`, as the core of the fixtures answers them.
fn after(state: ShellState, commands: &[Command]) -> ShellState {
    let model = ShellModel::new(state);
    for command in commands {
        model.dispatch(command.clone());
    }
    model.snapshot()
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

/// Presses `id` as a finger does. Whether it was there.
fn press(tree: &mut Tree, id: &str) -> bool {
    let Some((x, y)) = center(tree, id) else {
        return false;
    };
    tree.mouse_move(x, y);
    tree.mouse_down(x, y, MouseButton::Left);
    tree.mouse_up(x, y, MouseButton::Left);
    tree.mouse_leave_window();
    tree.request_redraw();
    true
}

/// Where the walk through the views is.
enum Step {
    /// The view of this number is to be opened.
    Open(usize),
    /// Its state is in the window; its tab is to be pressed.
    Press(usize, Instant),
    /// Its picture is being taken.
    Take(usize, Capture),
    Done,
}

/// Goes through the views and takes a picture of each, from the loop's
/// tick.
struct Walk {
    views: Vec<View>,
    pictures: Pictures,
    model: ShellModel,
    window: WindowSlot,
    folder: PathBuf,
    written: Arc<Mutex<Vec<&'static str>>>,
    step: Step,
}

impl Walk {
    fn tick(&mut self, tree: &mut Tree) {
        let Some(window) = self.window.get() else {
            return;
        };
        match &mut self.step {
            Step::Open(number) => {
                let number = *number;
                let Some(view) = self.views.get(number) else {
                    report(&self.written);
                    self.step = Step::Done;
                    window.close();
                    return;
                };
                self.model.apply(view.state(&self.pictures));
                tree.request_redraw();
                self.step = Step::Press(number, Instant::now());
            }
            Step::Press(number, since) => {
                // The state is drawn before anything of it is pressed.
                if since.elapsed() < CAPTURE_POLL {
                    return;
                }
                let (number, view) = (*number, self.views[*number]);
                if view.tab().is_some_and(|tab| !press(tree, tab)) {
                    eprintln!("{}: its tab is not in the window", view.name());
                    self.step = Step::Open(number + 1);
                    return;
                }
                let path = self.folder.join(format!("{}.png", view.name()));
                self.step = Step::Take(number, Capture::new(path));
            }
            Step::Take(number, capture) => {
                if capture.poll(&window, || {}) {
                    self.written
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .push(self.views[*number].name());
                    self.step = Step::Open(*number + 1);
                } else {
                    // A window that has nothing new to show draws no frame
                    // to take a picture of.
                    tree.request_redraw();
                }
            }
            Step::Done => {}
        }
    }
}

fn report(written: &Mutex<Vec<&'static str>>) {
    let written = written.lock().unwrap_or_else(PoisonError::into_inner);
    println!("{} pictures written: {}", written.len(), written.join(", "));
}

/// Ends the run after [`LIMIT`], also where the window never draws.
fn end_in_time(written: Arc<Mutex<Vec<&'static str>>>) {
    std::thread::spawn(move || {
        std::thread::sleep(LIMIT);
        eprintln!("--capture: not every picture was there after {LIMIT:?}");
        report(&written);
        std::process::exit(1);
    });
}

struct Options {
    capture: Option<PathBuf>,
    view: Option<View>,
    size: (f32, f32),
    safe_area: (f32, f32),
    position: (i32, i32),
}

fn usage(problem: &str) -> ! {
    let views = View::ALL.map(View::name).join("|");
    eprintln!("{problem}");
    eprintln!(
        "usage: phone_shell --position <x>,<y> [--capture <folder>] [--view {views}] \
         [--size <width>x<height>] [--safe-area <top>x<bottom>]"
    );
    std::process::exit(2);
}

fn parse_options() -> Options {
    let phone = Device::phone().with_safe_area(Device::PHONE_SAFE_AREA);
    let mut position = None;
    let mut options = Options {
        capture: None,
        view: None,
        size: phone.size,
        safe_area: (phone.safe_area.top, phone.safe_area.bottom),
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
                let view = View::ALL.into_iter().find(|view| view.name() == value);
                options.view = view.or_else(|| usage(&format!("unknown view {value}")));
            }
            "--size" => {
                options.size = capture::pair(&value, 'x')
                    .unwrap_or_else(|| usage("--size takes <width>x<height>"));
            }
            "--safe-area" => {
                options.safe_area = capture::pair(&value, 'x')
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
    let views = options.view.map_or(View::ALL.to_vec(), |view| vec![view]);
    if let Some(folder) = &options.capture
        && let Err(error) = std::fs::create_dir_all(folder)
    {
        usage(&format!("--capture: the folder cannot be made: {error}"));
    }

    let mut app = App::new();
    theme::install_for_phone(&mut app);
    let safe_area = SafeAreaInsets {
        top: options.safe_area.0,
        bottom: options.safe_area.1,
        ..SafeAreaInsets::default()
    };
    app.emulate(Device {
        size: options.size,
        ..Device::phone().with_safe_area(safe_area)
    });
    let mut tree = window::tree();
    tree.window().set_safe_area(safe_area);
    let model = ShellModel::new(views[0].state(&pictures));
    let slot = WindowSlot::default();
    tree.mount_root::<Harness>(
        &mut app,
        HarnessProps {
            model: model.clone(),
            window: slot.clone(),
        },
    );
    let size = (options.size.0 as u32, options.size.1 as u32);
    window::open_complete(&mut tree, &mut app, Some(size));
    if options.capture.is_none()
        && let Some(tab) = views[0].tab()
    {
        press(&mut tree, tab);
    }

    let mut shell = WinitWindow::new(app, tree)
        .with_title("Parties")
        .with_size(size.0, size.1)
        .with_decorations(false)
        .with_position(options.position.0, options.position.1)
        .with_start_without_focus(true);
    if let Some(folder) = options.capture {
        let written = Arc::default();
        end_in_time(Arc::clone(&written));
        let mut walk = Walk {
            views,
            pictures,
            model,
            window: slot,
            folder,
            written,
            step: Step::Open(0),
        };
        shell = shell.on_tick(move |tree, _since_last| walk.tick(tree));
    }
    shell.run();
}
