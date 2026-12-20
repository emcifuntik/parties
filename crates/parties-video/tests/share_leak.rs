//! Graphics memory across shares: start a share of a screen the way the
//! client does (a [`ScreenSource`], its scaler and preview reader, the
//! real send pipeline with the built-in codecs, a size ceiling so that the
//! scaler works, a reader of the preview, a new size box and a new codec
//! now and then so that encoders are made anew), let it send for a while,
//! stop it, drop everything, and again. After each round the process's
//! use of the adapter's local memory is read; a share must give back what
//! it took.
//!
//! # What is measured, and what is not
//!
//! The asserted figure is the process's own use of the adapter's local
//! memory as DXGI reports it (`IDXGIAdapter3::QueryVideoMemoryInfo`,
//! `CurrentUsage`): every allocation of the process's devices, the
//! encoder's included. With `PARTIES_LEAK_COUNTER=1` two more are printed:
//! the system's counter the client was first measured with
//! (`\GPU Process Memory(pid_*)\Dedicated Usage`), and the memory used on
//! the whole adapter, from `nvidia-smi` where there is one.
//!
//! The counter grows by one frame-pool buffer of the captured size with
//! every share (2026-11-16: +31.9 MiB at 3840x2160), and with nothing but
//! a capture session in the round: Windows Graphics Capture leaves one
//! buffer of each pool it filled charged to the process after the session,
//! the pool and the device are closed and gone. Neither the process's use
//! nor the adapter's moves with it, so no memory is held: the counter
//! misattributes. See `docs/rust-rewrite/08-client-design.md` section 9.1.
//!
//! Ignored: it captures a screen (or a window) and opens the GPU's
//! encoder. Run it on purpose, on Windows, with
//!
//! ```text
//! cargo test -p parties-video --test share_leak -- --ignored --nocapture --test-threads 1
//! ```
//!
//! What runs can be narrowed, to find which part holds memory:
//!
//! - `PARTIES_LEAK_TARGET=window`: the first window the picker offers
//!   instead of the primary display.
//! - `PARTIES_LEAK_ENCODER=software` (the software codecs), `none` (no
//!   pipeline: the test thread pulls the frames itself).
//! - `PARTIES_LEAK_SCALER=0`: no scaler and no size ceiling: the encoder
//!   is handed the capture ring's textures.
//! - `PARTIES_LEAK_PREVIEW=0`: nobody reads the preview.
//! - `PARTIES_LEAK_CHURN=0`: one encoder per share.
//! - `PARTIES_LEAK_ROUNDS`, `PARTIES_LEAK_SECONDS`: how many shares, how
//!   long each.
//!
//! No window is opened.

#![cfg(windows)]

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use parties_encdec::{Codec, CodecSet};
use parties_proto::ids::TrackId;
use parties_video::sizing::Scale;
use parties_video::source::windows::screen::{CaptureTarget, ScreenSource};
use parties_video::source::windows::{create_d3d11_device, enumerate};
use parties_video::{
    CapturedFrame, Codecs, FrameTransport, GpuPreview, OutgoingFrame, SendConfig, SendPipeline,
    SourceError, SourceKind, SourceRequest, VideoSource,
};
use windows::Win32::Graphics::Dxgi::{
    CreateDXGIFactory1, DXGI_MEMORY_SEGMENT_GROUP_LOCAL, DXGI_QUERY_VIDEO_MEMORY_INFO,
    IDXGIAdapter3, IDXGIFactory1,
};
use windows::core::Interface;

/// Memory the rounds after the first may add, in bytes: less than one
/// BGRA texture of 1280x720 (3.5 MiB), far less than one of the captured
/// size.
const TOLERANCE: i64 = 3 * 1024 * 1024;

/// How long after a share the memory is read.
const SETTLE: Duration = Duration::from_millis(500);

/// The process's use of the local memory of the adapter that has most of
/// it: the one the shares run on (the default adapter, which on a machine
/// of several is not always the first DXGI lists).
fn gpu_memory() -> u64 {
    let mut most = 0;
    // SAFETY: the factory is created with no arguments; it and the adapters
    // are live COM objects for the length of the calls; `info` is valid to
    // write to.
    #[allow(unsafe_code)]
    unsafe {
        let factory: IDXGIFactory1 = CreateDXGIFactory1().expect("a DXGI factory");
        let mut index = 0;
        while let Ok(adapter) = factory.EnumAdapters1(index) {
            index += 1;
            let Ok(adapter) = adapter.cast::<IDXGIAdapter3>() else {
                continue;
            };
            let mut info = DXGI_QUERY_VIDEO_MEMORY_INFO::default();
            if adapter
                .QueryVideoMemoryInfo(0, DXGI_MEMORY_SEGMENT_GROUP_LOCAL, &mut info)
                .is_ok()
            {
                most = most.max(info.CurrentUsage);
            }
        }
    }
    most
}

/// The system's counter of the process's dedicated GPU memory, summed
/// over its adapters; `None` when it cannot be read.
fn dedicated_usage_counter() -> Option<u64> {
    let pid = std::process::id();
    let script = format!(
        "((Get-Counter '\\GPU Process Memory(pid_{pid}_*)\\Dedicated Usage').CounterSamples \
         | Measure-Object -Property CookedValue -Sum).Sum"
    );
    let output = std::process::Command::new("powershell")
        .args(["-NoProfile", "-NonInteractive", "-Command", &script])
        .output()
        .ok()?;
    let value: f64 = String::from_utf8_lossy(&output.stdout)
        .trim()
        .parse()
        .ok()?;
    Some(value as u64)
}

/// The memory used on the whole of the first NVIDIA adapter, by every
/// process, in MiB; `None` without `nvidia-smi`.
fn adapter_used_mib() -> Option<u64> {
    let output = std::process::Command::new("nvidia-smi")
        .args(["--query-gpu=memory.used", "--format=csv,noheader,nounits"])
        .output()
        .ok()?;
    String::from_utf8_lossy(&output.stdout)
        .lines()
        .next()?
        .trim()
        .parse()
        .ok()
}

fn mib(bytes: i64) -> f64 {
    bytes as f64 / (1024.0 * 1024.0)
}

fn env_or(name: &str, default: &str) -> String {
    std::env::var(name).unwrap_or_else(|_| default.to_owned())
}

/// A transport that drops every frame, as delivered.
struct Discard(Arc<AtomicU64>);

impl FrameTransport for Discard {
    fn send_frame(&mut self, frame: OutgoingFrame) {
        self.0.fetch_add(1, Ordering::Relaxed);
        frame.completion.delivered();
    }
}

/// The client's preview tee, as far as the GPU sees it
/// (`parties-core/src/video/preview.rs`): every frame on the GPU is
/// offered to a [`GpuPreview`] on the capture thread, as while the window
/// shows the user's own stream, and the newest picture read back is kept.
struct Tee {
    source: Box<dyn VideoSource>,
    preview: Option<GpuPreview>,
    kept: Option<CapturedFrame>,
    pictures: Arc<AtomicU64>,
}

impl VideoSource for Tee {
    fn kind(&self) -> SourceKind {
        self.source.kind()
    }

    fn start(&mut self, request: &SourceRequest) -> Result<(), SourceError> {
        self.source.start(request)
    }

    fn next_frame(&mut self, timeout: Duration) -> Result<Option<CapturedFrame>, SourceError> {
        let frame = self.source.next_frame(timeout)?;
        if let Some(preview) = &mut self.preview {
            let picture = match &frame {
                Some(frame) => preview.offer(&frame.frame, frame.capture_us),
                None => preview.poll(),
            };
            if let Some(picture) = picture {
                self.pictures.fetch_add(1, Ordering::Relaxed);
                self.kept = Some(picture);
            }
        }
        Ok(frame)
    }

    fn set_rate(&mut self, fps: u32) {
        self.source.set_rate(fps);
    }

    fn last_frame_used(&mut self, used: bool) {
        self.source.last_frame_used(used);
    }

    fn stop(&mut self) {
        self.source.stop();
        if let Some(preview) = &mut self.preview {
            preview.stop();
        }
        self.kept = None;
    }
}

/// What one round runs.
#[derive(Clone, Debug)]
struct Parts {
    target: CaptureTarget,
    encoder: String,
    scaler: bool,
    preview: bool,
    churn: bool,
    run_for: Duration,
}

/// The source pulled by the test thread, without a pipeline.
fn capture_only(mut tee: Tee, run_for: Duration) -> String {
    tee.start(&SourceRequest {
        fps: 30,
        max_size: None,
    })
    .expect("the source starts");
    let end = Instant::now() + run_for;
    let mut frames = 0_u64;
    while Instant::now() < end {
        if tee
            .next_frame(Duration::from_millis(100))
            .expect("the source goes on")
            .is_some()
        {
            frames += 1;
        }
    }
    tee.stop();
    format!(
        "captured {frames}, preview pictures {}",
        tee.pictures.load(Ordering::Relaxed)
    )
}

/// One share, from making the source to dropping everything.
fn share(parts: &Parts) -> String {
    let source = ScreenSource::new(parts.target, None).expect("Windows Graphics Capture");
    let device = source.device_handle();
    let scaler = source.scaler_factory();
    let reader = source.preview_reader_factory();
    let pictures = Arc::new(AtomicU64::new(0));
    let tee = Tee {
        source: Box::new(source),
        preview: parts.preview.then(|| GpuPreview::new(Some(reader))),
        kept: None,
        pictures: Arc::clone(&pictures),
    };
    if parts.encoder == "none" {
        return capture_only(tee, parts.run_for);
    }

    let mut config = SendConfig::new(TrackId(1));
    config.fps = 30;
    config.target_bitrate_bps = 8_000_000;
    config.device = Some(device);
    if parts.scaler {
        config.scaler = Some(scaler);
        config.max_size = Some((1920, 1080));
    }
    let codecs = if parts.encoder == "software" {
        Codecs::software()
    } else {
        Codecs::builtin()
    };
    let sent = Arc::new(AtomicU64::new(0));
    let mut pipeline = SendPipeline::start(
        config,
        Box::new(tee),
        codecs,
        Box::new(Discard(Arc::clone(&sent))),
    )
    .expect("the pipeline starts");
    let started = Instant::now();
    let mut stats = pipeline.stats();
    let mut turn = 0_u32;
    while started.elapsed() < parts.run_for {
        std::thread::sleep(Duration::from_millis(100));
        stats = pipeline.stats();
        turn += 1;
        if parts.churn && turn.is_multiple_of(4) {
            // What the session tells a running pipeline: a new size box,
            // a new codec. Each makes a new encoder.
            match turn / 4 % 4 {
                0 => pipeline.set_codecs(Codec::Av1, CodecSet::ALL),
                1 if parts.scaler => pipeline.set_scale(Scale::Full, Some((1280, 720))),
                2 => pipeline.set_codecs(Codec::H264, CodecSet::ALL),
                3 if parts.scaler => pipeline.set_scale(Scale::Full, Some((1920, 1080))),
                _ => {}
            }
        }
    }
    let during = gpu_memory();
    pipeline.stop();
    drop(pipeline);
    format!(
        "{:.1} MiB during; sent {}, encoders {}, last {:?} {}x{}, encode max {} us, \
         scaled {}, preview pictures {}",
        mib(during as i64),
        sent.load(Ordering::Relaxed),
        stats.encoders_created,
        stats.encoder.map(|info| (info.backend, info.codec)),
        stats.width,
        stats.height,
        stats.encode_max_us,
        stats.gpu_frames_scaled,
        pictures.load(Ordering::Relaxed)
    )
}

fn parts() -> Parts {
    let target = if env_or("PARTIES_LEAK_TARGET", "monitor") == "window" {
        let window = enumerate::windows()
            .into_iter()
            .next()
            .expect("a window to share");
        println!("window {window:?}");
        CaptureTarget::Window(window.id)
    } else {
        let screens = enumerate::screens();
        let screen = screens
            .iter()
            .find(|screen| screen.primary)
            .or_else(|| screens.first())
            .cloned()
            .expect("a display");
        println!("screen {screen:?}");
        CaptureTarget::Monitor(screen.id)
    };
    let seconds: u64 = env_or("PARTIES_LEAK_SECONDS", "2").parse().unwrap_or(2);
    Parts {
        target,
        encoder: env_or("PARTIES_LEAK_ENCODER", "builtin"),
        scaler: env_or("PARTIES_LEAK_SCALER", "1") != "0",
        preview: env_or("PARTIES_LEAK_PREVIEW", "1") != "0",
        churn: env_or("PARTIES_LEAK_CHURN", "1") != "0",
        run_for: Duration::from_secs(seconds),
    }
}

#[test]
#[ignore = "needs a screen and a GPU: it captures the display and opens the encoder"]
fn shares_give_back_their_graphics_memory() {
    let parts = parts();
    let rounds: usize = env_or("PARTIES_LEAK_ROUNDS", "8")
        .parse::<usize>()
        .unwrap_or(8)
        .max(2);
    let others = env_or("PARTIES_LEAK_COUNTER", "0") != "0";
    println!("{parts:?}, {rounds} rounds");
    // The window's renderer keeps a device of its own on the adapter for
    // as long as the client runs; so does this test.
    let _kept = create_d3d11_device().expect("a Direct3D 11 device");
    let before = gpu_memory();
    println!("before: {:.1} MiB", mib(before as i64));
    let mut after = Vec::with_capacity(rounds);
    for round in 1..=rounds {
        let what = share(&parts);
        std::thread::sleep(SETTLE);
        let used = gpu_memory();
        let previous = after.last().copied().unwrap_or(before);
        let others = if others {
            format!(
                "; counter {}, adapter {}",
                dedicated_usage_counter()
                    .map_or_else(|| "-".to_owned(), |b| format!("{:.1} MiB", mib(b as i64))),
                adapter_used_mib().map_or_else(|| "-".to_owned(), |m| format!("{m} MiB"))
            )
        } else {
            String::new()
        };
        println!(
            "round {round}: {:.1} MiB ({:+.1}){others}; {what}",
            mib(used as i64),
            mib(used as i64 - previous as i64),
        );
        after.push(used);
    }
    // The first round may keep what a process sets up once (the driver's
    // encoder and capture state, compiled shaders); measured, it kept
    // nothing.
    let first = after[0] as i64;
    let last = after[rounds - 1] as i64;
    assert!(
        last - first <= TOLERANCE,
        "the shares after the first kept {:.1} MiB of graphics memory",
        mib(last - first)
    );
}
