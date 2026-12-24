//! The window the shell runs in: frameless, with the title bar drawn by the
//! shell itself, rendered with wgpu.
//!
//! [`run`] opens it on a view model, which is all a fixture needs.
//! [`run_with`] is for the platform shell, which also decides where the
//! window opens, whether it takes the focus, what a close does, and has
//! work of its own for the window's thread ([`StartOptions`], [`Host`]).
//! On Android the window is that of an activity, and `run_in` opens it.
//! It has the application of a desktop or that of a phone ([`Form`]).
//!
//! # The window of a popped-out stream
//!
//! A stream that was popped out ([`ShellModel::stream_popped_out`]) gets a
//! second window of the same application: small, without a frame, drawing
//! [`PopOut`] on the same view model. The root of the main window opens
//! it when the state says that a stream is in a window of its own, once
//! for each time it says so; the window closes itself when the state no
//! longer does. It opens where the last one was while the client runs
//! ([`ShellModel::pop_out_place`]), and the first time inside the bottom
//! right corner of the main window ([`PopOutPlace::first`]). It opens
//! complete, as the main window does ([`open_complete`], in
//! [`mount_pop_out`]).
//!
//! That window is always above the others and is shown without taking the
//! keyboard focus, which stays with the program the user is in: a game, or
//! the main window. One thing the toolkit cannot do is the platform
//! shell's ([`HoldShape`]): its resize by an edge does not keep
//! proportions. Without it the window takes any shape its edges are
//! dragged to.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use lurq::{
    app::{
        App, Tree,
        app_state::WindowOptions,
        component::Component,
        ctx::{Ctx, Timeout},
        wgpu_render::WgpuRenderEngine,
        window::WindowHandle,
        winit_shell::WinitWindow,
    },
    core::{Locale, effect::Effect},
    node::Element,
};

pub use self::{
    app_events::{AppState, OnAppState, OnLink},
    clipboard::Clipboard,
    edit::{EditCommand, shortcut},
    form::{Form, app, frameless},
    gpu_memory::{
        GPU_MEMORY_INTERVAL, GpuAllocations, GpuMemory, MAX_GPU_MEMORY_KINDS, OnGpuMemory,
    },
    message::run_message,
};
pub use crate::components::pop_out::{HoldShape, NativeWindow};
#[cfg(target_os = "android")]
pub use lurq::app::winit_shell::AndroidApp;

use self::{app_events::AppListener, gpu_memory::GpuMemoryProbe};
use crate::{
    PopOut, Shell, ShellModel,
    components::pop_out::{self, PopOutProps, native},
    l10n,
    model::{PopOutPlace, Proportions},
    theme,
    theme::metrics::{WINDOW_HEIGHT, WINDOW_WIDTH},
};

mod app_events;
mod clipboard;
mod edit;
mod form;
mod gpu_memory;
mod menu;
mod message;

/// An empty tree that renders with wgpu (Direct3D 12 on Windows).
pub fn tree() -> Tree {
    tree_with(None)
}

/// An empty tree that renders with wgpu and has the keyframes of the
/// interface's motion. With `on_gpu_memory`, the renderer gives it what it
/// holds on the graphics card, at most every [`GPU_MEMORY_INTERVAL`] while
/// the window draws.
pub fn tree_with(on_gpu_memory: Option<OnGpuMemory>) -> Tree {
    let mut tree = Tree::new();
    theme::motion::install(&mut tree);
    tree.set_render_engine_factory(move || {
        let mut engine = WgpuRenderEngine::new();
        if let Some(on_report) = &on_gpu_memory {
            engine.add_frame_extension(GpuMemoryProbe::new(Arc::clone(on_report)));
        }
        Box::new(engine)
    });
    tree
}

/// Longer than any way in of the interface: what [`open_complete`] moves
/// the clock of the movements on by.
const OPENING: Duration = Duration::from_secs(2);

/// Makes the window open complete: call it once, after the root is mounted
/// in `tree` and before the window is made.
///
/// What comes in with a movement plays it from the moment it is mounted,
/// and at the start everything is mounted at once: the whole window would
/// fade and rise into place in its first third of a second, which is no
/// movement of anything the user did. The window has no opening movement
/// of its own: the system shows a new window with its own. So the first
/// pass is made here, without a window, at a clock that is then moved
/// past every way in; a way in that has ended is never played again. What
/// is mounted later (a dialog, a row, the next view) comes in as it
/// should.
///
/// `size` is what the window opens with, in logical pixels, as
/// [`StartOptions::size`]: the views lay themselves out by it.
pub fn open_complete(tree: &mut Tree, app: &mut App, size: Option<(u32, u32)>) {
    let (width, height) = size.unwrap_or((WINDOW_WIDTH, WINDOW_HEIGHT));
    tree.resize(width, height);
    let mounted = Instant::now();
    tree.set_animation_clock(Some(mounted));
    tree.pass_headless(app);
    tree.set_animation_clock(Some(mounted + OPENING));
    tree.pass_headless(app);
    tree.set_animation_clock(None);
}

/// Opens the main window on `model` and runs until it is closed. A stream
/// that is popped out gets its window, and nothing keeps that in the
/// proportions of the stream ([`run_with`] and a [`HoldShape`] do).
pub fn run(model: ShellModel) {
    run_with(model, StartOptions::default());
}

/// Opens the window of a popped-out stream when the state says that a
/// stream is in one, once for each time it says so. The root of the main
/// window calls it from its `render`, which is then drawn again when a
/// stream is popped out; `open` is the root's own, false to begin with.
/// The window closes itself.
///
/// [`run`] and [`run_with`] do this themselves; it is here for a root of
/// another making, such as the example's.
pub fn follow_pop_out(
    ctx: &mut Ctx,
    model: &ShellModel,
    hold_shape: Option<&HoldShape>,
    open: &AtomicBool,
) {
    if !model.stream_popped_out() {
        open.store(false, Ordering::Release);
    } else if !open.swap(true, Ordering::AcqRel) {
        open_pop_out(ctx, model, hold_shape);
    }
}

/// Asks for the window of the stream that was popped out: where the last
/// one was, or for the first one inside the bottom right corner of the
/// main window, whose root calls this. It opens above the other windows and
/// leaves the focus where it is.
fn open_pop_out(ctx: &mut Ctx, model: &ShellModel, hold_shape: Option<&HoldShape>) {
    let main = ctx.window().info();
    let scale = main.scale_factor.max(0.1);
    let scaled = |logical: u32| (logical as f32 * scale).round().max(1.0) as u32;
    // In the proportions of the picture, where there is one already.
    let proportions = model
        .stream_view()
        .and_then(|view| model.stream_surface(view.owner, view.source))
        .map_or_else(Proportions::default, |image| {
            Proportions::of(image.width(), image.height())
        });
    let place = model.pop_out_place().map_or_else(
        || {
            PopOutPlace::first(
                PopOutPlace {
                    x: main.x,
                    y: main.y,
                    width: main.resolved_width.round().max(0.0) as u32,
                    height: main.resolved_height.round().max(0.0) as u32,
                },
                proportions,
                scaled(PopOutPlace::WIDTH),
                scaled(PopOutPlace::INSET),
            )
        },
        // Where the last one was, as wide as it was, in the shape of
        // what is shown now.
        |last| last.fitted(proportions),
    );
    model.set_pop_out_place(place);
    let props = PopOutProps {
        model: model.clone(),
        hold_shape: hold_shape.cloned(),
    };
    // The toolkit takes the size in logical pixels.
    let logical = |physical: u32| (physical as f32 / scale).round().max(1.0) as u32;
    let size = (logical(place.width), logical(place.height));
    ctx.window_opener().open_with(
        WindowOptions::new(pop_out::title(), size.0, size.1)
            .undecorated()
            .always_on_top()
            .no_activate()
            .position(place.x, place.y),
        move |app, tree| {
            // The first pass is made before the window is: it is told
            // where that opens.
            tree.set_window_position(place.x, place.y);
            mount_pop_out(app, tree, props, size);
        },
    );
}

/// Mounts the root of the window of a popped-out stream into `tree`, the
/// tree of that window before the window is made, which opens `size`
/// large (logical pixels): it fades its controls like the main window,
/// and opens complete ([`open_complete`]): its first frame is the one it
/// settles on.
pub fn mount_pop_out(app: &mut App, tree: &mut Tree, props: PopOutProps, size: (u32, u32)) {
    theme::motion::install(tree);
    tree.mount_root::<PopOut>(app, props);
    open_complete(tree, app, Some(size));
}

/// Work of the host, run on the window's thread.
pub type OnWake = Arc<dyn Fn() + Send + Sync>;

/// The host's answer to a close: `true` closes the window.
pub type OnClose = Arc<dyn Fn() -> bool + Send + Sync>;

/// Told that the user went back from the first page.
pub type OnBack = Arc<dyn Fn() + Send + Sync>;

/// What a host (the platform shell) gives the main window when it starts
/// it. The default is what [`run`] does.
#[derive(Default)]
pub struct StartOptions {
    /// Which application the window has: that of a desktop, if nobody says.
    pub form: Form,
    /// Where the window opens, in physical pixels of the screen; the
    /// system's choice when `None`.
    pub position: Option<(i32, i32)>,
    /// The size of the window in logical pixels; the design's when `None`.
    pub size: Option<(u32, u32)>,
    /// Open the window without giving it the keyboard focus.
    pub without_focus: bool,
    /// Make the window without showing it: it is in a tray only until
    /// [`Host::show`].
    pub hidden: bool,
    /// Asked on the window's thread when the user closes the window (the
    /// button of the title bar, Alt+F4, the taskbar): `true` closes it,
    /// which ends [`run_with`]; `false` keeps it open, for a host that
    /// hides it in a tray instead. Without it a close closes.
    pub on_close: Option<OnClose>,
    /// Told on the window's thread when the user goes back by a key, as is
    /// the "back" of a phone's system, and the application of
    /// [`Form::Phone`] has no way back left; the desktop's never calls it.
    /// The key counts as taken: what follows is the host's to do. Without
    /// it nothing follows.
    pub on_back: Option<OnBack>,
    /// Given each link the system opens the running application with, on
    /// the window's thread: on macOS, where such a link is an event of the
    /// application and not an argument of a new process. The link that
    /// started the application comes this way too.
    pub on_link: Option<OnLink>,
    /// Told on the window's thread that the application comes to the front
    /// or leaves it, on the systems that say so: those of phones.
    pub on_app_state: Option<OnAppState>,
    /// Called once on the window's thread, before the window opens, with
    /// what the host needs of it.
    pub on_start: Option<Box<dyn FnOnce(Host)>>,
    /// The host's work on the window's thread: runs there every time
    /// [`Host::wake`] was called, from whichever thread. Several calls
    /// before it ran are one run.
    pub on_wake: Option<OnWake>,
    /// The window moved: its new position in physical pixels.
    pub on_moved: Option<Box<dyn FnMut(i32, i32)>>,
    /// The window changed its size, in physical pixels.
    pub on_resized: Option<Box<dyn FnMut(u32, u32)>>,
    /// Given what the renderer holds on the graphics card, at most every
    /// [`GPU_MEMORY_INTERVAL`] while the window draws.
    pub on_gpu_memory: Option<OnGpuMemory>,
    /// Keeps the window of a popped-out stream in the proportions of its
    /// picture while an edge is dragged. Without it nothing does.
    pub hold_shape: Option<HoldShape>,
    /// The clipboard of the text fields; the toolkit's own when `None`.
    pub clipboard: Option<Arc<dyn Clipboard>>,
    /// Serve lurq's MCP endpoint with the tools of [`crate::mcp`], for a
    /// test that drives the window. Without it nothing listens.
    #[cfg(feature = "mcp")]
    pub mcp: Option<crate::mcp::McpOptions>,
}

impl core::fmt::Debug for StartOptions {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("StartOptions")
            .field("form", &self.form)
            .field("position", &self.position)
            .field("size", &self.size)
            .field("without_focus", &self.without_focus)
            .field("hidden", &self.hidden)
            .finish_non_exhaustive()
    }
}

/// The main window as its host holds it. Everything here may be called
/// from any thread; the window acts on it on its own.
#[derive(Clone)]
pub struct Host {
    window: WindowHandle,
    wake: OnWake,
    /// Whether the window was last told to be hidden, by this host.
    hidden: Arc<AtomicBool>,
}

impl Host {
    /// Makes the window's thread run [`StartOptions::on_wake`] soon.
    pub fn wake(&self) {
        (self.wake)();
    }

    /// Closes the window without asking [`StartOptions::on_close`], which
    /// ends [`run_with`]: the "Quit" of a tray menu.
    pub fn close(&self) {
        self.window.close();
    }

    /// Shows the window where it was, back from the tray or the taskbar;
    /// with `activate` the system may give it the focus as it does, and
    /// without it the focus stays where it is.
    pub fn show(&self, activate: bool) {
        // The toolkit shows a window that never takes the focus without
        // activating it, and has no other way to say so for one showing.
        self.hidden.store(false, Ordering::Release);
        if !activate {
            self.window.set_no_activate(true);
        }
        self.window.set_visible(true);
        self.window.set_minimized(false);
        if !activate {
            self.window.set_no_activate(false);
        }
    }

    /// Hides the window: it leaves the screen and the taskbar.
    pub fn hide(&self) {
        self.hidden.store(true, Ordering::Release);
        self.window.set_visible(false);
    }

    /// Whether the window is hidden: by [`Self::hide`], or from the start
    /// ([`StartOptions::hidden`]).
    #[must_use]
    pub fn is_hidden(&self) -> bool {
        self.hidden.load(Ordering::Acquire)
    }

    /// Whether the window is on the screen as far as the toolkit knows:
    /// not hidden and not minimised. Another window may cover it.
    #[must_use]
    pub fn is_shown(&self) -> bool {
        !self.is_hidden() && !self.window.info().is_minimized
    }

    /// Whether the window has the keyboard: it is the one in front.
    #[must_use]
    pub fn is_focused(&self) -> bool {
        self.is_shown() && self.window.info().is_focused
    }

    /// Runs `work` with the system's handle of the window in the next
    /// frames the window draws, until it answers `true`: what can only be
    /// done once the window shows. A window that is hidden draws none.
    pub fn when_drawn(&self, work: impl Fn(NativeWindow) -> bool + Send + 'static) {
        let window = self.window.clone();
        // The window keeps the callback until it is done.
        let _ = self
            .window
            .on_frame(move |_| !native(&window).is_some_and(&work));
    }

    /// The system's handle of the window; `None` before the system has
    /// made it.
    pub fn native(&self) -> Option<NativeWindow> {
        native(&self.window)
    }

    /// Makes the window fill the monitor it is on, without a frame and
    /// over the taskbar, or brings it back to the place, the size and the
    /// maximised state it had (lurq's borderless full screen, which is
    /// winit's: the system keeps where the window was). A window that is
    /// as asked already stays as it is.
    pub fn set_full_screen(&self, full_screen: bool) {
        self.window.set_full_screen(full_screen);
    }
}

impl core::fmt::Debug for Host {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("Host").finish_non_exhaustive()
    }
}

/// Where the root component leaves the [`Host`] for [`run_with`].
type HostSlot = Arc<Mutex<Option<Host>>>;

/// The properties of the root of a hosted window. They never change.
#[derive(Clone)]
struct HostedProps {
    model: ShellModel,
    form: Form,
    on_back: Option<OnBack>,
    on_wake: Option<OnWake>,
    on_close: Option<OnClose>,
    app_listener: AppListener,
    /// Whether the window starts hidden.
    hidden: bool,
    hold_shape: Option<HoldShape>,
    host: HostSlot,
}

/// The root is mounted once: its properties are the same for as long as
/// the window lives.
impl PartialEq for HostedProps {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.host, &other.host)
    }
}

/// The application, with what a host hangs on the window: a timer of no length
/// that runs the host's work on the window's thread, and the answer to a
/// close. On a desktop it also opens the window of a stream that was popped
/// out.
struct Hosted {
    /// Kept so that the timer lives as long as the window.
    _wake: Timeout,
    /// Kept so that the toolkit's own words follow the language.
    _speaks: Effect,
    /// A window was asked for the stream that is popped out now: it is
    /// asked for once each time a stream is popped out.
    pop_out_open: AtomicBool,
}

impl Component for Hosted {
    type Props = HostedProps;

    fn create(ctx: &mut Ctx) -> Self {
        let props = ctx.props::<HostedProps>().clone();
        let on_wake = props.on_wake;
        // A timeout that is started from another thread wakes the event
        // loop, which then runs it on its own thread.
        let timer = ctx.create_timeout(Duration::ZERO, move || {
            if let Some(on_wake) = &on_wake {
                on_wake();
            }
        });
        let window = ctx.window();
        if let Some(on_close) = props.on_close {
            window.on_close_requested(move |request| {
                if on_close() {
                    request.proceed();
                }
                // A request that is dropped keeps the window open.
            });
        }
        props.app_listener.listen(&window);
        let wake: OnWake = {
            let timer = timer.clone();
            Arc::new(move || timer.start())
        };
        // The words the toolkit writes by itself follow the language of the
        // window.
        let speaks = {
            let app = ctx.app_ref().clone();
            let model = props.model.clone();
            Effect::new(move || app.set_locale(Locale::for_tag(l10n::tag(model.language()))))
        };
        *props.host.lock().unwrap_or_else(PoisonError::into_inner) = Some(Host {
            window,
            wake,
            hidden: Arc::new(AtomicBool::new(props.hidden)),
        });
        Self {
            _wake: timer,
            _speaks: speaks,
            pop_out_open: AtomicBool::new(false),
        }
    }

    fn render(&self, ctx: &mut Ctx) -> impl Into<Element> {
        let props = ctx.props::<HostedProps>().clone();
        if props.form == Form::Phone {
            return form::phone(ctx, props.model, props.on_back);
        }
        follow_pop_out(
            ctx,
            &props.model,
            props.hold_shape.as_ref(),
            &self.pop_out_open,
        );
        ctx.mount::<Shell>(props.model)
    }
}

/// Opens the main window on `model` as a host wants it, and runs until it
/// is closed. It is [`run`] with what a platform shell adds: a place on
/// the screen, a start that leaves the focus where it is, a say in whether
/// a close closes, and a way to run its own work on the window's thread.
pub fn run_with(model: ShellModel, options: StartOptions) {
    main_window(&model, options).run();
}

/// [`run_with`] in an activity of Android, the one `android_main` is given:
/// the system makes the window there and says how large it is, so the place
/// and the size of the options count for nothing.
#[cfg(target_os = "android")]
pub fn run_in(activity: AndroidApp, model: ShellModel, options: StartOptions) {
    main_window(&model, options).run_in(activity);
}

/// The main window of [`run_with`] on `model`, complete and not opened: its
/// application, its tree, and what its host holds. Without a window of the
/// system it is what a test looks at.
pub fn mounted(model: &ShellModel, options: &StartOptions) -> (App, Tree, Option<Host>) {
    let mut app = options.form.app();
    if let Some(clipboard) = &options.clipboard {
        clipboard::install(&app, clipboard);
    }
    let mut tree = tree_with(options.on_gpu_memory.clone());
    let slot = HostSlot::default();
    tree.mount_root::<Hosted>(
        &mut app,
        HostedProps {
            model: model.clone(),
            form: options.form,
            on_back: options.on_back.clone(),
            on_wake: options.on_wake.clone(),
            on_close: options.on_close.clone(),
            app_listener: AppListener {
                on_link: options.on_link.clone(),
                on_state: options.on_app_state.clone(),
            },
            hidden: options.hidden,
            hold_shape: options.hold_shape.clone(),
            host: Arc::clone(&slot),
        },
    );
    let size = options.size.unwrap_or(options.form.size());
    open_complete(&mut tree, &mut app, Some(size));
    let host = slot.lock().unwrap_or_else(PoisonError::into_inner).take();
    #[cfg(feature = "mcp")]
    if let Some(mcp) = options.mcp.clone() {
        let window = host.as_ref().map(|host| host.window.clone());
        let handle = crate::mcp::enable(&mut tree, model, window, mcp);
        if handle.port() == 0 {
            eprintln!("parties: the MCP endpoint could not start");
        }
    }
    (app, tree, host)
}

/// [`mounted`] in the window of the system it opens in.
fn main_window(model: &ShellModel, options: StartOptions) -> WinitWindow {
    let (app, tree, host) = mounted(model, &options);
    if let Some(host) = &host {
        menu::name_the_menu(&app, host.clone());
    }
    if let (Some(host), Some(on_start)) = (host, options.on_start) {
        on_start(host);
    }

    let mut window = options
        .form
        .framed(WinitWindow::new(app, tree))
        // A hidden macOS application that took the focus would leave the
        // user in front of nothing.
        .with_start_without_focus(
            options.without_focus || (options.hidden && cfg!(target_os = "macos")),
        )
        .with_visible(!options.hidden);
    if let Some((width, height)) = options.size {
        window = window.with_size(width, height);
    }
    if let Some((x, y)) = options.position {
        window = window.with_position(x, y);
    }
    if let Some(on_moved) = options.on_moved {
        window = window.on_position_changed(on_moved);
    }
    if let Some(on_resized) = options.on_resized {
        window = window.on_size_changed(on_resized);
    }
    window
}
