//! The questions of `docs/rust-rewrite/06-server-design.md` section 6.3,
//! as measurements.
//!
//! These print numbers and assert little: only that the measurement itself
//! worked. Ignored by default, like the scenarios; run with
//!
//! ```text
//! cargo test -p parties-testkit --release --test transport_questions -- --ignored --test-threads=1 --nocapture
//! ```
//!
//! The environment picks the variant: see
//! `parties_testkit::KitConfig::from_env`.

use parties_testkit::KitConfig;
use parties_testkit::relay::LinkImpairment;
use parties_testkit::scenario::{Expect, VideoScenario, run_fanout, run_saturation, run_video};
use parties_transport::stream::priority;

/// How the library schedules datagrams against stream data, and whether
/// stream priorities change it: voice and the control stream next to a
/// bulk stream that takes everything a 2 Mbit/s uplink carries, at the
/// priority of a file transfer, of a video frame and of the control
/// stream.
#[test]
#[ignore = "takes 40 s and measures milliseconds: run alone, see the file header"]
fn datagrams_and_control_beside_a_saturating_stream() {
    let config = KitConfig::from_env();
    println!("[saturation] {}", config.describe());
    for bulk in [
        None,
        Some(priority::FILE),
        Some(priority::VIDEO_DELTA),
        Some(priority::CONTROL),
    ] {
        let outcome = run_saturation(bulk, &config).expect("the scenario runs");
        print!("{}", outcome.report());
        assert!(outcome.voice_sent > 0, "voice was offered");
        if bulk.is_some() {
            assert!(outcome.bulk_bps > 0, "the bulk stream carried something");
        }
    }
}

/// How late the "all acknowledged" signal of a frame stream is: a clean
/// path of 50 ms round trip, at a bitrate whose frames take several
/// packets and at one whose frames take one or two. The sender's "ack
/// wait" is the time from the end of the write to the signal; what it adds
/// to the round trip is the latency of the signal.
#[test]
#[ignore = "takes 20 s and measures milliseconds: run alone, see the file header"]
fn latency_of_the_all_acknowledged_signal() {
    let config = KitConfig::from_env();
    println!("[ack] {}", config.describe());
    let link = LinkImpairment::impair(0.0, 25, 0, 0.0);
    let anything = Expect {
        min_fps: 0.0,
        max_freeze_ms: i64::MAX,
        max_p95_ms: i64::MAX,
        max_bursts: u32::MAX,
        max_forced_keyframes: u32::MAX,
    };
    for (name, target_bps) in [("ack-4mbps", 4_000_000), ("ack-800kbps", 800_000)] {
        let scenario = VideoScenario {
            name,
            target_bps,
            sharer_up: link,
            viewer_down: link,
            viewer_up: link,
            v: anything,
            d: anything,
            warmup_ms: 2000,
            measure_ms: 6000,
        };
        let outcome = run_video(&scenario, &config).expect("the scenario runs");
        print!("{}", outcome.report());
        let waits = outcome.publisher.frames.ack_wait();
        println!(
            "[{name}] sender: path round trip 50 ms; ack wait min {} p50 {} p95 {} max {} us over {} frames",
            waits.min, waits.p50, waits.p95, waits.max, waits.count
        );
        assert!(waits.count > 100, "frames were acknowledged");
    }
}

/// Whether a controller freezes the stream when it probes for the
/// round-trip time: the scenario `steady-rtt-50ms` of the C++ test, but on
/// links that carry 6 Mbit/s, so that the controller's estimate of the
/// path is a real one, and for 25 s, so that a probe every 10 s shows at
/// least twice. Without the cap a controller on loopback sees a path
/// without limit.
#[test]
#[ignore = "takes 30 s and measures milliseconds: run alone, see the file header"]
fn probing_for_the_round_trip_time_on_a_capped_path() {
    let config = KitConfig::from_env();
    println!("[probe-rtt] {}", config.describe());
    let link = LinkImpairment::impair(0.0, 12, 0, 6_000_000.0);
    let steady = Expect {
        min_fps: 55.0,
        max_freeze_ms: 100,
        max_p95_ms: 120,
        max_bursts: 2,
        max_forced_keyframes: 1,
    };
    let scenario = VideoScenario {
        name: "steady-capped-6mbps",
        target_bps: 4_000_000,
        sharer_up: link,
        viewer_down: link,
        viewer_up: LinkImpairment::impair(0.0, 12, 0, 0.0),
        v: steady,
        d: steady,
        warmup_ms: 3000,
        measure_ms: 25_000,
    };
    let outcome = run_video(&scenario, &config).expect("the scenario runs");
    print!("{}", outcome.report());
    assert!(outcome.v.video.video.decoded > 0, "video arrived");
}

/// What one short-lived task per frame and viewer costs: a 60 frames a
/// second track of small frames forwarded to 8, 24 and 48 viewers by the
/// server's single thread.
#[test]
#[ignore = "takes 40 s and measures milliseconds: run alone, see the file header"]
fn cost_of_a_task_per_frame_and_viewer() {
    let config = KitConfig::from_env();
    println!("[fanout] {}", config.describe());
    for viewers in [8, 24, 48] {
        let outcome = run_fanout(viewers, 800_000, &config).expect("the scenario runs");
        print!("{}", outcome.report());
        assert!(outcome.streams_per_second > 0.0, "frames were forwarded");
    }
}
