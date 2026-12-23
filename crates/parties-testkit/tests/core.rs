//! The parts of the kit that decide without a transport: the forwarding
//! core, the shadow of the datagram queue, the path sampler and the
//! numbers of a report.

use parties_media::VIDEO_KEYFRAME_REQUEST_COOLDOWN_MS;
use parties_proto::ids::TrackId;
use parties_testkit::dgram::QueueShadow;
use parties_testkit::metrics::{
    DecodedFrame, Distribution, VoicePacket, first_decoded_after, percentile, video_report,
    voice_report,
};
use parties_testkit::sfu::{
    Action, ForwardedFrame, ForwardingCore, PathReading, PathSampler, ViewerPath,
};

const TRACK: TrackId = TrackId(7);
const PUBLISHER: u64 = 1;
const VIEWER: u64 = 2;
const OTHER: u64 = 3;
const COOLDOWN_US: i64 = VIDEO_KEYFRAME_REQUEST_COOLDOWN_MS as i64 * 1000;

fn frame(frame_seq: u32, keyframe: bool) -> ForwardedFrame {
    ForwardedFrame {
        track: TRACK,
        frame_seq,
        keyframe,
        len: if keyframe { 25_000 } else { 8_000 },
    }
}

/// A core with one track, and `viewers` subscribed and past their first
/// keyframe at time 0. Frames 0 (the keyframe) and 1 were forwarded.
fn core_with(viewers: &[u64]) -> ForwardingCore {
    let mut core = ForwardingCore::new();
    let mut actions = Vec::new();
    core.publish(TRACK, PUBLISHER);
    for &viewer in viewers {
        core.subscribe(viewer, TRACK, 0, &mut actions);
    }
    core.on_frame(&frame(0, true), 0, |_| 0, &mut actions);
    core.on_frame(&frame(1, false), 16_000, |_| 0, &mut actions);
    core
}

fn request() -> Action {
    Action::RequestKeyframe {
        publisher: PUBLISHER,
        track: TRACK,
    }
}

#[test]
fn a_new_viewer_waits_for_a_keyframe_and_the_publisher_is_asked_once() {
    let mut core = ForwardingCore::new();
    let mut actions = Vec::new();
    core.publish(TRACK, PUBLISHER);
    assert_eq!(core.publisher_of(TRACK), Some(PUBLISHER));

    core.subscribe(VIEWER, TRACK, 1000, &mut actions);
    assert_eq!(actions, [request()]);
    // Subscribing again is no new subscription.
    actions.clear();
    core.subscribe(VIEWER, TRACK, 2000, &mut actions);
    assert_eq!(actions, []);

    // A delta frame is not forwarded; the request it would cause is inside
    // the cooldown and is put off, not sent.
    core.on_frame(&frame(5, false), 3000, |_| 0, &mut actions);
    assert_eq!(actions, []);
    assert_eq!(core.gate_dropped(VIEWER), 1);

    // The keyframe is forwarded, and what was queued before it is aborted.
    core.on_frame(&frame(6, true), 20_000, |_| 0, &mut actions);
    assert_eq!(
        actions,
        [
            Action::AbortOlder {
                viewer: VIEWER,
                track: TRACK,
                before_seq: 6
            },
            Action::Forward { viewer: VIEWER }
        ]
    );
    // The request that was put off is dropped: a keyframe went out since.
    actions.clear();
    core.tick(COOLDOWN_US + 10_000, &mut actions);
    assert_eq!(actions, []);
}

#[test]
fn a_viewer_over_its_budget_loses_the_frame_and_its_queue_and_no_one_else_does() {
    let mut core = core_with(&[VIEWER, OTHER]);
    let mut actions = Vec::new();
    // The smallest budget is 64 KiB; viewer 2 has a megabyte outstanding.
    let outstanding = |viewer| if viewer == VIEWER { 1_000_000 } else { 0 };

    core.on_frame(&frame(2, false), 32_000, outstanding, &mut actions);
    assert_eq!(
        actions,
        [
            Action::AbortAll {
                viewer: VIEWER,
                track: TRACK
            },
            Action::Forward { viewer: OTHER }
        ]
    );
    // Still over budget: the next frame is dropped too, without a second
    // abort and without a keyframe request, which could not help yet.
    actions.clear();
    core.on_frame(&frame(3, false), 48_000, outstanding, &mut actions);
    assert_eq!(actions, [Action::Forward { viewer: OTHER }]);
    assert_eq!(core.gate_dropped(VIEWER), 2);
    assert_eq!(core.gate_dropped(OTHER), 0);

    // Back under budget: the delta is still dropped, and now the publisher
    // is asked for the keyframe the viewer needs.
    actions.clear();
    core.on_frame(&frame(4, false), COOLDOWN_US + 64_000, |_| 0, &mut actions);
    assert_eq!(actions, [Action::Forward { viewer: OTHER }, request()]);
}

#[test]
fn keyframe_requests_to_the_publisher_are_coalesced_and_put_off() {
    let mut core = core_with(&[VIEWER]);
    let mut actions = Vec::new();
    // The subscription asked at time 0, so the cooldown runs until 1 s.
    core.request_keyframe(TRACK, 100_000, &mut actions);
    core.request_keyframe(TRACK, 200_000, &mut actions);
    assert_eq!(actions, []);
    core.tick(COOLDOWN_US - 1, &mut actions);
    assert_eq!(actions, []);
    // When the cooldown ends, one request goes out for all of them.
    core.tick(COOLDOWN_US, &mut actions);
    assert_eq!(actions, [request()]);
    actions.clear();
    core.tick(COOLDOWN_US + 5_000, &mut actions);
    assert_eq!(actions, []);
    // After the cooldown a request goes out at once.
    core.request_keyframe(TRACK, 2 * COOLDOWN_US, &mut actions);
    assert_eq!(actions, [request()]);
}

#[test]
fn a_viewers_requests_are_rate_limited_and_paced() {
    let mut core = core_with(&[VIEWER]);
    let mut actions = Vec::new();
    let now = 10 * COOLDOWN_US;
    // The first one passes; the viewer's own backoff holds the next ones.
    for step in 0..10 {
        core.on_viewer_request(VIEWER, TRACK, now + step, 0, &mut actions);
    }
    assert_eq!(actions, [request()]);
    // One second later the backoff lets one more through.
    actions.clear();
    core.on_viewer_request(VIEWER, TRACK, now + COOLDOWN_US, 0, &mut actions);
    assert_eq!(actions, [request()]);

    // A session that does not watch the track gets nothing.
    actions.clear();
    core.on_viewer_request(OTHER, TRACK, now + 5 * COOLDOWN_US, 0, &mut actions);
    assert_eq!(actions, []);
}

#[test]
fn a_throttled_viewer_cannot_force_a_keyframe() {
    let mut core = core_with(&[VIEWER]);
    let mut actions = Vec::new();
    let now = 10 * COOLDOWN_US;
    core.on_frame(&frame(2, false), now, |_| 1_000_000, &mut actions);
    actions.clear();
    // It waits for a keyframe and is over its budget: a keyframe now would
    // be dropped for it too.
    core.on_viewer_request(VIEWER, TRACK, now + 1000, 1_000_000, &mut actions);
    assert_eq!(actions, []);
    // Under budget again, its request passes.
    core.on_viewer_request(VIEWER, TRACK, now + 2000, 0, &mut actions);
    assert_eq!(actions, [request()]);
}

#[test]
fn a_failed_send_holds_the_viewer_until_a_keyframe() {
    let mut core = core_with(&[VIEWER]);
    let mut actions = Vec::new();
    let now = 10 * COOLDOWN_US;
    core.on_send_failed(VIEWER, TRACK, now, &mut actions);
    assert_eq!(actions, [request()]);
    actions.clear();
    core.on_frame(&frame(2, false), now + 16_000, |_| 0, &mut actions);
    assert_eq!(actions, [], "a delta frame is not forwarded");
    core.on_frame(&frame(3, true), now + 32_000, |_| 0, &mut actions);
    assert!(actions.contains(&Action::Forward { viewer: VIEWER }));
}

#[test]
fn a_session_that_leaves_takes_its_tracks_and_subscriptions_along() {
    let mut core = core_with(&[VIEWER, OTHER]);
    let mut actions = Vec::new();
    core.remove_session(VIEWER);
    core.on_frame(&frame(2, false), 32_000, |_| 0, &mut actions);
    assert_eq!(actions, [Action::Forward { viewer: OTHER }]);

    core.remove_session(PUBLISHER);
    assert_eq!(core.publisher_of(TRACK), None);
    actions.clear();
    core.on_frame(&frame(3, false), 48_000, |_| 0, &mut actions);
    assert_eq!(actions, []);
}

#[test]
fn the_budget_grows_with_the_round_trip_time_and_with_loss() {
    let mut core = core_with(&[VIEWER]);
    let mut actions = Vec::new();
    // A second of frames, so that the track has a rate.
    for seq in 2..80 {
        core.on_frame(
            &frame(seq, false),
            i64::from(seq) * 16_667,
            |_| 0,
            &mut actions,
        );
    }
    let near = core.budget(VIEWER, TRACK);
    core.set_path(
        VIEWER,
        ViewerPath {
            min_rtt_us: 300_000,
            srtt_us: 310_000,
            loss_permille: 0,
        },
    );
    let far = core.budget(VIEWER, TRACK);
    core.set_path(
        VIEWER,
        ViewerPath {
            min_rtt_us: 300_000,
            srtt_us: 310_000,
            loss_permille: 30,
        },
    );
    let far_and_lossy = core.budget(VIEWER, TRACK);
    assert!(
        near < far && far < far_and_lossy,
        "{near} {far} {far_and_lossy}"
    );
}

// ---------------------------------------------------------------------------
// The path sampler
// ---------------------------------------------------------------------------

#[test]
fn the_sampler_keeps_the_smallest_smoothed_time_when_the_transport_tells_no_minimum() {
    let mut sampler = PathSampler::default();
    let reading = |srtt_us| PathReading {
        srtt_us,
        min_rtt_us: None,
        packets: None,
    };
    assert_eq!(sampler.sample(&reading(40_000)).min_rtt_us, 40_000);
    assert_eq!(sampler.sample(&reading(25_000)).min_rtt_us, 25_000);
    let path = sampler.sample(&reading(90_000));
    assert_eq!(
        (path.min_rtt_us, path.srtt_us, path.loss_permille),
        (25_000, 90_000, 0)
    );
    // Clamped to a millisecond and to a second.
    assert_eq!(sampler.sample(&reading(10)).srtt_us, 1000);
    assert_eq!(sampler.sample(&reading(5_000_000)).srtt_us, 1_000_000);
}

#[test]
fn the_sampler_turns_packet_counts_into_permille_of_loss() {
    let mut sampler = PathSampler::default();
    let reading = |sent, lost| PathReading {
        srtt_us: 20_000,
        min_rtt_us: Some(18_000),
        packets: Some((sent, lost)),
    };
    assert_eq!(sampler.sample(&reading(1000, 0)).loss_permille, 0);
    let path = sampler.sample(&reading(2000, 50));
    assert_eq!((path.min_rtt_us, path.loss_permille), (18_000, 50));
    // Too few packets say nothing: the last value stays.
    assert_eq!(sampler.sample(&reading(2010, 60)).loss_permille, 50);
    assert_eq!(sampler.sample(&reading(3010, 60)).loss_permille, 0);
}

// ---------------------------------------------------------------------------
// The shadow of the datagram queue
// ---------------------------------------------------------------------------

/// The transport's own arithmetic: what it reports free for `used` bytes.
fn free(capacity: usize, overhead: usize, used: usize) -> usize {
    capacity.saturating_sub(used).saturating_sub(overhead)
}

#[test]
fn the_shadow_tells_which_datagrams_left_and_how_long_they_waited() {
    const CAPACITY: usize = 1000;
    const OVERHEAD: usize = 32;
    let mut shadow = QueueShadow::new(CAPACITY, OVERHEAD);
    let cost = 100 + OVERHEAD;
    for index in 0..5 {
        shadow.push(100, index * 1000, || panic!("nothing is evicted"));
    }
    assert_eq!(shadow.len(), 5);
    assert_eq!(shadow.head_wait_us(10_000), 10_000);

    // Nothing left yet.
    let mut waits = Vec::new();
    shadow.observe(free(CAPACITY, OVERHEAD, 5 * cost), 10_000, |wait| {
        waits.push(wait)
    });
    assert_eq!(waits, []);
    // Two were written.
    shadow.observe(free(CAPACITY, OVERHEAD, 3 * cost), 20_000, |wait| {
        waits.push(wait)
    });
    assert_eq!(waits, [20_000, 19_000]);
    assert_eq!(shadow.head_wait_us(20_000), 18_000);
    // The queue drained.
    waits.clear();
    shadow.observe(free(CAPACITY, OVERHEAD, 0), 30_000, |wait| waits.push(wait));
    assert_eq!(waits.len(), 3);
    assert!(shadow.is_empty());
    assert_eq!(shadow.head_wait_us(40_000), 0);
}

#[test]
fn the_shadow_follows_the_transport_when_it_drops_the_oldest() {
    const CAPACITY: usize = 1000;
    const OVERHEAD: usize = 32;
    let mut shadow = QueueShadow::new(CAPACITY, OVERHEAD);
    // Seven datagrams of 132 bytes fit 1000 bytes; the eighth evicts one.
    let mut evicted = 0;
    for index in 0..10 {
        shadow.push(100, index * 1000, || evicted += 1);
    }
    assert_eq!(shadow.len(), 7);
    assert_eq!(evicted, 3);
    // The oldest survivor is the fourth datagram.
    assert_eq!(shadow.head_wait_us(10_000), 7_000);
    // A full queue reports no free space, which says nothing more.
    shadow.observe(0, 11_000, |_| panic!("nothing can be told"));
    assert_eq!(shadow.len(), 7);
}

// ---------------------------------------------------------------------------
// Reports
// ---------------------------------------------------------------------------

#[test]
fn the_percentile_is_the_element_at_the_fraction_rounded_down() {
    assert_eq!(percentile(&[], 0.95), 0);
    assert_eq!(percentile(&[7], 0.95), 7);
    let values: Vec<i64> = (1..=100).rev().collect();
    // The element at 0.95 * 99, rounded down: index 94.
    assert_eq!(percentile(&values, 0.95), 95);
    assert_eq!(percentile(&values, 0.50), 50);
    let summary = Distribution::of(&values);
    assert_eq!((summary.count, summary.min, summary.max), (100, 1, 100));
}

fn frames(times_ms: impl IntoIterator<Item = i64>) -> Vec<DecodedFrame> {
    times_ms
        .into_iter()
        .map(|ms| DecodedFrame {
            at_us: ms * 1000,
            latency_us: 40_000,
        })
        .collect()
}

#[test]
fn a_steady_stream_reports_its_rate_and_nothing_else() {
    // 60 frames a second for two seconds, measured over the second one.
    let decoded = frames((0..120).map(|index| index * 1000 / 60));
    let report = video_report(&decoded, 1_000_000, 2_000_000, 60);
    assert_eq!(report.decoded, 60);
    assert!((report.fps - 60.0).abs() < 0.01);
    assert!(report.freeze_ms <= 17, "{report:?}");
    assert_eq!((report.jank, report.bursts), (0, 0));
    assert_eq!((report.p50_ms, report.p95_ms), (40, 40));
}

#[test]
fn a_stall_and_the_clump_behind_it_are_reported() {
    // Steady until 300 ms, nothing until 700 ms, then 24 frames at once
    // and steady again.
    let mut times: Vec<i64> = (0..18).map(|index| index * 1000 / 60).collect();
    times.extend(std::iter::repeat_n(700, 24));
    times.extend((43..60).map(|index| index * 1000 / 60));
    let report = video_report(&frames(times), 0, 1_000_000, 60);
    assert!((400..=420).contains(&report.freeze_ms), "{report:?}");
    assert_eq!(report.jank, 1);
    assert_eq!(report.bursts, 1);
    // The edges of the interval count as frames: an empty interval is one
    // long freeze.
    let empty = video_report(&[], 0, 2_000_000, 60);
    assert_eq!((empty.decoded, empty.freeze_ms), (0, 2000));
}

#[test]
fn recovery_is_the_first_frame_after_the_path_returned() {
    let decoded = frames([100, 200, 2600, 2700]);
    assert_eq!(first_decoded_after(&decoded, 2_000_000), Some(2_600_000));
    assert_eq!(first_decoded_after(&decoded, 3_000_000), None);
}

#[test]
fn a_voice_report_counts_what_arrived_in_the_interval() {
    let packets: Vec<VoicePacket> = (0..100u16)
        .filter(|seq| !(40..50).contains(seq))
        .map(|seq| VoicePacket {
            at_us: i64::from(seq) * 20_000,
            latency_us: 30_000 + i64::from(seq),
            seq,
        })
        .collect();
    let report = voice_report(&packets, 0, 2_000_000);
    assert_eq!(report.received, 90);
    assert!((report.loss_percent(100) - 10.0).abs() < 1e-9);
    // Ten datagrams are missing: 220 ms between two arrivals.
    assert_eq!(report.longest_gap_ms, 220);
    assert_eq!(report.latency_us.min, 30_000);
    assert_eq!(report.loss_percent(0), 0.0);
}
