//! The capture of a Mac: its lists, a display, a window. Ignored: it looks
//! at the real screen, and only where the user lets the program that runs it
//! record the screen.
//!
//! ```text
//! cargo test -p parties-video --test capture_macos -- --ignored --nocapture --test-threads 1
//! ```
//!
//! It says how many windows there are and of what size, never what they
//! show. With `PARTIES_CAPTURE_OF=<application>` a window of that one is
//! captured, and its last picture is kept as `PARTIES_CAPTURE_TO=<file.png>`.

#![cfg(target_os = "macos")]

use std::time::{Duration, Instant};

use parties_encdec::backends::video_toolbox::CoreVideoBuffer;
use parties_encdec::{Nv12Pool, Surface};
use parties_video::source::macos::screen::ScreenSource;
use parties_video::source::macos::{CaptureTarget, enumerate, thumbnail};
use parties_video::{CapturedFrame, SourceError, SourceRequest, VideoSource};

/// What came from `target` in two seconds, said and handed back.
fn capture(target: CaptureTarget) -> Vec<CapturedFrame> {
    let mut source = ScreenSource::new(target);
    let asked = Instant::now();
    source
        .start(&SourceRequest {
            fps: 60,
            max_size: None,
        })
        .expect("the capture starts");
    println!("{target:?}: started in {:?}", asked.elapsed());
    let (mut last, mut count, mut lags, mut areas) = (Vec::new(), 0_u32, Vec::new(), Vec::new());
    let from = Instant::now();
    while from.elapsed() < Duration::from_secs(2) {
        let Some(frame) = source
            .next_frame(Duration::from_millis(100))
            .expect("the capture goes on")
        else {
            continue;
        };
        if count == 0 {
            println!("  the first picture after {:?}", from.elapsed());
        }
        count += 1;
        let detail = source.last_frame_detail();
        lags.extend(detail.composed_us.map(|at| frame.capture_us - at));
        areas.extend(detail.changed);
        // More than the system has buffers would starve it.
        last.clear();
        last.push(frame);
    }
    lags.sort_unstable();
    areas.sort_by(f32::total_cmp);
    println!(
        "  {count} pictures; {:?} us old (middle); changed {:?} of it (middle)",
        lags.get(lags.len() / 2),
        areas.get(areas.len() / 2),
    );
    let asked = Instant::now();
    source.stop();
    println!("  stopped in {:?}", asked.elapsed());
    assert!(matches!(
        source.next_frame(Duration::ZERO),
        Err(SourceError::Closed(_))
    ));
    last
}

/// The buffer of the system `frame` is in.
fn buffer(frame: &CapturedFrame) -> &CoreVideoBuffer {
    let Surface::PixelBuffer(picture) = &frame.frame.surface else {
        panic!("a picture of the system");
    };
    let buffer = picture
        .buffer
        .downcast_ref::<CoreVideoBuffer>()
        .expect("a buffer of CoreVideo");
    assert_eq!(buffer.size(), (frame.frame.width, frame.frame.height));
    assert!(buffer.is_bt709());
    buffer
}

/// Writes the luma of `frame` to `path`.
fn keep(frame: &CapturedFrame, path: &str) {
    let (width, height) = (frame.frame.width, frame.frame.height);
    let planes = buffer(frame)
        .to_nv12(&Nv12Pool::new(1), width, height)
        .expect("its pixels");
    let rows: Vec<u8> = planes
        .y()
        .chunks(planes.stride())
        .take(height as usize)
        .flat_map(|row| &row[..width as usize])
        .copied()
        .collect();
    let file = std::fs::File::create(path).expect("the file");
    let mut png = png::Encoder::new(file, width, height);
    png.set_color(png::ColorType::Grayscale);
    png.write_header()
        .and_then(|mut png| png.write_image_data(&rows))
        .expect("the picture is written");
}

#[test]
#[ignore = "looks at the screen: run on purpose"]
fn a_display_and_its_windows_are_captured() {
    let asked = Instant::now();
    let (screens, windows) = enumerate::targets().expect("the lists");
    println!("{} windows in {:?}", windows.len(), asked.elapsed());
    println!("screens {screens:?}");
    let screen = screens.first().expect("a display");
    assert!(screen.primary);
    assert!(
        windows
            .iter()
            .all(|window| window.process_id != std::process::id())
    );

    let last = capture(CaptureTarget::Display(screen.id));
    let last = last.last().expect("a display shows something");
    buffer(last);
    assert_eq!(
        (last.frame.width, last.frame.height),
        (screen.width, screen.height)
    );

    let asked = Instant::now();
    let small = thumbnail::of_screen(screen.id).expect("a small picture");
    println!(
        "a small picture, {}x{}, in {:?}",
        small.width(),
        small.height(),
        asked.elapsed()
    );
    let asked = Instant::now();
    let (mut pictures, mut icons) = (0, 0);
    for window in &windows {
        pictures += u32::from(thumbnail::of_window(window.id).is_ok());
        icons += u32::from(thumbnail::icon_of_process(window.process_id).is_some());
    }
    println!(
        "{pictures} small pictures and {icons} icons of windows in {:?}",
        asked.elapsed()
    );

    let Ok(wanted) = std::env::var("PARTIES_CAPTURE_OF") else {
        return;
    };
    let window = windows
        .iter()
        .find(|window| window.process_name.as_deref() == Some(wanted.as_str()))
        .expect("a window of the application");
    let last = capture(CaptureTarget::Window(window.id));
    let last = last.last().expect("the window shows something");
    println!("  {}x{}", last.frame.width, last.frame.height);
    buffer(last);
    if let Ok(path) = std::env::var("PARTIES_CAPTURE_TO") {
        keep(last, &path);
    }
}

#[test]
#[ignore = "looks at the screen: run on purpose"]
fn the_window_in_front_is_one_of_the_list() {
    let active = enumerate::active_window().expect("the window in front");
    let (_, windows) = enumerate::targets().expect("the lists");
    println!("a window is in front: {}", active.is_some());
    if let Some(active) = active {
        let place = windows.iter().position(|window| window.id == active.id);
        println!("its place in the list, front to back: {place:?}");
        assert!(place.is_some(), "a picker would offer it");
    }
}

#[test]
#[ignore = "asks the system for the screen: run on purpose"]
fn a_window_that_is_not_there_is_closed_or_withheld() {
    let mut source = ScreenSource::new(CaptureTarget::Window(u64::from(u32::MAX)));
    let request = SourceRequest {
        fps: 30,
        max_size: None,
    };
    // Which of the two depends on what the user allowed.
    assert!(matches!(
        source.start(&request),
        Err(SourceError::Closed(_) | SourceError::NotAllowed(_))
    ));
}
