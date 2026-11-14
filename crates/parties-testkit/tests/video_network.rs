//! The scenarios of `tests/video_network_test.cpp`, with its network
//! conditions and its thresholds, against the QUIC stack of 2.0.
//!
//! Every scenario is ignored by default: together they take three minutes,
//! and they measure milliseconds, so they must not run next to each other
//! or next to anything else that loads the machine. Run them with
//!
//! ```text
//! cargo test -p parties-testkit --release --test video_network -- --ignored --test-threads=1 --nocapture
//! ```
//!
//! The environment picks the variant that is measured: see
//! `parties_testkit::KitConfig::from_env`. The default is
//! `parties-transport` as it is.
//!
//! A scenario fails when it misses a threshold of the C++ test. The
//! thresholds are not adjusted here: what a variant misses, and by how
//! much, is the result of the transport spike
//! (`docs/rust-rewrite/12-decisions.md`, D-02).

use parties_testkit::KitConfig;
use parties_testkit::scenario::{run_outage, run_video, video_scenario};

fn run(name: &str) {
    let config = KitConfig::from_env();
    let scenario = video_scenario(name).expect("a scenario of the C++ test");
    let outcome = run_video(&scenario, &config).expect("the scenario runs");
    println!("[{name}] {}", config.describe());
    print!("{}", outcome.report());
    assert!(outcome.passed(), "{name}: {:?}", outcome.failures);
}

#[test]
#[ignore = "takes 15 to 25 s and measures milliseconds: run alone, see the file header"]
fn clean() {
    run("clean");
}

#[test]
#[ignore = "takes 15 to 25 s and measures milliseconds: run alone, see the file header"]
fn steady_rtt_50ms() {
    run("steady-rtt-50ms");
}

#[test]
#[ignore = "takes 15 to 25 s and measures milliseconds: run alone, see the file header"]
fn viewer_loss_10pct() {
    run("viewer-loss-10pct");
}

#[test]
#[ignore = "takes 15 to 25 s and measures milliseconds: run alone, see the file header"]
fn loss_2pct() {
    run("loss-2pct");
}

#[test]
#[ignore = "takes 15 to 25 s and measures milliseconds: run alone, see the file header"]
fn loss_10pct() {
    run("loss-10pct");
}

#[test]
#[ignore = "takes 15 to 25 s and measures milliseconds: run alone, see the file header"]
fn loss_25pct() {
    run("loss-25pct");
}

#[test]
#[ignore = "takes 15 to 25 s and measures milliseconds: run alone, see the file header"]
fn burst_loss() {
    run("burst-loss");
}

#[test]
#[ignore = "takes 15 to 25 s and measures milliseconds: run alone, see the file header"]
fn rtt_300ms_3pct() {
    run("rtt-300ms-3pct");
}

#[test]
#[ignore = "takes 15 to 25 s and measures milliseconds: run alone, see the file header"]
fn viewer_collapse() {
    run("viewer-collapse");
}

#[test]
#[ignore = "takes 15 to 25 s and measures milliseconds: run alone, see the file header"]
fn sharer_collapse() {
    run("sharer-collapse");
}

/// Not a scenario of the C++ test and without a threshold of its own: how
/// long video and voice take to come back after the viewer's path was cut
/// for two seconds. It only requires that both do come back.
#[test]
#[ignore = "takes 15 to 25 s and measures milliseconds: run alone, see the file header"]
fn outage_2s_recovers() {
    let config = KitConfig::from_env();
    let outcome = run_outage(2000, &config).expect("the scenario runs");
    println!("[outage] {}", config.describe());
    print!("{}", outcome.report());
    assert!(outcome.video_recovery_ms.is_some(), "video came back");
    assert!(outcome.voice_recovery_ms.is_some(), "voice came back");
}
