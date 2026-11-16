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

/// An empty tree that renders with `renderer`. With `on_gpu_memory`, the
/// wgpu renderer gives it what it holds on the graphics card, at most
/// every [`GPU_MEMORY_INTERVAL`] while the window draws; the Direct3D 12
/// renderer has no such report and never calls it.
pub fn tree_with(renderer: Renderer, on_gpu_memory: Option<OnGpuMemory>) -> Tree {
    let mut tree = Tree::new();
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
    /// Which renderer draws the window.
    pub renderer: Renderer,
    /// Given what the renderer holds on the graphics card, at most every
    /// [`GPU_MEMORY_INTERVAL`] while the window draws (the wgpu renderer
    /// only).
    pub on_gpu_memory: Option<OnGpuMemory>,
}

impl core::fmt::Debug for StartOptions {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("StartOptions")
            .field("position", &self.position)
            .field("size", &self.size)
            .field("without_focus", &self.without_focus)
            .field("minimized", &self.minimized)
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
    let mut tree = tree_with(options.renderer, options.on_gpu_memory);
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
