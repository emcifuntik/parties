//! No input makes anything in this crate panic: the ends of every integer,
//! with settings at their ends too.
//!
//! The scripts of `properties.rs` stay away from the ends of `i64`, so that
//! they can reason about differences of times. Here only "it returns" is
//! checked, in a debug build, where an overflow that is not handled
//! panics.

mod common;

use common::header;
use parties_media::{
    Coalescer, ConnectionStatsSample, DatagramBacklogLimits, DatagramSendBacklog, RateEstimator,
    ReorderSink, TokenBucket, VideoFrameReorderBuffer, VideoFrameReorderConfig, VideoPlayoutClock,
    VideoPlayoutConfig, VideoReceiveRouter, VideoReceiveRouterConfig, VideoReceiveSink,
    VideoSendController, VideoSendControllerConfig, ViewerVideoGate, video_backlog_threshold_bytes,
    video_backlog_threshold_bytes_loss_aware, video_backlog_threshold_bytes_rtt,
    video_seq_distance, video_seq_newer,
};
use parties_proto::ids::TrackId;
use parties_proto::media::VideoFrameHeader;

/// Clock readings: the ends of `i64`, and what the C++ gives a meaning to
/// (0 and -1).
const TIMES: [i64; 7] = [i64::MIN, i64::MIN + 1, -1, 0, 1, i64::MAX - 1, i64::MAX];

/// Sequence numbers and other 32-bit values: the ends and the half-range.
const SEQS: [u32; 5] = [0, 1, 0x7FFF_FFFF, 0x8000_0000, u32::MAX];

/// A sink that takes everything and keeps nothing.
struct Discard;

impl ReorderSink<Vec<u8>> for Discard {
    fn deliver(&mut self, _header: &VideoFrameHeader, _frame: Vec<u8>) {}

    fn lost(&mut self, _first_missing_seq: u32) {}
}

impl VideoReceiveSink<Vec<u8>> for Discard {
    fn deliver(&mut self, _track: TrackId, _header: &VideoFrameHeader, _frame: Vec<u8>) {}

    fn send_keyframe_request(&mut self, _track: TrackId) {}
}

fn frame() -> Vec<u8> {
    vec![0; 10]
}

/// Every pair of readings, as the earlier and as the later one.
fn time_pairs() -> impl Iterator<Item = (i64, i64)> {
    TIMES
        .into_iter()
        .flat_map(|a| TIMES.into_iter().map(move |b| (a, b)))
}

#[test]
fn sequence_comparison() {
    for a in SEQS {
        for b in SEQS {
            let _ = video_seq_newer(a, b);
            let _ = video_seq_distance(a, b);
        }
    }
    assert_eq!(video_seq_distance(0x8000_0000, 0), i32::MIN);
    assert_eq!(video_seq_distance(0, 0x8000_0000), i32::MIN);
}

#[test]
fn datagram_backlog() {
    let limits = [
        DatagramBacklogLimits::default(),
        DatagramBacklogLimits {
            max_queued: i32::MAX,
            max_delay_us: i64::MAX,
            holdoff_us: i64::MAX,
        },
        DatagramBacklogLimits {
            max_queued: i32::MIN,
            max_delay_us: i64::MIN,
            holdoff_us: i64::MIN,
        },
    ];
    for limits in limits {
        for (a, b) in time_pairs() {
            let mut gate = DatagramSendBacklog::new(limits);
            gate.on_queued(a);
            let _ = gate.admit(b);
            gate.on_dequeued(b, Some(a));
            let _ = gate.admit(a);
            // More departures than arrivals.
            gate.on_send_failed();
            gate.on_send_failed();
            let _ = gate.admit(b);
            let _ = gate.admit(a);
            gate.on_queued(b);
            gate.on_queued(a);
            gate.on_queued(b);
            let _ = gate.admit(a);
            let _ = gate.head_wait_us(b);
            gate.reset();
            let _ = gate.admit(b);
        }
    }
}

#[test]
fn video_backlog() {
    let rates = [
        f64::NAN,
        f64::INFINITY,
        f64::NEG_INFINITY,
        f64::MAX,
        f64::MIN,
        0.0,
        -0.0,
    ];
    for rate in rates {
        for rtt in SEQS {
            for headroom in TIMES {
                let _ = video_backlog_threshold_bytes(rate);
                let _ = video_backlog_threshold_bytes_rtt(rate, rtt, headroom);
                let _ = video_backlog_threshold_bytes_loss_aware(rate, rtt, headroom, rtt, rtt);
            }
        }
    }
    // What the C++ leaves undefined: a product beyond `i64` is the largest
    // budget, and a rate that is not a number the smallest.
    assert_eq!(
        video_backlog_threshold_bytes(f64::INFINITY),
        2 * 1024 * 1024
    );
    assert_eq!(video_backlog_threshold_bytes(f64::MAX), 2 * 1024 * 1024);
    assert_eq!(video_backlog_threshold_bytes(f64::NAN), 64 * 1024);
    assert_eq!(
        video_backlog_threshold_bytes_rtt(f64::NAN, 0, i64::MAX),
        2 * 1024 * 1024
    );

    for (a, b) in time_pairs() {
        let mut viewer = ViewerVideoGate::new();
        let _ = viewer.admit(a, b, false);
        let _ = viewer.allow_keyframe_request(a);
        let _ = viewer.allow_keyframe_request(b);
        let _ = viewer.admit(b, a, true);
        viewer.require_keyframe();
        let _ = viewer.allow_keyframe_request(a);

        for (rate, burst) in [(f64::MAX, f64::MAX), (f64::NAN, f64::NAN), (-1.0, -1.0)] {
            let mut bucket = TokenBucket::new(rate, burst);
            let _ = bucket.try_take(a);
            let _ = bucket.try_take_cost(b, f64::NAN);
            let _ = bucket.try_take_cost(a, f64::INFINITY);
        }
        for window in [0.0, f64::NAN, f64::INFINITY, -1.0] {
            let mut estimator = RateEstimator::new(window);
            estimator.add(a, usize::MAX);
            estimator.add(b, usize::MAX);
            estimator.add(a, 0);
            let _ = estimator.bytes_per_second(0.0);
        }
        for interval in [i64::MIN, 0, i64::MAX] {
            let mut coalescer = Coalescer::new(interval);
            let _ = coalescer.allow(a);
            let _ = coalescer.allow(b);
        }
    }
}

#[test]
fn video_frame_reorder() {
    let configs = [
        VideoFrameReorderConfig::default(),
        VideoFrameReorderConfig {
            min_hold_ms: u32::MAX,
            max_hold_ms: u32::MAX,
            rtt_hold_factor: u32::MAX,
            hold_extra_ms: u32::MAX,
            max_held_frames: usize::MAX,
            max_bytes: usize::MAX,
        },
        VideoFrameReorderConfig {
            min_hold_ms: 0,
            max_hold_ms: 0,
            rtt_hold_factor: 0,
            hold_extra_ms: 0,
            max_held_frames: 0,
            max_bytes: 0,
        },
    ];
    for cfg in configs {
        for (a, b) in time_pairs() {
            let mut buffer = VideoFrameReorderBuffer::new(cfg);
            buffer.set_rtt(u32::MAX);
            for seq in SEQS {
                buffer.on_frame_started(&header(seq, true), a);
                buffer.on_frame(&header(seq, false), frame(), a, &mut Discard);
                buffer.poll(b, &mut Discard);
                buffer.on_frame_aborted(seq.wrapping_add(1), b, &mut Discard);
                buffer.on_frame(&header(seq, true), frame(), b, &mut Discard);
                buffer.on_frame(
                    &header(seq.wrapping_add(2), false),
                    frame(),
                    a,
                    &mut Discard,
                );
                buffer.on_frame_aborted(seq.wrapping_add(3), a, &mut Discard);
                buffer.poll(a, &mut Discard);
                let _ = buffer.should_request_keyframe(b);
                let _ = buffer.hold_us();
            }
            buffer.reset();
        }
    }
}

#[test]
fn video_playout() {
    let configs = [
        VideoPlayoutConfig::default(),
        VideoPlayoutConfig {
            max_delay_ms: u32::MAX,
            window_ms: u32::MAX,
            percentile: f64::INFINITY,
            decay_ms_per_s: u32::MAX,
        },
        VideoPlayoutConfig {
            max_delay_ms: 0,
            window_ms: 0,
            percentile: f64::NAN,
            decay_ms_per_s: 0,
        },
        VideoPlayoutConfig {
            percentile: -1.0,
            ..VideoPlayoutConfig::default()
        },
    ];
    for cfg in configs {
        for (a, b) in time_pairs() {
            let mut clock = VideoPlayoutClock::new(cfg);
            for capture in SEQS {
                let _ = clock.playout_time(Some(capture), a);
                let _ = clock.playout_time(Some(capture), b);
                let _ = clock.playout_time(None, a);
            }
        }
    }
}

#[test]
fn video_receive_router() {
    for playout in [false, true] {
        for (a, b) in time_pairs() {
            let mut router = VideoReceiveRouter::new(VideoReceiveRouterConfig {
                base_backoff_ms: u32::MAX,
                max_backoff_ms: u32::MAX,
                playout,
                ..VideoReceiveRouterConfig::default()
            });
            let track = TrackId(u32::MAX);
            router.set_rtt(u32::MAX);
            router.open(track, Some(a));
            for seq in SEQS {
                router.on_frame_started(track, &header(seq, true), b);
                router.on_frame(track, &header(seq, true), frame(), a, &mut Discard);
                router.on_frame_aborted(track, Some(seq.wrapping_add(1)), b, &mut Discard);
                router.on_frame_aborted(track, None, a, &mut Discard);
                router.request_keyframe(track, b, &mut Discard);
                router.request_keyframe(TrackId::NONE, a, &mut Discard);
                router.tick(a, |_| true, &mut Discard);
                let _ = router.poll_playout(b, &mut Discard);
                let _ = router.stats(track);
            }
            router.close(track);
        }
    }
}

#[test]
fn video_send_controller() {
    let configs = [
        VideoSendControllerConfig::default(),
        VideoSendControllerConfig {
            target_bitrate_bps: u32::MAX,
            min_bitrate_bps: u32::MAX,
            queue_budget_ms: u32::MAX,
            congestion_queue_ms: u32::MAX,
            admission_drop_ratio: f64::NAN,
            window_ms: u32::MAX,
            congested_windows: u32::MAX,
            clean_windows: u32::MAX,
            decrease_factor: f64::NAN,
            goodput_factor: f64::INFINITY,
            increase_factor: f64::NEG_INFINITY,
            default_rtt_us: u32::MAX,
            min_reconfigure_ms: u32::MAX,
            min_reconfigure_delta: f64::NAN,
        },
        VideoSendControllerConfig {
            target_bitrate_bps: 0,
            min_bitrate_bps: 0,
            queue_budget_ms: 0,
            congestion_queue_ms: 0,
            admission_drop_ratio: 0.0,
            window_ms: 0,
            congested_windows: 0,
            clean_windows: 0,
            decrease_factor: 0.0,
            goodput_factor: 0.0,
            increase_factor: 0.0,
            default_rtt_us: 0,
            min_reconfigure_ms: 0,
            min_reconfigure_delta: 0.0,
        },
    ];
    for cfg in configs {
        for (a, b) in time_pairs() {
            let mut controller = VideoSendController::new(cfg);
            controller.on_enqueued(usize::MAX);
            controller.on_enqueued(usize::MAX);
            let _ = controller.admit_frame();
            controller.tick(a);
            controller.on_connection_stats(
                a,
                &ConnectionStatsSample {
                    rtt_us: u32::MAX,
                    suspected_lost_packets: u64::MAX,
                    spurious_lost_packets: 0,
                    sent_packets: u64::MAX,
                },
            );
            controller.on_connection_stats(
                b,
                &ConnectionStatsSample {
                    rtt_us: 1,
                    suspected_lost_packets: 0,
                    spurious_lost_packets: u64::MAX,
                    sent_packets: 0,
                },
            );
            controller.tick(b);
            controller.on_send_failed();
            controller.on_encoder_drop();
            controller.on_completed(usize::MAX);
            controller.tick(a);
            controller.set_target_bitrate(u32::MAX);
            controller.set_target_bitrate(1);
            controller.tick(b);
            let _ = controller.take_bitrate_update();
            let _ = controller.take_keyframe_request();
            let _ = controller.stats();
            controller.reset();
        }
    }
    for outstanding in TIMES {
        for bitrate in SEQS {
            for rtt in SEQS {
                let _ = VideoSendController::queue_delay_ms(outstanding, bitrate, rtt);
                for loss in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY, 0.0, 1.0] {
                    let _ = VideoSendController::in_flight_time_us(rtt, loss);
                }
            }
        }
    }
    // What the C++ leaves undefined: an in-flight time beyond `u32`
    // saturates, and a loss ratio that is not a number gives none.
    assert_eq!(
        VideoSendController::in_flight_time_us(u32::MAX, 1.0),
        u32::MAX
    );
    assert_eq!(VideoSendController::in_flight_time_us(50_000, f64::NAN), 0);
}
