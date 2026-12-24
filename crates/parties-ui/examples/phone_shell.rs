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
//!   window, save each as `<folder>/<view>.png` and exit. After 55 seconds
//!   the run ends whatever it has; it prints which pictures it wrote.
//! - `--view <name>`: only this view. `parties`, `no-parties`, `room`,
//!   `channels` and `you` are the tabs, `party` the page of a party with the voice strip
//!   under it, `muted` the same with the microphone off, `no-room` the rooms
//!   to go into, `connection-lost` a party that was lost, `party-menu`,
//!   `join-code`, `join-code-made` and `question` the sheets, `notice` a
//!   short notice. `room-stream` is the room with streams nobody watches,
//!   `room-watching` with one that is watched, `watching-filled` that one
//!   over the whole phone, and `watching-turned` the same after the window
//!   was turned on its side. `chat` is a channel, `chat-writing` the same
//!   with a message begun over the space a keyboard takes (nothing draws the
//!   keyboard), `chat-sheet` with the sheet of a message, and `chat-empty` a
//!   channel nobody wrote in.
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
        winit_shell::WinitWindow,
    },
    images::StreamingImage,
    node::Element,
};
use parties_ui::{
    Command, PhoneShell, ShellModel,
    fixtures::{self, MESSAGE_SARA, Pictures},
    model::{Confirm, Prompt, Reconnecting, ShellState, StreamSource, UserId},
    theme,
    view_model::StreamSurface,
    window,
};

/// Shared with the example of the desktop.
#[path = "shared/capture.rs"]
mod capture;
#[path = "phone_shell/held.rs"]
mod held;

use capture::{CAPTURE_POLL, Capture, WindowSlot, center};
use held::{Held, Pose};

/// A run that takes pictures ends after this, whatever it has. A picture
/// takes about 2 seconds: 1.2 of them are waits ([`CAPTURE_POLL`] before the
/// press of its tab, then `CAPTURE_AFTER` and `CAPTURE_SETTLE`), the rest is
/// the drawing and the file. The twenty-two views take 44 seconds that way,
/// and one more press in one of them a tenth of a second.
const LIMIT: Duration = Duration::from_secs(55);

/// How long the sheet of a view takes to go once the next one is there, with
/// some to spare: a press before that is a press on what is left of it.
const SHEET_LEAVES: Duration = Duration::from_millis(600);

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
    Channels,
    Chat,
    ChatWriting,
    ChatSheet,
    ChatEmpty,
    You,
    Muted,
    NoRoom,
    Question,
    Notice,
    RoomStream,
    RoomWatching,
    WatchingFilled,
    WatchingTurned,
}

impl View {
    const ALL: [Self; 22] = [
        Self::Parties,
        Self::NoParties,
        Self::Party,
        Self::PartyMenu,
        Self::JoinCode,
        Self::JoinCodeMade,
        Self::ConnectionLost,
        Self::Room,
        Self::Channels,
        Self::Chat,
        Self::ChatWriting,
        Self::ChatSheet,
        Self::ChatEmpty,
        Self::You,
        Self::Muted,
        Self::NoRoom,
        Self::Question,
        Self::Notice,
        Self::RoomStream,
        Self::RoomWatching,
        Self::WatchingFilled,
        Self::WatchingTurned,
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
            Self::Channels => "channels",
            Self::Chat => "chat",
            Self::ChatWriting => "chat-writing",
            Self::ChatSheet => "chat-sheet",
            Self::ChatEmpty => "chat-empty",
            Self::You => "you",
            Self::Muted => "muted",
            Self::NoRoom => "no-room",
            Self::Question => "question",
            Self::Notice => "notice",
            Self::RoomStream => "room-stream",
            Self::RoomWatching => "room-watching",
            Self::WatchingFilled => "watching-filled",
            Self::WatchingTurned => "watching-turned",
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
            Self::Room => state
                .voice_rooms
                .iter_mut()
                .for_each(|room| room.streams.clear()),
            Self::RoomStream => return fixtures::glass_stream_previews(pictures),
            Self::RoomWatching | Self::WatchingFilled | Self::WatchingTurned => {
                let mut state = fixtures::glass_stream_previews(pictures);
                state.stream_view = fixtures::glass_stream_camera(pictures).stream_view;
                return state;
            }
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
            Self::ChatEmpty => {
                state.chat.items.clear();
                state.chat.has_older = false;
            }
            Self::Parties
            | Self::NoParties
            | Self::Party
            | Self::Channels
            | Self::Chat
            | Self::ChatWriting
            | Self::ChatSheet
            | Self::You => {}
        }
        state
    }

    /// What is pressed, one after another, to get there from the page the
    /// state opens.
    const fn presses(self) -> &'static [&'static str] {
        match self {
            Self::Room
            | Self::NoRoom
            | Self::RoomStream
            | Self::RoomWatching
            | Self::WatchingTurned => &["phone-tab-room"],
            Self::WatchingFilled => &["phone-tab-room", "phone-stream-fill"],
            Self::Channels => &["phone-tab-chat"],
            // The channel the fixture has open.
            Self::Chat | Self::ChatSheet | Self::ChatEmpty => &["phone-tab-chat", "phone-chat-2"],
            Self::ChatWriting => &["phone-tab-chat", "phone-chat-2", "phone-composer-input"],
            Self::You => &["phone-tab-you"],
            _ => &[],
        }
    }

    /// What a long press there would send.
    fn rests_on(self) -> Option<Command> {
        (self == Self::ChatSheet).then_some(Command::OpenMessageMenu(MESSAGE_SARA))
    }

    /// How the phone is held once it is there.
    const fn pose(self) -> Pose {
        match self {
            Self::WatchingTurned => Pose::Turned,
            Self::ChatWriting => Pose::Writing,
            _ => Pose::Upright,
        }
    }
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
    /// Its state is in the window, and so many of its presses were made. The
    /// next is due a moment after this time.
    Press(usize, usize, Instant),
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
                // The view before may have held it in another way.
                let before = number.checked_sub(1).map(|before| self.views[before]);
                if before.is_some_and(|before| before.pose() != Pose::Upright) {
                    self.held.hold(tree, &window, Pose::Upright);
                }
                self.model.apply(view.state(&self.pictures));
                tree.request_redraw();
                let has_sheet = before.is_some_and(|before| before.rests_on().is_some());
                let leaves = if has_sheet {
                    SHEET_LEAVES
                } else {
                    Duration::ZERO
                };
                self.step = Step::Press(number, 0, Instant::now() + leaves);
            }
            Step::Press(number, pressed, since) => {
                // The state is drawn before anything of it is pressed.
                if since.elapsed() < CAPTURE_POLL {
                    return;
                }
                let (number, pressed, view) = (*number, *pressed, self.views[*number]);
                if let Some(id) = view.presses().get(pressed) {
                    self.step = if press(tree, id) {
                        Step::Press(number, pressed + 1, Instant::now())
                    } else {
                        eprintln!("{}: {id} is not in the window", view.name());
                        Step::Open(number + 1)
                    };
                    return;
                }
                if let Some(command) = view.rests_on() {
                    self.model.dispatch(command);
                }
                if view.pose() != Pose::Upright {
                    self.held.hold(tree, &window, view.pose());
                }
                self.step = self.folder.as_ref().map_or(Step::Done, |folder| {
                    let path = folder.join(format!("{}.png", view.name()));
                    Step::Take(number, Capture::new(path))
                });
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
    held: Held,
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
                let view = View::ALL.into_iter().find(|view| view.name() == value);
                options.view = view.or_else(|| usage(&format!("unknown view {value}")));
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
    let views = options.view.map_or(View::ALL.to_vec(), |view| vec![view]);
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
    let model = ShellModel::new(views[0].state(&pictures));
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
        end_in_time(Arc::clone(&written));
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
    };
    shell
        .on_tick(move |tree, _since_last| walk.tick(tree))
        .run();
}
