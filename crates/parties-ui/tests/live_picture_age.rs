//! Measures how long a picture of a watched stream lies in its slot of the
//! engine before the driver has put it into the surface the window draws.
//!
//! ```text
//! cargo test --release -p parties-ui --test live_picture_age -- --ignored --nocapture --test-threads 1
//! ```
//!
//! A thread of its own that never rests looks at the slot and at the count of
//! pictures the driver announces, so both are known to some microseconds,
//! whatever the timers of the system do. Nothing opens a window, a screen, a
//! camera, a sound device or a graphics card.

#![cfg(feature = "live")]

mod live_support;

use core::time::Duration;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use live_support::video::*;
use live_support::{Live, Setup};
use parties_core::video::{OpenedSource, SourceError, SyntheticSources, VideoSources};
use parties_core::{
    ShareKind as VideoKind, ShareSource as EngineSource, ShareTargets, SyntheticPattern,
    SyntheticTarget, VideoFrames, VideoHost,
};
use parties_encdec::{Codec, CodecSet};
use parties_ui::model::StreamSource;
use parties_ui::{Command, ShellModel};
use parties_video::Codecs;
use parties_video::clock::now_us;

/// The pictures before this are not measured: the stream is starting.
const WARM_UP: Duration = Duration::from_secs(2);
const MEASURED: Duration = Duration::from_secs(10);

/// One test pattern of `0` pictures a second in place of the screens.
struct PatternAt(u32);

impl VideoSources for PatternAt {
    fn targets(&self) -> ShareTargets {
        ShareTargets {
            synthetic: vec![SyntheticTarget {
                name: "Measured pattern".to_owned(),
                pattern: SyntheticPattern {
                    fps: self.0,
                    ..SmallPatterns::pattern(VideoKind::Screen, SCREEN)
                },
            }],
            ..ShareTargets::default()
        }
    }

    fn open(&self, source: &EngineSource) -> Result<OpenedSource, SourceError> {
        SyntheticSources::open_pattern(source)
    }
}

async fn client_at(seed: u8, name: &'static str, fps: u32) -> Live {
    let video = VideoHost::new(
        Codecs::software(),
        CodecSet::of(Codec::Av1).with(Codec::H264),
        PatternAt(fps),
    );
    Live::with(Setup {
        identity: Some(seed),
        name,
        video: Some(video),
        ..Setup::default()
    })
    .await
}

/// What the observer saw, in the order it saw it.
#[derive(Default)]
struct Seen {
    /// The generation of each picture that came into the slot, and when.
    published: Vec<(u64, i64)>,
    /// When the driver had announced each picture it put into the surface.
    drawn: Vec<i64>,
}

fn observe(frames: &VideoFrames, model: &ShellModel, ended: &AtomicBool) -> Seen {
    let mut seen = Seen::default();
    let mut generation = frames.generation();
    let mut drawn = model.pictures_drawn();
    while !ended.load(Ordering::Relaxed) {
        // The count before the slot: a picture is never announced before
        // it was seen in the slot.
        let now_drawn = model.pictures_drawn();
        let drawn_at = now_us();
        let now_generation = frames.generation();
        if now_generation != generation {
            generation = now_generation;
            seen.published.push((generation, now_us()));
        }
        if now_drawn != drawn {
            drawn = now_drawn;
            seen.drawn.push(drawn_at);
        }
        core::hint::spin_loop();
    }
    seen
}

fn spread(what: &str, mut values: Vec<f64>) {
    values.sort_unstable_by(f64::total_cmp);
    let at = |part: f64| {
        let last = values.len().saturating_sub(1) as f64;
        values
            .get((last * part).round() as usize)
            .copied()
            .unwrap_or(f64::NAN)
    };
    println!(
        "  {what}: median {:.2}, 95% {:.2}, 99% {:.2}, worst {:.2} ms, of {}",
        at(0.5),
        at(0.95),
        at(0.99),
        at(1.0),
        values.len()
    );
}

fn print(fps: u32, seen: &Seen) {
    let ms = |us: i64| us as f64 / 1000.0;
    let ages: Vec<f64> = seen
        .drawn
        .iter()
        .filter_map(|drawn| {
            let newest = seen.published.partition_point(|(_, at)| at <= drawn);
            let (_, published) = seen.published.get(newest.checked_sub(1)?)?;
            Some(ms(drawn - published))
        })
        .collect();
    let came = match (seen.published.first(), seen.published.last()) {
        (Some((first, _)), Some((last, _))) => last - first + 1,
        _ => 0,
    };
    println!(
        "a stream of {fps} pictures a second: {came} came into the slot, {} were put into the surface",
        seen.drawn.len()
    );
    spread("age of a picture in the surface", ages);
    let apart = |times: Vec<i64>| times.windows(2).map(|two| ms(two[1] - two[0])).collect();
    spread(
        "between two pictures in the slot",
        apart(seen.published.iter().map(|(_, at)| *at).collect()),
    );
    spread("between two in the surface", apart(seen.drawn.clone()));
}

async fn measure(seed: u8, fps: u32) {
    let mila = client_at(seed + 1, "Mila", fps).await;
    let jonas = client_at(seed + 2, "Jonas", fps).await;
    let stage = Stage::with(seed, mila, jonas).await;
    let (mila, jonas) = (&stage.mila, &stage.jonas);
    let mila_id = mila.state().me.user;
    share(mila, StreamSource::Screen).await;
    jonas
        .until("the screen of Mila, live", |state| {
            stream_of(state, mila_id, StreamSource::Screen)
                .is_some_and(|stream| stream.quality.ends_with("H.264"))
        })
        .await;
    jonas.dispatch(Command::WatchStream(mila_id, StreamSource::Screen));
    surface(&jonas.model, mila_id, StreamSource::Screen).await;
    let frames = watched_frames(jonas, VideoKind::Screen).await;
    tokio::time::sleep(WARM_UP).await;
    // From here on nothing of the test sleeps in short steps: that would
    // wake the timers of the runtime for the driver as well.
    let ended = Arc::new(AtomicBool::new(false));
    let observer = std::thread::spawn({
        let (model, ended) = (jonas.model.clone(), Arc::clone(&ended));
        move || observe(&frames, &model, &ended)
    });
    tokio::time::sleep(MEASURED).await;
    ended.store(true, Ordering::Relaxed);
    let seen = observer.join().expect("the observer");
    print(fps, &seen);
    stage.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "a measurement: some twelve seconds in real time, and numbers instead of a verdict"]
async fn the_age_of_a_picture_at_60_a_second() {
    measure(100, 60).await;
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "a measurement: some twelve seconds in real time, and numbers instead of a verdict"]
async fn the_age_of_a_picture_at_30_a_second() {
    measure(104, 30).await;
}
