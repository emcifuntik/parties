//! The window the shell runs in: frameless, with the title bar drawn by the
//! shell itself, rendered with wgpu.
//!
//! [`run`] opens it on a view model, which is all a fixture needs.
//! [`run_with`] is for the platform shell, which also decides where the
//! window opens, whether it takes the focus, what a close does, and has
//! work of its own for the window's thread ([`StartOptions`], [`Host`]).

use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use lurq::{
    app::{
        App, Tree,
        component::Component,
        ctx::{Ctx, Timeout},
        wgpu_render::WgpuRenderEngine,
        window::WindowHandle,
        winit_shell::WinitWindow,
    },
    node::Element,
};

use crate::{
    Shell, ShellModel, theme,
    theme::metrics::{WINDOW_HEIGHT, WINDOW_MIN_HEIGHT, WINDOW_MIN_WIDTH, WINDOW_WIDTH},
};

/// The window title the taskbar shows.
pub const TITLE: &str = "Parties";

/// A lurq app with the Parties fonts and typography roles installed.
pub fn app() -> App {
    let mut app = App::new();
    theme::install(&mut app);
    app
}

/// An empty tree that renders with wgpu (Direct3D 12 on Windows).
pub fn tree() -> Tree {
    let mut tree = Tree::new();
    tree.set_render_engine_factory(|| Box::new(WgpuRenderEngine::new()));
    tree
}

/// Applies the main window's settings: title, the design's size, the
/// smallest size the three-panel layout supports, and no system frame (the
/// shell draws the title bar and asks the system for rounded corners).
pub fn frameless(window: WinitWindow) -> WinitWindow {
    window
        .with_title(TITLE)
        .with_size(WINDOW_WIDTH, WINDOW_HEIGHT)
        .with_min_size(WINDOW_MIN_WIDTH, WINDOW_MIN_HEIGHT)
        .with_decorations(false)
        .with_rounded_corners(true)
}

/// Opens the main window on `model` and runs until it is closed.
pub fn run(model: ShellModel) {
    let mut app = app();
    let mut tree = tree();
    tree.mount_root::<Shell>(&mut app, model);
    frameless(WinitWindow::new(app, tree)).run();
}

/// Work of the host, run on the window's thread.
pub type OnWake = Arc<dyn Fn() + Send + Sync>;

/// The host's answer to a close: `true` closes the window.
pub type OnClose = Arc<dyn Fn() -> bool + Send + Sync>;

/// What a host (the platform shell) gives the main window when it starts
/// it. The default is what [`run`] does.
#[derive(Default)]
pub struct StartOptions {
    /// Where the window opens, in physical pixels of the screen; the
    /// system's choice when `None`.
    pub position: Option<(i32, i32)>,
    /// The size of the window in logical pixels; the design's when `None`.
    pub size: Option<(u32, u32)>,
    /// Open the window without giving it the keyboard focus.
    pub without_focus: bool,
    /// Minimise the window as soon as it is open.
    pub minimized: bool,
    /// Asked on the window's thread when the user closes the window (the
    /// button of the title bar, Alt+F4, the taskbar): `true` closes it,
    /// which ends [`run_with`]; `false` keeps it open, for a host that
    /// hides it in a tray instead. Without it a close closes.
    pub on_close: Option<OnClose>,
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
}

impl core::fmt::Debug for StartOptions {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("StartOptions")
            .field("position", &self.position)
            .field("size", &self.size)
            .field("without_focus", &self.without_focus)
            .field("minimized", &self.minimized)
            .finish_non_exhaustive()
    }
}

/// The main window as its host holds it. Everything here may be called
/// from any thread; the window acts on it on its own.
#[derive(Clone)]
pub struct Host {
    window: WindowHandle,
    wake: OnWake,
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

    /// Minimises the window, or brings it back from the taskbar.
    pub fn set_minimized(&self, minimized: bool) {
        self.window.set_minimized(minimized);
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
    on_wake: Option<OnWake>,
    on_close: Option<OnClose>,
    host: HostSlot,
}

/// The root is mounted once: its properties are the same for as long as
/// the window lives.
impl PartialEq for HostedProps {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.host, &other.host)
    }
}

/// The shell, with what a host hangs on the window: a timer of no length
/// that runs the host's work on the window's thread, and the answer to a
/// close.
struct Hosted {
    /// Kept so that the timer lives as long as the window.
    _wake: Timeout,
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
        let wake: OnWake = {
            let timer = timer.clone();
            Arc::new(move || timer.start())
        };
        *props.host.lock().unwrap_or_else(PoisonError::into_inner) = Some(Host { window, wake });
        Self { _wake: timer }
    }

    fn render(&self, ctx: &mut Ctx) -> impl Into<Element> {
        let model = ctx.props::<HostedProps>().model.clone();
        ctx.mount::<Shell>(model)
    }
}

/// Opens the main window on `model` as a host wants it, and runs until it
/// is closed. It is [`run`] with what a platform shell adds: a place on
/// the screen, a start that leaves the focus where it is, a say in whether
/// a close closes, and a way to run its own work on the window's thread.
pub fn run_with(model: ShellModel, options: StartOptions) {
    let mut app = app();
    let mut tree = tree();
    let slot = HostSlot::default();
    tree.mount_root::<Hosted>(
        &mut app,
        HostedProps {
            model,
            on_wake: options.on_wake,
            on_close: options.on_close,
            host: Arc::clone(&slot),
        },
    );
    let host = slot.lock().unwrap_or_else(PoisonError::into_inner).take();
    if let Some(host) = host {
        if options.minimized {
            host.set_minimized(true);
        }
        if let Some(on_start) = options.on_start {
            on_start(host);
        }
    }

    let mut window =
        frameless(WinitWindow::new(app, tree)).with_start_without_focus(options.without_focus);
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
    window.run();
}
