//! The kit end to end, briefly: a server, a publisher behind a relay and
//! two viewers, on both stacks. The scenarios with the thresholds of the
//! C++ tests are in `video_network.rs` and `voice_congestion.rs`; this
//! only checks that media flows, with margins wide enough for a loaded
//! machine.

use parties_testkit::scenario::{Expect, VideoScenario, run_video};
use parties_testkit::{CongestionControl, KitConfig, LinkImpairment, StackConfig, StackKind};

fn short_clean_run(stack: StackConfig) {
    let link = LinkImpairment::impair(0.0, 10, 0, 0.0);
    let anything = Expect {
        min_fps: 0.0,
        max_freeze_ms: i64::MAX,
        max_p95_ms: i64::MAX,
        max_bursts: u32::MAX,
        max_forced_keyframes: u32::MAX,
    };
    let scenario = VideoScenario {
        name: "smoke",
        target_bps: 2_000_000,
        sharer_up: link,
        viewer_down: link,
        viewer_up: link,
        v: anything,
        d: anything,
        warmup_ms: 1500,
        measure_ms: 2000,
    };
    let config = KitConfig {
        stack,
        ..KitConfig::default()
    };
    let outcome = run_video(&scenario, &config).expect("the scenario runs");
    print!("{}", outcome.report());

    // On a quiet machine 120 frames and 100 voice datagrams are sent in
    // the two seconds. A busy one sends fewer, as its threads run late:
    // what is checked is that what was sent arrives, most of it, not how
    // much a machine managed to send.
    assert!(
        outcome.publisher.frames_sent >= 10,
        "{:?}",
        outcome.publisher
    );
    assert!(
        outcome.voice_sent >= 10,
        "{} voice datagrams",
        outcome.voice_sent
    );
    let frames_sent = usize::try_from(outcome.publisher.frames_sent).expect("a count");
    let voice_sent = usize::try_from(outcome.voice_sent).expect("a count");
    for (who, viewer) in [("V", &outcome.v), ("D", &outcome.d)] {
        assert!(
            viewer.video.video.decoded * 2 >= frames_sent,
            "{who}: {:?} of {} frames",
            viewer.video,
            outcome.publisher.frames_sent
        );
        assert!(
            viewer.voice.received * 2 >= voice_sent,
            "{who}: {:?} of {} datagrams",
            viewer.voice,
            outcome.voice_sent
        );
        assert!(viewer.session.is_some(), "{who} is a session of the server");
    }
    // V is behind 20 ms of path that D does not have: no machine makes a
    // path shorter.
    assert!(outcome.v.video.video.p50_ms >= 20, "{:?}", outcome.v.video);
    assert_eq!(outcome.publisher.frames.failed, 0);
    assert!(
        outcome.sharer_up.forwarded > 0,
        "the relay carried the stream"
    );
}

#[test]
fn media_flows_on_parties_transport() {
    short_clean_run(StackConfig::WRAPPED);
}

#[test]
fn media_flows_on_the_library_directly() {
    let stack = StackConfig::new(StackKind::Raw(CongestionControl::Bbr));
    assert_eq!(stack.name(), "raw-bbr");
    assert_eq!(StackConfig::from_name("raw-bbr"), Some(stack));
    short_clean_run(stack);
}
