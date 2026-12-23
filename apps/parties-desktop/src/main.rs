//! `parties`: the Parties client for the desktop.
//!
//! `main` is the one place that opens a window. Everything it wires is in
//! the library (`parties_desktop`), where the tests run it without one.

// A release build is a program of the desktop: no console window comes up
// with it. A debug build keeps the console, for `--help` and for panics.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

// The MCP endpoint is for tests: a build that ships never has it.
#[cfg(all(feature = "mcp", not(debug_assertions)))]
compile_error!("the feature `mcp` is for tests: it does not go into a release build");

// Nor does it have the made-up language of the tests.
const _: () = assert!(
    cfg!(debug_assertions) || !parties_l10n::PSEUDO,
    "the feature `pseudo` of parties-l10n is for tests: it does not go into a release build"
);

use std::process::ExitCode;
use std::sync::Arc;
use std::time::Duration;

use parties_core::EngineConfig;
use parties_desktop::cli::{
    self, AudioArg, Invocation, KeystoreArg, Options, RendererArg, VideoArg,
};
use parties_desktop::instance::{self, Handover};
use parties_desktop::os::{self, SystemOptions};
use parties_desktop::paths::{self, DataDir};
use parties_desktop::platform::{AudioChoice, KeystoreChoice, VideoChoice};
use parties_desktop::policy::{self, Start};
use parties_desktop::shell::{Setup, Shell};
use parties_desktop::updates::UpdateSetup;
use parties_desktop::{logging, services::TrayEvent};
use parties_ui::window::{Host, Renderer, StartOptions};

/// How long the runtime gets to end its tasks after the client stopped.
const RUNTIME_SHUTDOWN: Duration = Duration::from_secs(5);

/// The allocator of a build that counts its heap (feature `heap-count`):
/// the system's, with the bytes it holds counted, for `--log-memory`.
#[cfg(feature = "heap-count")]
#[global_allocator]
static HEAP: cap::Cap<std::alloc::System> = cap::Cap::new(std::alloc::System, usize::MAX);

/// The bytes on the heap, in a build that counts them.
fn heap_bytes() -> Option<usize> {
    #[cfg(feature = "heap-count")]
    {
        Some(HEAP.allocated())
    }
    #[cfg(not(feature = "heap-count"))]
    {
        None
    }
}

/// Logs what `--log-memory` reports: the renderer's memory on the graphics
/// card, its largest kinds, and the heap.
fn log_memory(memory: &parties_ui::window::GpuMemory) {
    const MIB: f64 = 1024.0 * 1024.0;
    let mib = |bytes: u64| bytes as f64 / MIB;
    let kinds: Vec<String> = memory
        .kinds
        .iter()
        .map(|kind| format!("{} x{} {:.1}", kind.name, kind.count, mib(kind.bytes)))
        .collect();
    let blocks: Vec<String> = memory
        .blocks
        .iter()
        .map(|size| format!("{:.0}", mib(*size)))
        .collect();
    tracing::info!(
        heap_mib = heap_bytes().map(|bytes| format!("{:.1}", bytes as f64 / MIB)),
        gpu_reserved_mib = format!("{:.1}", mib(memory.reserved)),
        gpu_allocated_mib = format!("{:.1}", mib(memory.allocated)),
        gpu_blocks_mib = blocks.join(" "),
        gpu_kinds_mib = kinds.join("; "),
        "memory"
    );
}

fn main() -> ExitCode {
    match cli::parse(std::env::args().skip(1)) {
        Ok(Invocation::Help) => {
            print!("{}", cli::HELP);
            ExitCode::SUCCESS
        }
        Ok(Invocation::Version) => {
            println!("Parties {}", env!("CARGO_PKG_VERSION"));
            ExitCode::SUCCESS
        }
        // Alone, for a script: `parties-release manifest --data`.
        Ok(Invocation::DataVersion) => {
            println!("{}", parties_store::SCHEMA_VERSION);
            ExitCode::SUCCESS
        }
        Ok(Invocation::Run(options)) => match run(*options) {
            Ok(()) => ExitCode::SUCCESS,
            Err(error) => {
                tracing::error!(%error, "the client could not start");
                eprintln!("parties: {error}");
                ExitCode::FAILURE
            }
        },
        Err(error) => {
            eprintln!("parties: {error}\n\n{}", cli::HELP);
            ExitCode::from(2)
        }
    }
}

/// Brings a window that was closed to the menu bar back when the user goes
/// to the client: with a click in the Dock, or from the keyboard.
#[cfg(target_os = "macos")]
fn follow_the_dock(host: &Host) {
    let host = host.clone();
    os::macos::native::on_became_active(move || {
        if host.is_hidden() {
            host.show(true);
        }
    });
}

/// The data directory of this start: the one the command line names, made
/// absolute so that it means the same to a second start from another
/// folder, or the per-user default.
fn data_dir(options: &Options) -> Result<DataDir, String> {
    match &options.data_dir {
        Some(dir) => std::path::absolute(dir)
            .map(DataDir::custom)
            .map_err(|error| format!("--data-dir is not a usable path: {error}")),
        None => paths::default_root(|name| std::env::var_os(name))
            .map(DataDir::default_at)
            .ok_or_else(|| {
                "the system names no application data folder: start with --data-dir <DIR>"
                    .to_owned()
            }),
    }
}

fn run(options: Options) -> Result<(), String> {
    cli::allow_keystore(options.keystore, cfg!(debug_assertions))
        .map_err(|error| error.to_string())?;
    cli::allow_mcp(options.mcp, cfg!(feature = "mcp")).map_err(|error| error.to_string())?;
    let data = data_dir(&options)?;
    let keystore = match options.keystore {
        KeystoreArg::Os => KeystoreChoice::Os,
        KeystoreArg::File => KeystoreChoice::File,
    };
    if options.forget_identity {
        return parties_desktop::forget::forget_identity(&data, &keystore)
            .map_err(|error| format!("the identity could not be removed: {error}"));
    }
    data.create()
        .map_err(|error| format!("the data directory could not be made: {error}"))?;

    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .thread_name("parties-runtime")
        .build()
        .map_err(|error| format!("the runtime could not be started: {error}"))?;

    // One client per data directory: a second start hands over what it
    // was started with, and ends; a client that is ending is waited for.
    let pipe = instance::pipe_name(data.root());
    let handover = options
        .link
        .clone()
        .map_or(Handover::Activate, Handover::Link);
    let claimed = runtime.block_on(instance::claim_or_hand_over(
        &pipe,
        &handover,
        instance::TAKEOVER_TIMEOUT,
    ));
    let (listener, claim_error) = match claimed {
        Ok(instance::Start::Primary(listener)) => (Some(listener), None),
        Ok(instance::Start::HandedOver) => return Ok(()),
        Err(error @ instance::ClaimError::Stuck(_)) => {
            return Err(format!("the running client could not be reached: {error}"));
        }
        // Another account holds the pipe: it got nothing, and this client
        // is the first of its own account. Without the check the client
        // still runs; the log says why.
        Err(error) => (None, Some(error)),
    };

    let level = if options.verbose {
        tracing::Level::DEBUG
    } else {
        tracing::Level::INFO
    };
    if let Err(error) = logging::init(&data.logs(), level) {
        // A client without a log is better than no client.
        eprintln!("parties: {error}");
    }
    if let Some(error) = claim_error {
        tracing::warn!(%error, "running without the single-instance check");
    }

    let executable = std::env::current_exe().ok();
    let may_register = policy::may_register(data.is_default(), options.no_autostart_change);
    let updates = UpdateSetup::of_this_build(executable.as_deref(), may_register);
    #[cfg_attr(not(feature = "mcp"), expect(unused_mut, reason = "changed for --mcp"))]
    let (mut services, window) = os::system(&SystemOptions {
        hotkeys: !options.no_hotkeys,
        sounds: options.audio == AudioArg::System,
        notifications: !options.no_notifications,
        may_register,
        executable,
    });
    // A client a test drives leaves the user's desktop alone: the test
    // plays the clipboard, the dialogs, the file manager and the
    // notifications, and the window never comes to the front.
    #[cfg(feature = "mcp")]
    let (driven, mcp) = options
        .mcp
        .then(|| parties_desktop::driven::install(&mut services))
        .unzip();
    let setup = Setup {
        data,
        keystore,
        audio: match options.audio {
            AudioArg::System => AudioChoice::System,
            AudioArg::Speakers => AudioChoice::Speakers,
            AudioArg::None => AudioChoice::Silent,
        },
        video: match options.video {
            VideoArg::System => VideoChoice::System,
            VideoArg::Patterns => VideoChoice::Patterns,
            VideoArg::None => VideoChoice::Synthetic,
        },
        start: Start {
            by_system: options.autostart,
            with_link: options.link.is_some(),
        },
        may_register,
        start_with_system: options.start_with_system,
        updates,
        engine: EngineConfig::default(),
    };
    // A driven client that was told to leave the devices of the machine
    // alone gets devices its test plays, and says what it runs on.
    #[cfg(feature = "mcp")]
    let setup = match &driven {
        Some(driven) => driven.with_devices(setup),
        None => setup,
    };
    let shell = runtime
        .block_on(Shell::start(setup, services))
        .map_err(|error| error.to_string())?;

    let serving = listener.map(|listener| {
        let shell = shell.clone();
        runtime.spawn(listener.serve(move |handover| shell.handover(handover)))
    });

    // The tray icon belongs to this thread, which runs the window. On
    // macOS it is made when the window's loop runs for the first time, and
    // counts as there until then.
    let make_tray = {
        let shell = shell.clone();
        move || {
            let events = shell.clone();
            os::tray::create(Arc::new(move |event: TrayEvent| events.tray_event(event)))
                .inspect_err(|error| {
                    tracing::warn!(%error, "no tray icon: closing the window quits");
                })
                .is_ok()
        }
    };
    let tray_later = cfg!(target_os = "macos") && !options.no_tray;
    shell.set_tray_available(tray_later || (!options.no_tray && make_tray()));
    if let Some(link) = options.link {
        shell.open_link(link);
    }

    let start = StartOptions {
        position: options.position.or_else(|| shell.window_place()),
        size: None,
        without_focus: options.no_activate,
        // A start that goes straight to the tray never shows the window.
        hidden: shell.starts_hidden(),
        on_close: Some(Arc::new({
            let shell = shell.clone();
            move || {
                // "Quit" of the Dock, or the end of the session.
                #[cfg(target_os = "macos")]
                if !os::macos::app::closed_by_hand() {
                    return true;
                }
                shell.close_requested()
            }
        })),
        on_link: Some(Arc::new({
            let shell = shell.clone();
            move |link: String| match parties_desktop::links::check(&link) {
                Ok(link) => shell.open_link(link),
                Err(error) => tracing::warn!(%error, "the system gave a link that is none"),
            }
        })),
        on_start: Some(Box::new({
            let shell = shell.clone();
            #[cfg(all(feature = "mcp", windows))]
            let quiet = options.mcp && options.no_activate;
            // A driven client that was told where to be stays off the
            // main monitor, whatever is done to its windows.
            #[cfg(all(feature = "mcp", windows))]
            let fence = options.position.filter(|_| options.mcp);
            #[cfg(all(feature = "mcp", windows))]
            let driven = driven.clone();
            move |host: Host| {
                // The windows of a driven client that was told not to
                // take the focus never take it, whatever is done to them.
                #[cfg(all(feature = "mcp", windows))]
                if quiet && !os::windows::win32::never_take_focus() {
                    tracing::warn!("the window may take the focus when it changes its mode");
                }
                #[cfg(all(feature = "mcp", windows))]
                if let (Some(home), Some(driven)) = (fence, &driven)
                    && os::windows::win32::keep_off_the_main_monitor(home)
                {
                    driven.set_fence(Arc::new(|| {
                        os::windows::win32::fence_counts().map(|counts| {
                            parties_desktop::driven::Fence {
                                windows: counts.windows,
                                showing: counts.showing,
                                refused: counts.refused,
                                breaches: counts.breaches,
                            }
                        })
                    }));
                }
                window.attach(host.clone());
                #[cfg(target_os = "macos")]
                follow_the_dock(&host);
                // The first run of `on_wake` makes the tray icon.
                if tray_later {
                    host.wake();
                }
                shell.window_started(Arc::new(move || host.wake()));
            }
        })),
        on_wake: Some(Arc::new({
            let shell = shell.clone();
            let tray_waits = std::sync::atomic::AtomicBool::new(tray_later);
            move || {
                if tray_waits.swap(false, std::sync::atomic::Ordering::Relaxed) && !make_tray() {
                    shell.set_tray_available(false);
                    // It may have started hidden, with nothing that would
                    // bring it back.
                    shell.tray_event(TrayEvent::Open);
                }
                shell.run_ui();
                // The shell wakes the window when the language changed.
                os::tray::follow_language();
            }
        })),
        on_moved: Some(Box::new({
            let shell = shell.clone();
            #[cfg(feature = "mcp")]
            let driven = driven.clone();
            move |x, y| {
                #[cfg(feature = "mcp")]
                if let Some(driven) = &driven {
                    driven.window_moved(x, y);
                }
                shell.window_moved(x, y);
            }
        })),
        on_resized: Some(Box::new({
            let shell = shell.clone();
            #[cfg(feature = "mcp")]
            let driven = driven.clone();
            move |width, height| {
                #[cfg(feature = "mcp")]
                if let Some(driven) = &driven {
                    driven.window_resized(width, height);
                }
                shell.window_resized(width, height);
            }
        })),
        renderer: match options.renderer {
            RendererArg::Wgpu => Renderer::Wgpu,
            RendererArg::Dx12 => Renderer::Dx12,
        },
        on_gpu_memory: options
            .log_memory
            .then(|| -> parties_ui::window::OnGpuMemory { Arc::new(log_memory) }),
        // A stream that is popped out gets a window of its own, which
        // keeps the proportions of the stream.
        hold_shape: os::hold_shape(),
        #[cfg(feature = "mcp")]
        mcp,
    };
    parties_ui::window::run_with(shell.model(), start);

    // The window is closed: everything else follows. The data directory
    // is let go first, so that a start that comes now does not wait for
    // the engine to stop.
    shell.window_closed();
    if let Some(serving) = serving {
        serving.abort();
    }
    os::tray::remove();
    runtime.block_on(shell.stop());
    runtime.shutdown_timeout(RUNTIME_SHUTDOWN);
    Ok(())
}
