//! The two scenarios of `tests/voice_congestion_test.cpp`, with its link
//! and its thresholds, against the QUIC stack of 2.0.
//!
//! One direction of a client's path carries 8 KB/s behind half a second of
//! drop-tail queue while voice of twice that rate crosses it for ten
//! seconds. The client probes its control stream meanwhile. The pass
//! criteria of the C++ test:
//!
//! - the 95th percentile of the voice latency over the last two seconds is
//!   below 1500 ms;
//! - control round trips keep being answered in the second half, and the
//!   one outstanding at the end has waited less than 5000 ms.
//!
//! Ignored by default, like the video scenarios; run with
//!
//! ```text
//! cargo test -p parties-testkit --release --test voice_congestion -- --ignored --test-threads=1 --nocapture
//! ```
//!
//! `PARTIES_TESTKIT_DATAGRAMS=transport` measures the transport's send
//! buffer alone, without the ported gate; see
//! `parties_testkit::KitConfig::from_env`.

use parties_testkit::KitConfig;
use parties_testkit::scenario::{Shaped, run_voice};

fn run(shaped: Shaped) {
    let config = KitConfig::from_env();
    let outcome = run_voice(shaped, &config).expect("the scenario runs");
    println!("[{shaped:?}] {}", config.describe());
    print!("{}", outcome.report());
    assert!(outcome.passed(), "{shaped:?}: {:?}", outcome.failures);
}

#[test]
#[ignore = "takes 12 s and measures milliseconds: run alone, see the file header"]
fn downlink() {
    run(Shaped::Downlink);
}

#[test]
#[ignore = "takes 12 s and measures milliseconds: run alone, see the file header"]
fn uplink() {
    run(Shaped::Uplink);
}
