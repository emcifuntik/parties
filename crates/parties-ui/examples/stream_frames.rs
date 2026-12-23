//! Measures how a stream is drawn: in the main window, or in the window of
//! a stream that was popped out.
//!
//! ```text
//! cargo run --release -p parties-ui --example stream_frames -- --in pop-out --stream 2560x1440 --fps 60 --position 6000,120
//! ```
//!
//! Made-up pictures are given to the stream of the fixture at the rate that
//! was asked for, as the client gives it decoded ones that are in memory,
//! and announced as the client announces them.
//! At the end it prints, for each window, how many frames it presented, how
//! far apart they were, how many of the pictures were shown, and how old a
//! picture was when its frame was presented. "Presented" is when the call
//! that presents returned: when the screen showed it nobody reports.
//!
//! Options:
//!
//! - `--in main|pop-out`: which window draws the stream (`pop-out`).
//! - `--main shown|hidden`: `hidden` puts the main window away as the tray
//!   does, once the other one is open (`shown`).
//! - `--stream <width>x<height>`, `--fps <n>`: the pictures (1920x1080, 60).
//! - `--position <x>,<y>`: where the main window opens; beside the screens
//!   it disturbs nobody. No window takes the focus.
//! - `--warm-up <n>`: the seconds before the measurement (2): the first
//!   frames make the device and the pipelines.
//! - `--seconds <n>`: how long is measured (10).

use std::{
    ops::Range,
    sync::{
        Arc, Mutex, PoisonError,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

use lurq::{
    app::{
        component::Component,
        ctx::{Ctx, Timeout},
        profiler::{PassSample, ProfileReport, RecordingOptions, SampleData},
        winit_shell::WinitWindow,
    },
    images::StreamingImage,
    node::Element,
};
use parties_ui::{
    Shell, ShellModel,
    fixtures::{self, Pictures},
    model::{StreamSource, UserId},
    view_model::StreamSurface,
    window,
};

/// A longer time between two frames is one an eye sees, and is listed.
const LONG_GAP_MS: f64 = 50.0;

#[derive(Clone, Debug)]
struct Options {
    popped_out: bool,
    main_hidden: bool,
    stream: (u32, u32),
    fps: u32,
    position: Option<(i32, i32)>,
    warm_up: Duration,
    length: Duration,
}

fn fail(problem: &str) -> ! {
    eprintln!("stream_frames: {problem}");
    std::process::exit(1);
}

fn usage(problem: &str) -> ! {
    eprintln!("stream_frames: {problem}. The options are at the top of its source.");
    std::process::exit(2);
}

fn pair<T: std::str::FromStr>(text: &str, between: char) -> Option<(T, T)> {
    let (first, second) = text.split_once(between)?;
    Some((first.parse().ok()?, second.parse().ok()?))
}

fn parse_options() -> Options {
    let mut options = Options {
        popped_out: true,
        main_hidden: false,
        stream: (1920, 1080),
        fps: 60,
        position: None,
        warm_up: Duration::from_secs(2),
        length: Duration::from_secs(10),
    };
    let mut args = std::env::args().skip(1);
    while let Some(name) = args.next() {
        let Some(value) = args.next() else {
            usage(&format!("{name} takes a value"));
        };
        let bad = || -> ! { usage(&format!("{name} does not take {value}")) };
        match name.as_str() {
            "--in" => match value.as_str() {
                "main" => options.popped_out = false,
                "pop-out" => options.popped_out = true,
                _ => bad(),
            },
            "--main" => match value.as_str() {
                "shown" => options.main_hidden = false,
                "hidden" => options.main_hidden = true,
                _ => bad(),
            },
            "--stream" => match pair::<u32>(&value, 'x') {
                Some((width, height)) if width >= 2 && height >= 2 => {
                    options.stream = (width & !1, height & !1);
                }
                _ => bad(),
            },
            "--fps" => match value.parse() {
                Ok(fps) if (1..=1000).contains(&fps) => options.fps = fps,
                _ => bad(),
            },
            "--position" => {
                options.position = Some(pair(&value, ',').unwrap_or_else(|| bad()));
            }
            "--warm-up" => match value.parse() {
                Ok(seconds) if seconds > 0 => options.warm_up = Duration::from_secs(seconds),
                _ => bad(),
            },
            "--seconds" => match value.parse() {
                Ok(seconds) if seconds > 0 => options.length = Duration::from_secs(seconds),
                _ => bad(),
            },
            _ => usage(&format!("unknown option {name}")),
        }
    }
    options
}

/// The shell, with the window of the stream that is popped out, as the
/// application has them, and an end to the run.
struct Harness {
    pop_out_open: AtomicBool,
    _timeouts: Vec<Timeout>,
}

#[derive(Clone, PartialEq)]
struct HarnessProps {
    model: ShellModel,
    hides_after: Option<Duration>,
    closes_after: Duration,
}

impl Component for Harness {
    type Props = HarnessProps;

    fn create(ctx: &mut Ctx) -> Self {
        let props = ctx.props::<HarnessProps>().clone();
        let mut timeouts = Vec::new();
        let window = ctx.window();
        let close = ctx.create_timeout(props.closes_after, move || window.close());
        close.start();
        timeouts.push(close);
        if let Some(after) = props.hides_after {
            let window = ctx.window();
            let hide = ctx.create_timeout(after, move || window.set_visible(false));
            hide.start();
            timeouts.push(hide);
        }
        Self {
            pop_out_open: AtomicBool::new(false),
            _timeouts: timeouts,
        }
    }

    fn render(&self, ctx: &mut Ctx) -> impl Into<Element> {
        let model = ctx.props::<HarnessProps>().model.clone();
        window::follow_pop_out(ctx, &model, None, &self.pop_out_open);
        ctx.mount::<Shell>(model)
    }
}

/// Gives `image` a new picture `fps` times a second until `ended`, and says
/// so to `model` as the driver of the client does; when each was given goes
/// into `given`.
fn feed(
    model: &ShellModel,
    image: &StreamingImage,
    (width, height): (u32, u32),
    fps: u32,
    given: &Mutex<Vec<Instant>>,
    ended: &AtomicBool,
) {
    let luma = width as usize * height as usize;
    // Two greys that differ enough for an eye to see that pictures come.
    let pictures = [96_u8, 112].map(|grey| {
        let mut picture = vec![grey; luma];
        picture.resize(luma + luma / 2, 128);
        picture
    });
    let started = Instant::now();
    for (number, picture) in (1_u32..).zip(pictures.iter().cycle()) {
        let due = started + Duration::from_secs(1) * number / fps;
        let picture = picture.clone();
        std::thread::sleep(due.saturating_duration_since(Instant::now()));
        if ended.load(Ordering::Acquire) {
            return;
        }
        image.set_nv12(picture);
        let at = Instant::now();
        model.announce_pictures(1);
        given
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(at);
    }
}

/// A frame of a window, in milliseconds of the recording's clock.
struct Presented {
    started: f64,
    at: f64,
    pass: PassSample,
}

/// The value at `part` of the sorted `values`; 0 when there are none.
fn quantile(values: &[f64], part: f64) -> f64 {
    let last = values.len().saturating_sub(1);
    values
        .get((last as f64 * part).round() as usize)
        .copied()
        .unwrap_or(0.0)
}

fn spread(name: &str, mut values: Vec<f64>) {
    values.sort_unstable_by(f64::total_cmp);
    let mean = values.iter().sum::<f64>() / values.len().max(1) as f64;
    println!(
        "  {name}: mean {mean:.2}, median {:.2}, 95% {:.2}, 99% {:.2}, worst {:.2} ms",
        quantile(&values, 0.5),
        quantile(&values, 0.95),
        quantile(&values, 0.99),
        quantile(&values, 1.0),
    );
}

/// Prints what `window` did of `frames` with the pictures `given`, between
/// two moments of the recording's clock.
fn print_window(window: &str, frames: &[Presented], given: &[f64], measured: &Range<f64>) {
    println!(
        "window {window}: {} frames, {:.1} a second",
        frames.len(),
        frames.len() as f64 * 1000.0 / (measured.end - measured.start)
    );
    let intervals = frames.windows(2).map(|two| two[1].at - two[0].at);
    spread("between frames", intervals.collect());
    for two in frames.windows(2) {
        let gap = two[1].at - two[0].at;
        if gap > LONG_GAP_MS {
            println!(
                "  a gap of {gap:.0} ms, {:.0} ms into the measurement",
                two[0].at - measured.start
            );
        }
    }
    spread(
        "work of the pass",
        frames
            .iter()
            .map(|frame| frame.pass.total.as_secs_f64() * 1000.0)
            .collect(),
    );
    // The picture a frame shows is the last one given before its pass began.
    let mut shown: Vec<usize> = Vec::new();
    let mut ages = Vec::new();
    for frame in frames {
        let Some(last) = given
            .partition_point(|at| *at <= frame.started)
            .checked_sub(1)
        else {
            continue;
        };
        if shown.last() != Some(&last) {
            shown.push(last);
            ages.push(frame.at - given[last]);
        }
    }
    println!(
        "  pictures: {} given, {} shown if this window draws the stream",
        given.len(),
        shown.len()
    );
    spread("age of a picture when presented", ages);
}

/// The fixture with its stream in the window that `options` name, and the
/// picture the stream is drawn from.
fn stream_on_show(options: &Options) -> (ShellModel, StreamingImage) {
    let pictures = Pictures::none();
    let model = ShellModel::new(if options.popped_out {
        fixtures::glass_pop_out(&pictures)
    } else {
        fixtures::glass_stream(&pictures)
    });
    let (width, height) = options.stream;
    let luma = width as usize * height as usize;
    let image = StreamingImage::new_nv12(vec![128; luma + luma / 2], width, height);
    model.set_stream_surfaces(vec![StreamSurface {
        owner: UserId(4),
        source: StreamSource::Screen,
        image: image.image_data(),
    }]);
    (model, image)
}

/// Runs the windows for as long as `options` say while the stream is fed.
/// Returns what the profiler recorded, and when each picture was given, in
/// milliseconds of the recording's clock.
fn record(options: &Options) -> (ProfileReport, Vec<f64>) {
    let (model, image) = stream_on_show(options);
    let mut app = window::app();
    let mut tree = window::tree();
    let profiling = tree.profiling_handle();
    tree.mount_root::<Harness>(
        &mut app,
        HarnessProps {
            model: model.clone(),
            hides_after: options.main_hidden.then_some(options.warm_up / 2),
            closes_after: options.warm_up + options.length,
        },
    );
    window::open_complete(&mut tree, &mut app, None);
    let mut shell = window::frameless(WinitWindow::new(app, tree)).with_start_without_focus(true);
    if let Some((x, y)) = options.position {
        shell = shell.with_position(x, y);
    }

    let recording_from = Instant::now();
    let session = profiling
        .start_recording(RecordingOptions::default())
        .unwrap_or_else(|error| fail(&format!("the recording did not start: {error}")));
    let given: Arc<Mutex<Vec<Instant>>> = Arc::default();
    let ended = Arc::new(AtomicBool::new(false));
    let feeder = std::thread::spawn({
        let (given, ended) = (Arc::clone(&given), Arc::clone(&ended));
        let (stream, fps) = (options.stream, options.fps);
        move || feed(&model, &image, stream, fps, &given, &ended)
    });
    shell.run();
    ended.store(true, Ordering::Release);
    if feeder.join().is_err() {
        fail("the thread that gives the pictures panicked");
    }

    let report = profiling
        .end(session.id)
        .unwrap_or_else(|error| fail(&format!("the profiler gave no report: {error}")));
    let given = given
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .iter()
        .map(|at| report.started_ms + (*at - recording_from).as_secs_f64() * 1000.0)
        .collect();
    (report, given)
}

/// The frames each window presented in the milliseconds `measured`, and how
/// many passes presented nothing.
fn presented(
    report: &ProfileReport,
    measured: &Range<f64>,
) -> (Vec<(String, Vec<Presented>)>, u32) {
    let mut windows: Vec<(String, Vec<Presented>)> = Vec::new();
    let mut unpresented = 0;
    for sample in &report.samples {
        let SampleData::Pass(pass) = &sample.data else {
            continue;
        };
        if !measured.contains(&sample.started_ms) {
            continue;
        }
        let Some(present) = pass.present else {
            unpresented += 1;
            continue;
        };
        let frame = Presented {
            started: sample.started_ms,
            at: present.presented_ms,
            pass: pass.clone(),
        };
        match windows.iter_mut().find(|(id, _)| *id == sample.window) {
            Some((_, frames)) => frames.push(frame),
            None => windows.push((sample.window.clone(), vec![frame])),
        }
    }
    (windows, unpresented)
}

/// Prints what `frames` were drawn for, and how many for each.
fn print_reasons(frames: &[Presented]) {
    let mut reasons: Vec<(String, u32)> = Vec::new();
    for frame in frames {
        let names: Vec<&str> = frame.pass.reasons.names().collect();
        let names = names.join("+");
        match reasons.iter_mut().find(|(listed, _)| *listed == names) {
            Some((_, count)) => *count += 1,
            None => reasons.push((names, 1)),
        }
    }
    println!("  because {reasons:?}");
}

fn main() {
    let options = parse_options();
    println!("{options:?}");
    let (report, mut given) = record(&options);
    let from = report.started_ms + options.warm_up.as_secs_f64() * 1000.0;
    let measured = from..from + options.length.as_secs_f64() * 1000.0;
    given.retain(|at| measured.contains(at));
    let (windows, unpresented) = presented(&report, &measured);
    println!("{unpresented} passes presented nothing");
    for (id, frames) in &windows {
        print_window(id, frames, &given, &measured);
        print_reasons(frames);
    }
}
