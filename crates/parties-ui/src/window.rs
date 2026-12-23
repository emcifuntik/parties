//! The window the shell runs in: frameless, with the title bar drawn by the
//! shell itself, rendered with wgpu.
//!
//! [`run`] opens it on a view model, which is all a fixture needs.
//! [`run_with`] is for the platform shell, which also decides where the
//! window opens, whether it takes the focus, what a close does, and has
//! work of its own for the window's thread ([`StartOptions`], [`Host`]).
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
        menu::{ApplicationMenu, MenuBar},
        wgpu_render::WgpuRenderEngine,
        window::{AppEvent, WindowHandle},
        winit_shell::WinitWindow,
    },
    core::{Locale, effect::Effect},
    node::Element,
};

pub use crate::components::pop_out::{HoldShape, NativeWindow};
use crate::{
    PopOut, Shell, ShellModel,
    components::pop_out::{self, PopOutProps, native},
    l10n,
    model::{PopOutPlace, Proportions},
    theme,
    theme::metrics::{WINDOW_HEIGHT, WINDOW_MIN_HEIGHT, WINDOW_MIN_WIDTH, WINDOW_WIDTH},
};

/// A lurq app with the Parties fonts and typography roles installed.
pub fn app() -> App {
    let mut app = App::new();
    theme::install(&mut app);
    app
}

/// An empty tree that renders with wgpu (Direct3D 12 on Windows).
pub fn tree() -> Tree {
    tree_with(Renderer::Wgpu, None)
}

/// Which of lurq's renderers draws the window.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Renderer {
    /// lurq's wgpu renderer (Direct3D 12 on Windows).
    #[default]
    Wgpu,
    /// lurq's own Direct3D 12 renderer: Windows only; elsewhere the wgpu
    /// one draws.
    Dx12,
}

/// An empty tree that renders with `renderer` and has the keyframes of the
/// interface's motion. With `on_gpu_memory`, the wgpu renderer gives it
/// what it holds on the graphics card, at most every
/// [`GPU_MEMORY_INTERVAL`] while the window draws; the Direct3D 12
/// renderer has no such report and never calls it.
pub fn tree_with(renderer: Renderer, on_gpu_memory: Option<OnGpuMemory>) -> Tree {
    let mut tree = Tree::new();
    theme::motion::install(&mut tree);
    #[cfg(windows)]
    if renderer == Renderer::Dx12 {
        tree.set_render_engine_factory(
            || Box::new(lurq::app::dx12_render::Dx12RenderEngine::new()),
        );
        return tree;
    }
    #[cfg(not(windows))]
    let _ = renderer;
    tree.set_render_engine_factory(move || {
        let mut engine = WgpuRenderEngine::new();
        if let Some(on_report) = &on_gpu_memory {
            engine.add_frame_extension(GpuMemoryProbe::new(Arc::clone(on_report)));
        }
        Box::new(engine)
    });
    tree
}

/// How often [`StartOptions::on_gpu_memory`] is called at most. A window
/// that does not draw is not asked: the report is taken before a frame.
pub const GPU_MEMORY_INTERVAL: Duration = Duration::from_secs(5);

/// How many kinds of allocation a [`GpuMemory`] lists; the smallest of the
/// rest are summed into one line.
pub const MAX_GPU_MEMORY_KINDS: usize = 24;

/// What the window's renderer holds on the graphics card, as wgpu's
/// allocator reports it. It covers the textures and buffers lurq makes
/// through wgpu (atlases, layers and the glass's blur targets, images,
/// staging buffers), not the swap chain (the system's), nor what the
/// engine's codecs or the capture hold on their own devices.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct GpuMemory {
    /// Bytes of the memory blocks the allocator holds, used or not: what
    /// the process is charged.
    pub reserved: u64,
    /// Bytes of the allocations in those blocks.
    pub allocated: u64,
    /// The size of each block, in the allocator's order.
    pub blocks: Vec<u64>,
    /// The allocations by name, largest first, at most
    /// [`MAX_GPU_MEMORY_KINDS`].
    pub kinds: Vec<GpuAllocations>,
}

/// The allocations of one name in a [`GpuMemory`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct GpuAllocations {
    /// The label the resource was made with; "(others)" for the sum of the
    /// kinds that did not fit, "(unnamed)" for none.
    pub name: String,
    /// How many allocations have it.
    pub count: u32,
    /// Their bytes.
    pub bytes: u64,
}

impl GpuMemory {
    /// The report of an allocator: its totals, its blocks, and its
    /// allocations as names and sizes, summed by name.
    pub fn from_parts<'a>(
        reserved: u64,
        allocated: u64,
        blocks: impl IntoIterator<Item = u64>,
        allocations: impl IntoIterator<Item = (&'a str, u64)>,
    ) -> Self {
        let mut kinds: Vec<GpuAllocations> = Vec::new();
        for (name, size) in allocations {
            let name = if name.is_empty() { "(unnamed)" } else { name };
            match kinds.iter_mut().find(|kind| kind.name == name) {
                Some(kind) => {
                    kind.count = kind.count.saturating_add(1);
                    kind.bytes = kind.bytes.saturating_add(size);
                }
                None => kinds.push(GpuAllocations {
                    name: name.to_owned(),
                    count: 1,
                    bytes: size,
                }),
            }
        }
        kinds.sort_by(|a, b| b.bytes.cmp(&a.bytes).then_with(|| a.name.cmp(&b.name)));
        if kinds.len() > MAX_GPU_MEMORY_KINDS {
            let rest = kinds.split_off(MAX_GPU_MEMORY_KINDS - 1);
            kinds.push(GpuAllocations {
                name: "(others)".to_owned(),
                count: rest.iter().map(|kind| kind.count).sum(),
                bytes: rest.iter().map(|kind| kind.bytes).sum(),
            });
        }
        Self {
            reserved,
            allocated,
            blocks: blocks.into_iter().collect(),
            kinds,
        }
    }
}

/// Called with what the renderer holds on the graphics card.
pub type OnGpuMemory = Arc<dyn Fn(&GpuMemory) + Send + Sync>;

/// Takes the allocator's report before a frame, at most every
/// [`GPU_MEMORY_INTERVAL`].
struct GpuMemoryProbe {
    on_report: OnGpuMemory,
    last: Option<std::time::Instant>,
}

impl GpuMemoryProbe {
    fn new(on_report: OnGpuMemory) -> Self {
        Self {
            on_report,
            last: None,
        }
    }
}

impl lurq::app::wgpu_render::WgpuFrameExtension for GpuMemoryProbe {
    fn prepare(
        &mut self,
        gpu: &lurq::app::wgpu_render::SharedWgpuContext,
        _frame: lurq::app::wgpu_render::WgpuFrameInfo<'_>,
    ) {
        let now = std::time::Instant::now();
        if self
            .last
            .is_some_and(|last| now.duration_since(last) < GPU_MEMORY_INTERVAL)
        {
            return;
        }
        self.last = Some(now);
        // `None` on a back end without an allocator report (not Direct3D
        // 12 or Vulkan).
        if let Some(report) = gpu.device.generate_allocator_report() {
            let memory = GpuMemory::from_parts(
                report.total_reserved_bytes,
                report.total_allocated_bytes,
                report.blocks.iter().map(|block| block.size),
                report
                    .allocations
                    .iter()
                    .map(|allocation| (allocation.name.as_str(), allocation.size)),
            );
            (self.on_report)(&memory);
        }
    }
}

/// Applies the main window's settings: title, the design's size, the
/// smallest size the three-panel layout supports, and no system frame (the
/// shell draws the title bar and asks the system for rounded corners).
pub fn frameless(window: WinitWindow) -> WinitWindow {
    window
        .with_title(l10n::APP)
        .with_size(WINDOW_WIDTH, WINDOW_HEIGHT)
        .with_min_size(WINDOW_MIN_WIDTH, WINDOW_MIN_HEIGHT)
        .with_decorations(false)
        .with_rounded_corners(true)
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

/// Given a link the system opens the application with.
pub type OnLink = Arc<dyn Fn(String) + Send + Sync>;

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
    /// Make the window without showing it: it is in a tray only until
    /// [`Host::show`].
    pub hidden: bool,
    /// Asked on the window's thread when the user closes the window (the
    /// button of the title bar, Alt+F4, the taskbar): `true` closes it,
    /// which ends [`run_with`]; `false` keeps it open, for a host that
    /// hides it in a tray instead. Without it a close closes.
    pub on_close: Option<OnClose>,
    /// Given each link the system opens the running application with, on
    /// the window's thread: on macOS, where such a link is an event of the
    /// application and not an argument of a new process. The link that
    /// started the application comes this way too.
    pub on_link: Option<OnLink>,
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
    /// Which renderer draws the window.
    pub renderer: Renderer,
    /// Given what the renderer holds on the graphics card, at most every
    /// [`GPU_MEMORY_INTERVAL`] while the window draws (the wgpu renderer
    /// only).
    pub on_gpu_memory: Option<OnGpuMemory>,
    /// Keeps the window of a popped-out stream in the proportions of its
    /// picture while an edge is dragged. Without it nothing does.
    pub hold_shape: Option<HoldShape>,
    /// Serve lurq's MCP endpoint with the tools of [`crate::mcp`], for a
    /// test that drives the window. Without it nothing listens.
    #[cfg(feature = "mcp")]
    pub mcp: Option<crate::mcp::McpOptions>,
}

impl core::fmt::Debug for StartOptions {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("StartOptions")
            .field("position", &self.position)
            .field("size", &self.size)
            .field("without_focus", &self.without_focus)
            .field("hidden", &self.hidden)
            .field("renderer", &self.renderer)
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
    on_wake: Option<OnWake>,
    on_close: Option<OnClose>,
    on_link: Option<OnLink>,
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

/// The shell, with what a host hangs on the window: a timer of no length
/// that runs the host's work on the window's thread, and the answer to a
/// close. It also opens the window of a stream that was popped out.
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
        if let Some(on_link) = props.on_link {
            window.on_app_event(move |event| {
                if let AppEvent::OpenUrl(link) = event {
                    on_link(link.clone());
                }
            });
        }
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
        follow_pop_out(
            ctx,
            &props.model,
            props.hold_shape.as_ref(),
            &self.pop_out_open,
        );
        ctx.mount::<Shell>(props.model)
    }
}

/// Gives the application its name in the menu bar of macOS, and "Quit"
/// there its meaning: the application ends, where a close of its window may
/// only hide it. No other system draws this menu.
fn name_the_menu(app: &App, host: Host) {
    let menu = ApplicationMenu {
        name: l10n::APP.into(),
        ..ApplicationMenu::default()
    };
    let quit = menu.quit.id.clone();
    app.set_menu_bar(MenuBar {
        application: menu,
        menus: Vec::new(),
    });
    app.menu_controller().on_activate(move |item| {
        if *item == *quit {
            host.close();
        }
    });
}

/// Opens the main window on `model` as a host wants it, and runs until it
/// is closed. It is [`run`] with what a platform shell adds: a place on
/// the screen, a start that leaves the focus where it is, a say in whether
/// a close closes, and a way to run its own work on the window's thread.
pub fn run_with(model: ShellModel, options: StartOptions) {
    let mut app = app();
    let mut tree = tree_with(options.renderer, options.on_gpu_memory);
    let slot = HostSlot::default();
    #[cfg(feature = "mcp")]
    let tree_model = model.clone();
    tree.mount_root::<Hosted>(
        &mut app,
        HostedProps {
            model,
            on_wake: options.on_wake,
            on_close: options.on_close,
            on_link: options.on_link,
            hidden: options.hidden,
            hold_shape: options.hold_shape,
            host: Arc::clone(&slot),
        },
    );
    open_complete(&mut tree, &mut app, options.size);
    let host = slot.lock().unwrap_or_else(PoisonError::into_inner).take();
    #[cfg(feature = "mcp")]
    if let Some(mcp) = options.mcp {
        let window = host.as_ref().map(|host| host.window.clone());
        let handle = crate::mcp::enable(&mut tree, &tree_model, window, mcp);
        if handle.port() == 0 {
            eprintln!("parties: the MCP endpoint could not start");
        }
    }
    if let Some(host) = &host {
        name_the_menu(&app, host.clone());
    }
    if let (Some(host), Some(on_start)) = (host, options.on_start) {
        on_start(host);
    }

    let mut window = frameless(WinitWindow::new(app, tree))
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
    window.run();
}
