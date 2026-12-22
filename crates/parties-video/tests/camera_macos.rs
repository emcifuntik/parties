//! A camera of a Mac. Ignored: it turns on the light of the camera and
//! makes macOS ask the user for it.
//!
//! macOS gives a camera only to an application that says in its
//! `Info.plist` what for, so the test program is run from inside a bundle:
//!
//! ```text
//! PARTIES_CAMERA_FPS=30 "<name>.app/Contents/MacOS/<name>" --ignored --nocapture
//! ```
//!
//! The camera is the first whose name holds `PARTIES_CAMERA_OF`, or the first
//! of all: a phone may be among them.
//!
//! It says how many pictures came and of what size, and keeps none.

#![cfg(target_os = "macos")]

use std::time::{Duration, Instant};

use parties_encdec::Surface;
use parties_encdec::backends::video_toolbox::CoreVideoBuffer;
use parties_video::source::macos::camera::{CameraSource, cameras};
use parties_video::{CapturedFrame, SourceRequest, VideoSource};

/// How many pictures the pipelines hold at once: the newest, the one that
/// is encoded, the one that waits, and two of the preview.
const HELD: usize = 5;

#[test]
#[ignore = "turns a camera on: run on purpose"]
fn a_camera_gives_pictures() {
    let fps = std::env::var("PARTIES_CAMERA_FPS")
        .ok()
        .and_then(|fps| fps.parse().ok())
        .unwrap_or(30);
    let of = std::env::var("PARTIES_CAMERA_OF").unwrap_or_default();
    let camera = cameras()
        .expect("a list")
        .into_iter()
        .find(|camera| camera.name.contains(&of))
        .expect("a camera");
    println!("{} modes", camera.modes.len());
    for height in [720, 1080] {
        let mut source = CameraSource::new(camera.id.clone());
        let asked = Instant::now();
        source
            .start(&SourceRequest {
                fps,
                max_size: Some((8192, height)),
            })
            .expect("the camera starts");
        println!("{height} lines: started in {:?}", asked.elapsed());
        let (mut held, mut lags) = (Vec::<CapturedFrame>::new(), Vec::new());
        let (mut merged, mut first) = (0, None);
        let from = Instant::now();
        while from.elapsed() < Duration::from_secs(3) {
            let Some(frame) = source
                .next_frame(Duration::from_millis(100))
                .expect("the camera goes on")
            else {
                continue;
            };
            first.get_or_insert_with(|| from.elapsed());
            let detail = source.last_frame_detail();
            merged += detail.merged;
            lags.extend(detail.composed_us.map(|at| frame.capture_us - at));
            if held.len() == HELD {
                held.remove(0);
            }
            held.push(frame);
        }
        let count = lags.len();
        lags.sort_unstable();
        let last = held.last().expect("a picture");
        let Surface::PixelBuffer(picture) = &last.frame.surface else {
            panic!("a picture of the system");
        };
        let buffer = picture
            .buffer
            .downcast_ref::<CoreVideoBuffer>()
            .expect("a buffer of CoreVideo");
        println!(
            "  {count} pictures of {:?}, the first after {first:?}, {:?} us old (middle), \
             {merged} replaced",
            buffer.size(),
            lags.get(count / 2),
        );
        assert!(buffer.is_bt709());
        let asked = Instant::now();
        source.stop();
        println!("  stopped in {:?}", asked.elapsed());
    }
}
