//! The two windows the client's memory is measured against
//! (docs/architecture/08-client-design.md section 9.1):
//!
//! - `--mode wgpu` (the default): a bare window with a wgpu surface, set up
//!   as lurq sets up its own (the adapter it asks for, the same format,
//!   present mode and frame latency), cleared once and then left alone.
//!   What a process with this graphics card and this surface costs before
//!   any toolkit draws anything.
//! - `--mode lurq`: lurq's window with nothing in it, rendered by the same
//!   engine the client uses. What lurq costs before the client adds
//!   anything.
//!
//! ```text
//! cargo run -p parties-ui --example memory_baseline -- --seconds 30 --position 40,40
//! ```
//!
//! Options:
//!
//! - `--mode wgpu|lurq`.
//! - `--backend dx12|vulkan`: the wgpu back end (`wgpu` mode only; lurq
//!   draws with Direct3D 12 on Windows).
//! - `--memory-hints performance|memory`: what wgpu sizes its memory
//!   blocks for (`wgpu` mode only; lurq asks for `memory`, which is the
//!   default here too).
//! - `--touch`: after the first frame, make one small texture and write one
//!   buffer, so that the allocator takes its first blocks of device and of
//!   upload memory, as any real window does.
//! - `--seconds <n>`: close after `n` seconds (30 when omitted).
//! - `--position <x>,<y>`: where the window opens, in screen pixels.
//!
//! It prints its process id first, then what wgpu's allocator holds, so that
//! the system's counters can be read for it while it stays open.

use std::{
    sync::Arc,
    time::{Duration, Instant},
};

use lurq::{
    app::{
        App,
        component::Component,
        ctx::{Ctx, Timeout},
        winit_shell::WinitWindow,
    },
    components::Stack,
    node::Element,
};
use parties_ui::window::{self, GpuMemory};
use winit::{
    application::ApplicationHandler,
    dpi::{LogicalSize, PhysicalPosition},
    event::WindowEvent,
    event_loop::{ActiveEventLoop, ControlFlow, EventLoop},
    window::{Window, WindowId},
};

/// The client window's size at its start, in logical pixels.
const WIDTH: f64 = 1440.0;
const HEIGHT: f64 = 900.0;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    Wgpu,
    Lurq,
}

struct Options {
    mode: Mode,
    backends: wgpu::Backends,
    hints: wgpu::MemoryHints,
    touch: bool,
    seconds: u64,
    position: Option<(i32, i32)>,
}

fn usage(problem: &str) -> ! {
    eprintln!("{problem}");
    eprintln!(
        "usage: memory_baseline [--mode wgpu|lurq] [--backend dx12|vulkan] [--memory-hints performance|memory] [--touch] [--seconds <n>] [--position <x>,<y>]"
    );
    std::process::exit(2);
}

fn parse_options() -> Options {
    let mut options = Options {
        mode: Mode::Wgpu,
        backends: wgpu::Backends::DX12,
        hints: wgpu::MemoryHints::MemoryUsage,
        touch: false,
        seconds: 30,
        position: None,
    };
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        let mut value = |name: &str| {
            args.next()
                .unwrap_or_else(|| usage(&format!("{name} needs a value")))
        };
        match arg.as_str() {
            "--mode" => {
                options.mode = match value("--mode").as_str() {
                    "wgpu" => Mode::Wgpu,
                    "lurq" => Mode::Lurq,
                    other => usage(&format!("unknown mode {other}")),
                };
            }
            "--backend" => {
                options.backends = match value("--backend").as_str() {
                    "dx12" => wgpu::Backends::DX12,
                    "vulkan" => wgpu::Backends::VULKAN,
                    other => usage(&format!("unknown back end {other}")),
                };
            }
            "--memory-hints" => {
                options.hints = match value("--memory-hints").as_str() {
                    "performance" => wgpu::MemoryHints::Performance,
                    "memory" => wgpu::MemoryHints::MemoryUsage,
                    other => usage(&format!("unknown memory hints {other}")),
                };
            }
            "--touch" => options.touch = true,
            "--seconds" => {
                options.seconds = value("--seconds")
                    .parse()
                    .unwrap_or_else(|_| usage("--seconds takes whole seconds"));
            }
            "--position" => {
                let text = value("--position");
                options.position = text
                    .split_once(',')
                    .and_then(|(x, y)| Some((x.trim().parse().ok()?, y.trim().parse().ok()?)))
                    .or_else(|| usage("--position takes <x>,<y>"));
            }
            other => usage(&format!("unknown option {other}")),
        }
    }
    options
}

/// Prints what wgpu's allocator holds, one line.
fn print_memory(memory: &GpuMemory) {
    const MIB: f64 = 1024.0 * 1024.0;
    let blocks: Vec<String> = memory
        .blocks
        .iter()
        .map(|size| format!("{:.0}", *size as f64 / MIB))
        .collect();
    let kinds: Vec<String> = memory
        .kinds
        .iter()
        .map(|kind| {
            format!(
                "{} x{} {:.2}",
                kind.name,
                kind.count,
                kind.bytes as f64 / MIB
            )
        })
        .collect();
    println!(
        "allocator: reserved {:.1} MiB in blocks [{}], allocated {:.2} MiB: {}",
        memory.reserved as f64 / MIB,
        blocks.join(" "),
        memory.allocated as f64 / MIB,
        kinds.join("; ")
    );
}

fn main() {
    let options = parse_options();
    println!("pid {}", std::process::id());
    match options.mode {
        Mode::Wgpu => run_wgpu(options),
        Mode::Lurq => run_lurq(&options),
    }
}

/// Nothing at all: the root of the empty lurq window. Its property is how
/// many seconds the window stays open.
struct Blank {
    _close: Timeout,
}

impl Component for Blank {
    type Props = u64;

    fn create(ctx: &mut Ctx) -> Self {
        let seconds = *ctx.props::<u64>();
        let close = ctx.create_timeout(Duration::from_secs(seconds), || std::process::exit(0));
        close.start();
        Self { _close: close }
    }

    fn render(&self, _ctx: &mut Ctx) -> impl Into<Element> {
        Stack::new()
    }
}

fn run_lurq(options: &Options) {
    let mut app = App::new();
    let mut tree = window::tree_with(window::Renderer::Wgpu, Some(Arc::new(print_memory)));
    tree.mount_root::<Blank>(&mut app, options.seconds);
    let mut shell = window::frameless(WinitWindow::new(app, tree)).with_start_without_focus(true);
    if let Some((x, y)) = options.position {
        shell = shell.with_position(x, y);
    }
    shell.run();
}

/// The device and the surface of the bare window.
struct Gpu {
    surface: wgpu::Surface<'static>,
    device: wgpu::Device,
    queue: wgpu::Queue,
    config: wgpu::SurfaceConfiguration,
    /// What `--touch` made; kept as long as the window.
    _touched: Option<(wgpu::Texture, wgpu::Buffer)>,
}

struct Bare {
    options: Options,
    window: Option<Arc<Window>>,
    gpu: Option<Gpu>,
    deadline: Instant,
    frames: u32,
}

impl Bare {
    fn open(&mut self, event_loop: &ActiveEventLoop) {
        let mut attributes = Window::default_attributes()
            .with_title("memory baseline")
            .with_inner_size(LogicalSize::new(WIDTH, HEIGHT))
            .with_decorations(false)
            .with_active(false);
        if let Some((x, y)) = self.options.position {
            attributes = attributes.with_position(PhysicalPosition::new(x, y));
        }
        let window = Arc::new(
            event_loop
                .create_window(attributes)
                .unwrap_or_else(|error| usage(&format!("no window: {error}"))),
        );
        let mut descriptor = wgpu::InstanceDescriptor::new_without_display_handle();
        descriptor.backends = self.options.backends;
        let instance = wgpu::Instance::new(descriptor);
        let surface = instance
            .create_surface(Arc::clone(&window))
            .unwrap_or_else(|error| usage(&format!("no surface: {error}")));
        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::default(),
            compatible_surface: Some(&surface),
            force_fallback_adapter: false,
            apply_limit_buckets: false,
        }))
        .unwrap_or_else(|error| usage(&format!("no adapter: {error}")));
        println!("adapter: {:?}", adapter.get_info());
        let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            label: Some("memory_baseline"),
            memory_hints: self.options.hints.clone(),
            ..Default::default()
        }))
        .unwrap_or_else(|error| usage(&format!("no device: {error}")));
        let caps = surface.get_capabilities(&adapter);
        let format = caps
            .formats
            .iter()
            .copied()
            .find(|format| format.remove_srgb_suffix() == *format)
            .unwrap_or(caps.formats[0]);
        let size = window.inner_size();
        // As lurq configures its surface.
        let config = wgpu::SurfaceConfiguration {
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            format,
            width: size.width.max(1),
            height: size.height.max(1),
            present_mode: wgpu::PresentMode::Fifo,
            alpha_mode: caps.alpha_modes[0],
            view_formats: vec![],
            desired_maximum_frame_latency: 1,
            color_space: wgpu::SurfaceColorSpace::Auto,
        };
        surface.configure(&device, &config);
        println!("surface: {}x{} {format:?}", config.width, config.height);
        self.window = Some(window);
        self.gpu = Some(Gpu {
            surface,
            device,
            queue,
            config,
            _touched: None,
        });
    }

    fn draw(&mut self) {
        let Some(gpu) = &mut self.gpu else {
            return;
        };
        let frame = match gpu.surface.get_current_texture() {
            wgpu::CurrentSurfaceTexture::Success(frame)
            | wgpu::CurrentSurfaceTexture::Suboptimal(frame) => frame,
            _ => {
                gpu.surface.configure(&gpu.device, &gpu.config);
                return;
            }
        };
        let view = frame
            .texture
            .create_view(&wgpu::TextureViewDescriptor::default());
        let mut encoder = gpu
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
        {
            let _pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("clear"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color {
                            r: 0.05,
                            g: 0.05,
                            b: 0.07,
                            a: 1.0,
                        }),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
        }
        gpu.queue.submit([encoder.finish()]);
        gpu.queue.present(frame);
        self.frames += 1;
        if self.frames == 1 && self.options.touch {
            let texture = gpu.device.create_texture(&wgpu::TextureDescriptor {
                label: Some("touch_texture"),
                size: wgpu::Extent3d {
                    width: 4,
                    height: 4,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                texture_binding_view_dimension: None,
                format: wgpu::TextureFormat::Rgba8Unorm,
                usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
                view_formats: &[],
            });
            let buffer = gpu.device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("touch_buffer"),
                size: 256,
                usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            gpu.queue.write_buffer(&buffer, 0, &[0; 256]);
            gpu.queue.submit([]);
            gpu._touched = Some((texture, buffer));
        }
        if let Some(report) = gpu.device.generate_allocator_report() {
            print_memory(&GpuMemory::from_parts(
                report.total_reserved_bytes,
                report.total_allocated_bytes,
                report.blocks.iter().map(|block| block.size),
                report
                    .allocations
                    .iter()
                    .map(|allocation| (allocation.name.as_str(), allocation.size)),
            ));
        }
    }
}

impl ApplicationHandler for Bare {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.window.is_none() {
            self.open(event_loop);
            if let Some(window) = &self.window {
                window.request_redraw();
            }
        }
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _id: WindowId, event: WindowEvent) {
        match event {
            WindowEvent::CloseRequested => event_loop.exit(),
            WindowEvent::Resized(size) => {
                if let Some(gpu) = &mut self.gpu {
                    gpu.config.width = size.width.max(1);
                    gpu.config.height = size.height.max(1);
                    gpu.surface.configure(&gpu.device, &gpu.config);
                }
            }
            WindowEvent::RedrawRequested => {
                self.draw();
                // A second frame, so that `--touch` is in the report.
                if self.frames == 1
                    && let Some(window) = &self.window
                {
                    window.request_redraw();
                }
            }
            _ => {}
        }
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        if Instant::now() >= self.deadline {
            event_loop.exit();
        } else {
            event_loop.set_control_flow(ControlFlow::WaitUntil(self.deadline));
        }
    }
}

fn run_wgpu(options: Options) {
    let event_loop =
        EventLoop::new().unwrap_or_else(|error| usage(&format!("no event loop: {error}")));
    let deadline = Instant::now() + Duration::from_secs(options.seconds);
    let mut bare = Bare {
        options,
        window: None,
        gpu: None,
        deadline,
        frames: 0,
    };
    if let Err(error) = event_loop.run_app(&mut bare) {
        eprintln!("the event loop ended: {error}");
    }
}
