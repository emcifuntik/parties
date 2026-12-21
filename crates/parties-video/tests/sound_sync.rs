//! The pictures of a stream on the clock of its sound, end to end: a
//! synthetic source, the send pipeline, an in-memory link and the receive
//! pipeline, next to a stand-in for the audio side that says which
//! capture moment "is played" (`parties_video::receive::sound_sync`).
//!
//! The sender and the viewer are one process here, so the capture time of
//! a picture and the time it reached the slot are readings of one clock,
//! and "this picture was shown 150 ms after it was captured" can be
//! checked. The pipeline itself never relies on that: it only compares
//! the capture time of a picture with the capture time of the sound.
//!
//! These run in real time, in debug builds, on machines that may be busy
//! with anything else: a thread of the pipeline may run late, and a
//! picture with it. So what is checked is where the pipeline placed each
//! picture, from the stamps it carries ([`parties_video::DisplayFrame`]):
//! when it is meant to be shown, and when its sound is handed to the
//! output device. A picture is never meant for a moment before its sound;
//! most are meant for its moment. How late they reached the slot on this
//! machine is printed (`--nocapture`). A phase runs until the pictures it
//! needs were shown, not for a time. The rules themselves, on times of a
//! test's own, are tested in `parties_video::receive::sound_sync`.

mod support;

use std::sync::Arc;
use std::sync::atomic::{AtomicI64, Ordering};
use std::time::Duration;

use parties_proto::ids::TrackId;
use parties_video::clock::{now_us, wire_samples};
use parties_video::{ReceiveDrop, SoundClock, SoundReading};
use support::{
    LinkConfig, Session, Shown, collecting_receive, h264_send, software_codecs, summarize,
};

const SIZE: (u32, u32) = (320, 180);
const FPS: u32 = 30;

/// [`Sound::behind_us`] while nothing is heard.
const SILENT: i64 = -1;

/// The audio side of a viewer, reduced to what the pictures ask of it:
/// sound that is handed to the output device a fixed time after it was
/// captured. Like the audio worker it renews its reading every 10 ms, for
/// a moment 20 ms ahead.
#[derive(Debug)]
struct Sound {
    /// How long after its capture the sound is played, in microseconds,
    /// or [`SILENT`].
    behind_us: AtomicI64,
}

impl Sound {
    fn silent() -> Arc<Self> {
        Arc::new(Self {
            behind_us: AtomicI64::new(SILENT),
        })
    }

    fn set(&self, behind_us: i64) {
        self.behind_us.store(behind_us, Ordering::Release);
    }
}

impl SoundClock for Sound {
    fn reading(&self) -> Option<SoundReading> {
        let behind_us = self.behind_us.load(Ordering::Acquire);
        if behind_us == SILENT {
            return None;
        }
        let now = now_us();
        let at_us = now - now.rem_euclid(10_000) + 20_000;
        Some(SoundReading {
            capture_samples: wire_samples(at_us - behind_us),
            at_us,
        })
    }
}

fn session(track: u32, sound: &Arc<Sound>) -> Session {
    let mut receive = collecting_receive(TrackId(track));
    let clock: Arc<dyn SoundClock> = Arc::<Sound>::clone(sound);
    receive.sound = Some(clock);
    Session::start(
        h264_send(TrackId(track), FPS, 1_000_000),
        software_codecs(),
        receive,
        software_codecs(),
        LinkConfig {
            jitter_us: 3_000,
            ..LinkConfig::clean(u64::from(track), 10_000)
        },
        SIZE,
        60,
    )
}

/// How long a phase may take on a busy machine to show what it needs.
const PHASE_LIMIT: Duration = Duration::from_secs(60);

/// Whether the sound of `shown` was placed `behind_us` after its capture:
/// the readings and the capture times are in whole milliseconds.
fn sound_behind(shown: &Shown, behind_us: i64) -> bool {
    shown
        .sound_latency_us
        .is_some_and(|sound| (sound - behind_us).abs() <= 3_000)
}

/// How long after its sound `shown` is meant to be shown. Negative: before
/// it.
fn after_sound(shown: &Shown) -> i64 {
    shown.due_latency_us - shown.sound_latency_us.expect("placed on a sound")
}

/// The middle of `values`.
fn median(mut values: Vec<i64>) -> i64 {
    assert!(!values.is_empty(), "pictures were shown");
    values.sort_unstable();
    values[values.len() / 2]
}

/// The pictures shown from `from` on whose sound was placed `behind_us`
/// after its capture.
fn placed_behind(shown: &[Shown], from: usize, behind_us: i64) -> Vec<&Shown> {
    shown[from..]
        .iter()
        .filter(|s| sound_behind(s, behind_us))
        .collect()
}

/// Runs `session` until `count` pictures from `from` on were placed on a
/// sound `behind_us` after their capture, and returns the last `settled`
/// of them: those that come after the slew of a quarter of the stream's
/// time has brought the pictures there.
fn run_until_placed(
    session: &mut Session,
    from: usize,
    behind_us: i64,
    count: usize,
    settled: usize,
) -> Vec<Shown> {
    let reached = session.run_until(PHASE_LIMIT, |shown| {
        placed_behind(shown, from, behind_us).len() >= count
    });
    let placed = placed_behind(session.shown(), from, behind_us);
    assert!(
        reached,
        "{} pictures placed on a sound {behind_us} us behind",
        placed.len()
    );
    placed[placed.len() - settled..]
        .iter()
        .map(|s| **s)
        .collect()
}

/// Checks that `pictures` keep time with their sound: none is meant for
/// a moment before it (20 ms of wobble aside), and the middle one is
/// meant for its moment, 20 ms either way.
fn keep_time(pictures: &[Shown], what: &str) {
    for picture in pictures {
        assert!(
            after_sound(picture) >= -20_000,
            "{what}: picture {} meant for {} us after its sound",
            picture.frame_seq,
            after_sound(picture)
        );
    }
    let middle = median(pictures.iter().map(|s| after_sound(s).abs()).collect());
    assert!(
        middle <= 20_000,
        "{what}: the middle picture is {middle} us off its sound"
    );
}

/// The middle of how long after their capture `shown` were meant to be
/// shown.
fn median_due(shown: &[Shown]) -> i64 {
    median(shown.iter().map(|s| s.due_latency_us).collect())
}

/// What `pictures` show of the pipeline, for the output of a test.
fn describe(pictures: &[Shown]) -> String {
    let summary = summarize(pictures);
    format!(
        "meant for {} us after capture, after their sound by {:?} us; reached the slot {} us \
         (mean, max {}) after capture",
        median_due(pictures),
        pictures
            .iter()
            .filter_map(|s| s.sound_latency_us.map(|_| after_sound(s)))
            .collect::<Vec<_>>(),
        summary.mean_latency_us,
        summary.max_latency_us
    )
}

#[test]
fn pictures_keep_time_with_a_sound_that_starts_moves_and_stops() {
    let sound = Sound::silent();
    let mut session = session(31, &sound);

    // No sound: the pictures are placed by their own timing, as soon as
    // they can be.
    assert!(session.run_until(PHASE_LIMIT, |shown| shown.len() >= 30));
    let silent_stats = session.receive.stats();
    let before_sound = session.shown().len();
    let silent: Vec<Shown> = session.shown()[before_sound - 15..].to_vec();
    assert!(silent.iter().all(|s| s.sound_latency_us.is_none()));
    assert!(!silent_stats.sound.following, "{:?}", silent_stats.sound);
    assert_eq!(silent_stats.sound.offset_us, 0);

    // The sound starts, 150 ms behind its capture. The pictures go there
    // at a quarter of the stream's time: 100 ms in some 12 pictures.
    sound.set(150_000);
    let following = run_until_placed(&mut session, before_sound, 150_000, 30, 12);
    let following_stats = session.receive.stats();

    // Its buffer leaves out a frame: 20 ms less behind.
    sound.set(130_000);
    let before_step = session.shown().len();
    let moved = run_until_placed(&mut session, before_step, 130_000, 20, 12);
    let moved_all: Vec<Shown> = placed_behind(session.shown(), before_step, 130_000)
        .into_iter()
        .copied()
        .collect();
    let moved_stats = session.receive.stats();

    // It stops (muted, deafened, ended): once the pictures are back on
    // their own timing, nothing is placed on a sound.
    sound.set(SILENT);
    let before_stop = session.shown().len();
    let back = |shown: &[Shown]| {
        let after = &shown[before_stop..];
        after.len() >= 45
            && after[after.len() - 15..]
                .iter()
                .all(|s| s.sound_latency_us.is_none())
    };
    assert!(
        session.run_until(PHASE_LIMIT, back),
        "the pictures went back"
    );
    let stopped_stats = session.receive.stats();
    let shown = session.stop();
    let after_stop = &shown[before_stop..];
    let stopped: Vec<Shown> = after_stop[after_stop.len() - 15..].to_vec();

    println!("without sound: {}", describe(&silent));
    println!("with sound 150 ms behind: {}", describe(&following));
    println!("with it 130 ms behind: {}", describe(&moved));
    println!("after it stopped: {}", describe(&stopped));
    println!("following: {:?}", following_stats.sound);
    println!("moved: {:?}", moved_stats.sound);
    println!("stopped: {:?}", stopped_stats.sound);

    // While the sound is heard, a picture is meant to reach the slot when
    // the sound captured with it is played.
    keep_time(&following, "150 ms behind");
    keep_time(&moved, "130 ms behind");
    assert!(following_stats.sound.following);
    assert_eq!(following_stats.sound.engaged, 1);
    assert_eq!(following_stats.sound.hold_limited, 0);
    // Held for the difference between the sound's delay and their own:
    // for something, and for less than the sound's delay.
    assert!(
        (0..150_000).contains(&following_stats.sound.hold_us),
        "{:?}",
        following_stats.sound
    );
    assert!(moved_stats.sound.following);
    // A step of 20 ms is followed from where the pictures are: on the way
    // too, none is meant for a moment before its sound.
    for picture in &moved_all {
        assert!(
            after_sound(picture) >= -20_000,
            "after the step, picture {} meant for {} us after its sound",
            picture.frame_seq,
            after_sound(picture)
        );
    }

    // Without the sound the pictures are back on their own timing, well
    // ahead of where the sound held them, and the statistics say that
    // they follow nothing.
    let (before, after) = (median_due(&silent), median_due(&stopped));
    assert!(
        after < 110_000,
        "{after} us after the sound, {before} us before it"
    );
    assert!(!stopped_stats.sound.following, "{:?}", stopped_stats.sound);
    assert_eq!(stopped_stats.sound.offset_us, 0);
    assert_eq!(stopped_stats.sound.engaged, 1);

    // On the way there and back: every picture in order, none shown or
    // meant before an older one, and no gap meant between two pictures
    // that follow each other as long as the delay itself, but for a
    // picture this machine kept the pipeline from releasing in time: that
    // one is meant for when it was released, and one in five may be. That
    // the timing moves without a jump is tested on times of a test's own
    // in `parties_video::receive::sound_sync`.
    for pair in shown.windows(2) {
        assert!(pair[1].frame_seq > pair[0].frame_seq, "in order");
        assert!(pair[1].decoded_at_us >= pair[0].decoded_at_us);
        assert!(pair[1].due_at_us >= pair[0].due_at_us);
    }
    let gaps: Vec<i64> = shown[before_sound - 15..]
        .windows(2)
        .filter(|pair| pair[1].frame_seq == pair[0].frame_seq + 1)
        .map(|pair| pair[1].due_at_us - pair[0].due_at_us)
        .collect();
    let long = gaps.iter().filter(|&&gap| gap >= 130_000).count();
    println!(
        "the longest gap meant between two pictures: {} us; {long} of {} at 130 ms or more",
        gaps.iter().max().copied().unwrap_or(0),
        gaps.len()
    );
    assert!(gaps.len() >= 60, "{} pairs", gaps.len());
    assert!(
        long * 5 <= gaps.len(),
        "{long} of {} gaps of 130 ms or more",
        gaps.len()
    );
    // The pictures on the way are out of sync, and counted.
    assert!(
        stopped_stats.sound.out_of_sync >= 1,
        "{:?}",
        stopped_stats.sound
    );
    assert_eq!(stopped_stats.drops.get(ReceiveDrop::DecodeFailed), 0);
    assert_eq!(stopped_stats.drops.get(ReceiveDrop::Discontinuity), 0);
    assert_eq!(stopped_stats.decoders_created, 1);
}

#[test]
fn a_sound_too_far_behind_is_not_waited_for_and_counted() {
    // Stamps that say the sound is three seconds behind its pictures.
    let sound = Sound::silent();
    sound.set(3_000_000);
    let mut session = session(32, &sound);
    // Such a timing is doubted for 400 ms after its first reading, which
    // the first picture brings (it could be sound from before a pause):
    // nothing is held for it meanwhile.
    assert!(session.run_until(PHASE_LIMIT, |shown| !shown.is_empty()));
    let first = session.shown()[0];
    assert!(first.sound_latency_us.is_none(), "{first:?}");
    // Then the pictures go to the bound at their pace: 400 ms in 1.6 s of
    // the stream, some 48 pictures.
    let late = run_until_placed(&mut session, 0, 3_000_000, 72, 12);
    let stats = session.receive.stats();
    let shown = session.stop();
    let latency = median_due(&late);
    println!(
        "a sound 3 s behind: pictures {}, {:?}",
        describe(&late),
        stats.sound
    );
    // Held to the bound (400 ms after they arrived) and not for the
    // sound, and the statistics say that the stream is out of sync, and
    // by how much.
    assert!(
        (380_000..1_000_000).contains(&latency),
        "{latency} us from capture to the moment meant"
    );
    assert!(stats.sound.following);
    assert!(stats.sound.hold_limited >= 30, "{:?}", stats.sound);
    assert!(stats.sound.out_of_sync >= 30, "{:?}", stats.sound);
    assert!(stats.sound.offset_us < -2_000_000, "{:?}", stats.sound);
    assert!(
        (stats.sound.hold_us - 400_000).abs() <= 20_000,
        "{:?}",
        stats.sound
    );
    for pair in shown.windows(2) {
        assert!(pair[1].frame_seq > pair[0].frame_seq, "in order");
    }
}

#[test]
fn a_clock_with_nothing_to_say_changes_nothing() {
    // A stream whose sound is never heard: the pipeline has a clock to
    // ask and gets no reading.
    let sound = Sound::silent();
    let mut session = session(33, &sound);
    assert!(session.run_until(PHASE_LIMIT, |shown| shown.len() >= 36));
    let stats = session.receive.stats();
    let shown = session.stop();
    let summary = summarize(&shown);
    let due = median_due(&shown);
    println!(
        "no reading: {} pictures, meant for {due} us after capture, reached the slot {} us \
         (mean, max {}) after it, {:?}",
        summary.count, summary.mean_latency_us, summary.max_latency_us, stats.sound
    );
    // Every picture is placed by its own timing, and that is as soon as
    // it can be.
    assert!(shown.iter().all(|s| s.sound_latency_us.is_none()));
    assert!(!stats.sound.following);
    assert_eq!(
        (
            stats.sound.engaged,
            stats.sound.out_of_sync,
            stats.sound.hold_limited
        ),
        (0, 0, 0)
    );
    assert_eq!(stats.drops.get(ReceiveDrop::LateForSound), 0);
    assert!(due < 100_000, "meant for {due} us after capture");
}
