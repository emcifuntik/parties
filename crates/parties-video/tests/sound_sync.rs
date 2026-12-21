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
//! These run in real time, in debug builds, next to other tests: the
//! bounds are wider than what the pipeline does on a quiet machine, and
//! the numbers the tests print (`--nocapture`) say what that is.
//!
//! What they measure is when a thread of the pipeline ran, to 20 ms. A
//! build next to them keeps every core busy, and a thread that wakes
//! then waits its turn for longer than that: so each test runs in a
//! process of its own, ahead of such work
//! ([`parties_testkit::ahead`]). The rules themselves, on times of a
//! test's own, are tested in `parties_video::receive::sound_sync`.

mod support;

use std::sync::Arc;
use std::sync::atomic::{AtomicI64, Ordering};
use std::time::Duration;

use parties_proto::ids::TrackId;
use parties_testkit::ahead::ahead_of_other_work;
use parties_video::clock::{now_us, wire_samples};
use parties_video::limits::SOUND_TOLERANCE_US;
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

/// The pictures that reached the slot from `from_us` to `to_us`.
fn between(shown: &[Shown], from_us: i64, to_us: i64) -> Vec<&Shown> {
    shown
        .iter()
        .filter(|s| s.decoded_at_us > from_us && s.decoded_at_us <= to_us)
        .collect()
}

/// The middle of how long after their capture `shown` reached the slot.
fn median_latency(shown: &[&Shown]) -> i64 {
    let mut latencies: Vec<i64> = shown.iter().map(|s| s.latency_us).collect();
    assert!(!latencies.is_empty(), "pictures were shown");
    latencies.sort_unstable();
    latencies[latencies.len() / 2]
}

#[test]
fn pictures_keep_time_with_a_sound_that_starts_moves_and_stops() {
    if ahead_of_other_work("pictures_keep_time_with_a_sound_that_starts_moves_and_stops") {
        return;
    }
    let sound = Sound::silent();
    let mut session = session(31, &sound);

    // No sound: the pictures are shown as soon as they can be.
    session.run_for(Duration::from_millis(1_500));
    let silent_until = now_us();
    let silent_stats = session.receive.stats();
    assert!(!silent_stats.sound.following, "{:?}", silent_stats.sound);
    assert_eq!(silent_stats.sound.offset_us, 0);

    // The sound starts, 150 ms behind its capture.
    sound.set(150_000);
    session.run_for(Duration::from_millis(2_000));
    let following_until = now_us();
    let following_stats = session.receive.stats();

    // Its buffer leaves out a frame: 20 ms less behind.
    sound.set(130_000);
    session.run_for(Duration::from_millis(1_500));
    let moved_until = now_us();
    let moved_stats = session.receive.stats();

    // It stops (muted, deafened, ended).
    sound.set(SILENT);
    session.run_for(Duration::from_millis(2_500));
    let stopped_until = now_us();
    let stopped_stats = session.receive.stats();
    let shown = session.stop();

    let silent = median_latency(&between(&shown, silent_until - 1_000_000, silent_until));
    let following = between(&shown, following_until - 1_000_000, following_until);
    let moved = between(&shown, moved_until - 700_000, moved_until);
    let stopped = median_latency(&between(&shown, stopped_until - 1_000_000, stopped_until));
    let spread = |pictures: &[&Shown]| {
        let summary = summarize(pictures.iter().copied());
        (summary.mean_latency_us, summary.max_latency_us)
    };
    println!(
        "from capture to the slot: {silent} us without sound; {} us (mean and max {:?}) with \
         sound 150 ms behind; {} us (mean and max {:?}) with it 130 ms behind; {stopped} us \
         after it stopped",
        median_latency(&following),
        spread(&following),
        median_latency(&moved),
        spread(&moved),
    );
    println!("following: {:?}", following_stats.sound);
    println!("moved: {:?}", moved_stats.sound);
    println!("stopped: {:?}", stopped_stats.sound);

    // While the sound is heard, a picture reaches the slot when the sound
    // captured with it is played: 20 ms either way, each one.
    for (pictures, behind_us) in [(&following, 150_000), (&moved, 130_000)] {
        assert!(pictures.len() >= 12, "{} pictures", pictures.len());
        for picture in pictures.iter() {
            assert!(
                (picture.latency_us - behind_us).abs() <= 20_000,
                "picture {} reached the slot {} us after its capture, its sound {behind_us} us",
                picture.frame_seq,
                picture.latency_us
            );
        }
    }
    assert!(following_stats.sound.following);
    assert_eq!(following_stats.sound.engaged, 1);
    assert_eq!(following_stats.sound.hold_limited, 0);
    assert!(
        following_stats.sound.offset_us.abs() <= 20_000,
        "{:?}",
        following_stats.sound
    );
    // Held for the difference between the sound's delay and their own.
    assert!(
        (following_stats.sound.hold_us - (150_000 - silent)).abs() <= 30_000,
        "{:?} against {silent} us without sound",
        following_stats.sound
    );
    assert!(moved_stats.sound.following);
    assert!(moved_stats.sound.offset_us.abs() <= 20_000);

    // Without the sound the pictures are as fast as before it, and the
    // statistics say that they follow nothing.
    assert!(
        (stopped - silent).abs() <= 15_000,
        "{stopped} us after the sound, {silent} us before it"
    );
    assert!(!stopped_stats.sound.following, "{:?}", stopped_stats.sound);
    assert_eq!(stopped_stats.sound.offset_us, 0);
    assert_eq!(stopped_stats.sound.engaged, 1);

    // On the way there and back: every picture in order, none shown
    // before an older one, and no gap between two pictures as long as the
    // delay itself.
    for pair in shown.windows(2) {
        assert!(pair[1].frame_seq > pair[0].frame_seq, "in order");
        assert!(pair[1].decoded_at_us >= pair[0].decoded_at_us);
    }
    let longest_gap = between(&shown, silent_until - 500_000, stopped_until)
        .windows(2)
        .map(|pair| pair[1].decoded_at_us - pair[0].decoded_at_us)
        .max()
        .unwrap_or(0);
    println!("the longest gap between two pictures: {longest_gap} us");
    assert!(
        longest_gap < 130_000,
        "a gap of {longest_gap} us between two pictures"
    );
    // The pictures on the way are out of sync and counted; the others
    // are not: the way there is 130 ms at a quarter of the stream's
    // time, some 16 pictures, and the way after the step is 20 ms.
    let out_of_sync = stopped_stats.sound.out_of_sync;
    assert!(
        (1..=45).contains(&out_of_sync),
        "{out_of_sync} pictures out of sync"
    );
    assert_eq!(
        following_stats.sound.out_of_sync, moved_stats.sound.out_of_sync,
        "a step of 20 ms stays within {SOUND_TOLERANCE_US} us"
    );
    assert_eq!(stopped_stats.drops.get(ReceiveDrop::DecodeFailed), 0);
    assert_eq!(stopped_stats.drops.get(ReceiveDrop::Discontinuity), 0);
    assert_eq!(stopped_stats.decoders_created, 1);
}

#[test]
fn a_sound_too_far_behind_is_not_waited_for_and_counted() {
    if ahead_of_other_work("a_sound_too_far_behind_is_not_waited_for_and_counted") {
        return;
    }
    // Stamps that say the sound is three seconds behind its pictures.
    let sound = Sound::silent();
    sound.set(3_000_000);
    let mut session = session(32, &sound);
    // Such a timing is doubted for 400 ms (it could be sound from before
    // a pause): nothing is held for it meanwhile.
    session.run_for(Duration::from_millis(300));
    let doubted = session.receive.stats();
    assert!(!doubted.sound.following, "{:?}", doubted.sound);
    assert_eq!(doubted.sound.hold_limited, 0);
    // Then the pictures go to the bound at their pace: 1.6 s.
    session.run_for(Duration::from_millis(3_400));
    let stats = session.receive.stats();
    let until = now_us();
    let shown = session.stop();
    let late = between(&shown, until - 1_000_000, until);
    let latency = median_latency(&late);
    println!(
        "a sound 3 s behind: pictures {latency} us after capture, {:?}",
        stats.sound
    );
    // Held to the bound (400 ms after they arrived) and no longer, and
    // the statistics say that the stream is out of sync, and by how much.
    assert!(late.len() >= 12, "{} pictures", late.len());
    assert!(
        (380_000..520_000).contains(&latency),
        "{latency} us from capture to the slot"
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
    if ahead_of_other_work("a_clock_with_nothing_to_say_changes_nothing") {
        return;
    }
    // A stream whose sound is never heard: the pipeline has a clock to
    // ask and gets no reading.
    let sound = Sound::silent();
    let mut session = session(33, &sound);
    session.run_for(Duration::from_millis(2_000));
    let stats = session.receive.stats();
    let shown = session.stop();
    let summary = summarize(&shown);
    println!(
        "no reading: {} pictures, latency mean {} max {} us, {:?}",
        summary.count, summary.mean_latency_us, summary.max_latency_us, stats.sound
    );
    assert!(summary.count >= 36, "{} pictures", summary.count);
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
    assert!(
        summary.mean_latency_us < 100_000,
        "mean latency {} us",
        summary.mean_latency_us
    );
}
