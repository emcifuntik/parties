//! What needs the screen, a camera or a GPU: capture from each source, the
//! zero-copy send path, a decoded GPU surface. Ignored, because the machine
//! that runs the tests may be in use; run them on purpose, on Windows, with
//!
//! ```text
//! cargo test -p parties-video --test capture -- --ignored --nocapture --test-threads 1
//! ```
//!
//! They capture the primary display, the first window the picker offers
//! and the first camera, and open hardware codecs.

#![cfg(windows)]

mod support;

use std::time::{Duration, Instant};

use parties_encdec::{Backend, BackendKind, Codec, DrawingCard, HardwareDecode, Surface};
use parties_proto::ids::TrackId;
use parties_video::source::targets::ScreenTarget;
use parties_video::source::windows::camera::CameraSource;
use parties_video::source::windows::enumerate;
use parties_video::source::windows::screen::{CaptureTarget, ScreenSource};
use parties_video::{
    CapturedFrame, Codecs, DrawingCardSource, ReceiveConfig, SendPipeline, SourceRequest,
    VideoSource,
};
use support::{LinkConfig, Session, collecting_receive, h264_send, software_codecs};

/// Frames from `source` for up to `limit`.
fn capture(source: &mut dyn VideoSource, frames: usize, limit: Duration) -> Vec<CapturedFrame> {
    source
        .start(&SourceRequest {
            fps: 30,
            max_size: None,
        })
        .expect("the source starts");
    let end = Instant::now() + limit;
    let mut captured = Vec::new();
    while captured.len() < frames && Instant::now() < end {
        if let Some(frame) = source
            .next_frame(Duration::from_millis(100))
            .expect("the source goes on")
        {
            captured.push(frame);
        }
    }
    source.stop();
    captured
}

fn primary_screen() -> ScreenTarget {
    let screens = enumerate::screens();
    println!("screens: {screens:?}");
    screens
        .iter()
        .find(|screen| screen.primary)
        .or_else(|| screens.first())
        .cloned()
        .expect("a display")
}

#[test]
#[ignore = "needs the screen, a camera or a GPU: run on purpose"]
fn enumeration_lists_screens_windows_and_cameras() {
    let screens = enumerate::screens();
    let windows = enumerate::windows();
    let cameras = enumerate::cameras().expect("Media Foundation lists cameras");
    println!("screens {screens:#?}");
    println!("windows {windows:#?}");
    println!("cameras {cameras:#?}");
    assert!(!screens.is_empty());
    assert!(screens.iter().filter(|screen| screen.primary).count() <= 1);
    let own = std::process::id();
    assert!(windows.iter().all(|window| window.process_id != own));
}

#[test]
#[ignore = "needs the screen, a camera or a GPU: run on purpose"]
fn the_window_in_front_is_one_of_the_list() {
    let active = enumerate::active_window();
    let windows = enumerate::windows();
    println!("a window is in front: {}", active.is_some());
    if let Some(active) = active {
        let place = windows.iter().position(|window| window.id == active.id);
        println!("its place in the list, front to back: {place:?}");
        assert!(place.is_some(), "a picker would offer it");
    }
}

#[test]
#[ignore = "needs the screen, a camera or a GPU: run on purpose"]
fn screen_capture_delivers_textures() {
    let screen = primary_screen();
    let mut source = ScreenSource::new(CaptureTarget::Monitor(screen.id), None).expect("WGC");
    let frames = capture(&mut source, 10, Duration::from_secs(5));
    assert!(!frames.is_empty(), "a display shows something within 5 s");
    for frame in &frames {
        assert!(matches!(frame.frame.surface, Surface::D3d11(_)));
        assert_eq!(
            (frame.frame.width, frame.frame.height),
            (screen.width, screen.height),
            "the frame is the display (at 100 % scaling)"
        );
    }
}

#[test]
#[ignore = "needs the screen, a camera or a GPU: run on purpose"]
fn window_capture_delivers_textures() {
    let window = enumerate::windows()
        .into_iter()
        .next()
        .expect("a window to share");
    println!("window: {window:?}");
    let mut source = ScreenSource::new(CaptureTarget::Window(window.id), None).expect("WGC");
    let frames = capture(&mut source, 5, Duration::from_secs(5));
    assert!(!frames.is_empty());
    assert!(
        frames
            .iter()
            .all(|frame| matches!(frame.frame.surface, Surface::D3d11(_)))
    );
}

#[test]
#[ignore = "needs the screen, a camera or a GPU: run on purpose"]
fn camera_capture_delivers_pictures() {
    let camera = enumerate::cameras()
        .expect("Media Foundation lists cameras")
        .into_iter()
        .next()
        .expect("a camera");
    println!("camera: {camera:?}");
    let mut source = CameraSource::new(camera.id);
    let frames = capture(&mut source, 10, Duration::from_secs(10));
    assert!(frames.len() >= 5, "{} frames", frames.len());
    for frame in &frames {
        let planes = frame.frame.as_i420().expect("I420 from the camera");
        assert!(planes.width() <= 1280 && planes.height() <= 720);
    }
}

#[test]
#[ignore = "needs the screen, a camera or a GPU: run on purpose"]
fn gpu_zero_copy_send_path() {
    let screen = primary_screen();
    let source = ScreenSource::new(CaptureTarget::Monitor(screen.id), None).expect("WGC");
    let device = source.device_handle();
    let track = TrackId(1);
    let mut config = h264_send(track, 30, 4_000_000);
    config.preferred_codec = Codec::H264;
    config.device = Some(device);
    let relay = support::RequestRelay::new();
    let receive = parties_video::ReceivePipeline::start(
        collecting_receive(track),
        software_codecs(),
        Box::new(relay.clone()),
    )
    .expect("starts");
    let mut link = support::Link::new(LinkConfig::clean(1, 5_000), receive.input());
    let mut send = SendPipeline::start(
        config,
        Box::new(source),
        Codecs::builtin(),
        Box::new(link.transport()),
    )
    .expect("starts");
    relay.connect(send.handle());
    std::thread::sleep(Duration::from_secs(5));
    let stats = send.stats();
    send.stop();
    link.stop();
    let shown = receive.pictures().drain();
    println!("send {stats:?}");
    let encoder = stats.encoder.expect("an encoder");
    assert_ne!(
        encoder.backend.kind(),
        BackendKind::Software,
        "a hardware encoder takes the textures"
    );
    assert!(!stats.software_fallback);
    assert_eq!(stats.drops.get(parties_video::SendDrop::Convert), 0);
    assert!(stats.frames_sent > 0);
    assert!(!shown.is_empty(), "the far end decoded the share");
}

#[test]
#[ignore = "needs the screen, a camera or a GPU: run on purpose"]
fn decoded_gpu_surface() {
    let track = TrackId(2);
    let mut receive = ReceiveConfig::new(track);
    receive.picture_queue = 256;
    // The adapter the capture's device is on draws.
    let device = parties_video::source::windows::create_d3d11_device().expect("a device");
    let adapter = parties_encdec::backends::d3d11::adapter_of(&device).expect("its adapter");
    receive.card = Some(DrawingCardSource::new(move || {
        Some(DrawingCard {
            adapter,
            nv12: true,
        })
    }));
    receive.hardware = HardwareDecode::Allowed;
    let mut session = Session::start(
        h264_send(track, 30, 2_000_000),
        software_codecs(),
        receive,
        Codecs::builtin(),
        LinkConfig::clean(3, 5_000),
        (1280, 720),
        60,
    );
    session.run_for(Duration::from_secs(3));
    let stats = session.receive.stats();
    let frame = session.receive.latest().latest();
    let _ = session.stop();
    println!("receive {stats:?}");
    let decoder = stats.decoder.expect("a decoder");
    assert_ne!(decoder.backend, Backend::OpenH264, "a hardware decoder");
    let frame = frame.expect("a picture");
    assert!(
        frame.picture.as_card().is_some(),
        "the picture stays on the GPU: {:?}",
        frame.picture.surface.kind()
    );
}
