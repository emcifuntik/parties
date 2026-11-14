//! Property tests: what holds for every input, on top of the cases ported
//! from the C++ tests.
//!
//! - Sequence comparison is wrap-safe.
//! - The reorder buffer never grows beyond its bounds and never delivers
//!   out of order.
//! - The send controller's bitrate stays within its limits for any feedback
//!   sequence.
//! - The backlog gates never admit above their caps.
//! - The receive router paces keyframe requests and bounds its playout
//!   queue.
//!
//! Every script takes arbitrary clock readings, 0 and negative ones
//! included, so the tests also hold the crate to "no input panics".

mod common;

use std::collections::{BTreeMap, BTreeSet};

use common::{config, header};
use parties_media::{
    Coalescer, ConnectionStatsSample, DatagramBacklogLimits, DatagramSendBacklog,
    MAX_PENDING_FRAMES, RateEstimator, ReorderSink, TokenBucket, VIDEO_BACKLOG_MAX_THRESHOLD_BYTES,
    VIDEO_BACKLOG_MIN_THRESHOLD_BYTES, VideoFrameReorderBuffer, VideoFrameReorderConfig,
    VideoPlayoutClock, VideoPlayoutConfig, VideoReceiveRouter, VideoReceiveRouterConfig,
    VideoReceiveSink, VideoSendController, VideoSendControllerConfig, ViewerGateDecision,
    ViewerVideoGate, video_backlog_threshold_bytes, video_backlog_threshold_bytes_loss_aware,
    video_backlog_threshold_bytes_rtt, video_seq_distance, video_seq_newer,
};
use parties_proto::ids::TrackId;
use parties_proto::media::VideoFrameHeader;
use proptest::collection::vec;
use proptest::prelude::*;

const REGRESSIONS: &str = "tests/regressions/properties.txt";

// ---------------------------------------------------------------------------
// Strategies shared by the sections
// ---------------------------------------------------------------------------

/// A sequence number, with the neighbourhood of the wrap drawn often.
fn seq() -> impl Strategy<Value = u32> {
    prop_oneof![
        any::<u32>(),
        (0_u32..64).prop_map(|below| u32::MAX - below),
        0_u32..64,
    ]
}

/// A clock reading to start a script at: anywhere a script can run from
/// without reaching the ends of `i64`, with 0 and its neighbourhood drawn
/// often. What happens at the ends is in `extreme_inputs_do_not_panic`.
fn start_time() -> impl Strategy<Value = i64> {
    prop_oneof![
        4 => 1_i64..1_000_000_000_000,
        1 => Just(0_i64),
        1 => -1_000_000_i64..1_000_000,
        1 => (i64::MIN / 2)..(i64::MAX / 2),
    ]
}

/// A step of the clock between two operations: mostly a few milliseconds,
/// sometimes long, sometimes none.
fn time_step() -> impl Strategy<Value = i64> {
    prop_oneof![
        2 => Just(0_i64),
        6 => 0_i64..40_000,
        2 => 0_i64..3_000_000,
    ]
}

/// Any double: finite, infinite, or not a number.
fn any_f64() -> impl Strategy<Value = f64> {
    prop_oneof![
        4 => -1.0e12_f64..1.0e12,
        1 => any::<f64>(),
        1 => Just(f64::NAN),
        1 => Just(f64::INFINITY),
        1 => Just(f64::NEG_INFINITY),
    ]
}

// ---------------------------------------------------------------------------
// Wrap-safe sequence comparison
// ---------------------------------------------------------------------------

proptest! {
    #![proptest_config(config(1024, REGRESSIONS))]

    /// A number is newer than another when it is 1 to 2^31 - 1 steps ahead
    /// of it, wherever the wrap lies.
    #[test]
    fn seq_newer_is_the_forward_half_range(base in seq(), ahead in 1_u32..=0x7FFF_FFFF) {
        let newer = base.wrapping_add(ahead);
        prop_assert!(video_seq_newer(newer, base));
        prop_assert!(!video_seq_newer(base, newer));
        prop_assert_eq!(i64::from(video_seq_distance(newer, base)), i64::from(ahead));
        prop_assert_eq!(i64::from(video_seq_distance(base, newer)), -i64::from(ahead));
    }

    /// Nothing is newer than itself, and of two different numbers exactly
    /// one is the newer, unless they are exactly 2^31 apart: then neither
    /// is.
    #[test]
    fn seq_newer_is_antisymmetric(a in seq(), b in seq()) {
        prop_assert!(!video_seq_newer(a, a));
        prop_assert_eq!(video_seq_distance(a, a), 0);
        let opposite = a.wrapping_sub(b) == 0x8000_0000;
        if a == b || opposite {
            prop_assert!(!video_seq_newer(a, b) && !video_seq_newer(b, a));
        } else {
            prop_assert!(video_seq_newer(a, b) != video_seq_newer(b, a));
        }
        prop_assert_eq!(video_seq_newer(a, b), video_seq_distance(a, b) > 0);
    }

    /// The distance says how to get from one number to the other, and
    /// moving both numbers by the same amount, across the wrap or not,
    /// changes nothing.
    #[test]
    fn seq_distance_is_a_difference(a in seq(), b in seq(), shift in any::<u32>()) {
        let distance = video_seq_distance(a, b);
        prop_assert_eq!(b.wrapping_add_signed(distance), a);
        prop_assert_eq!(
            video_seq_distance(a.wrapping_add(shift), b.wrapping_add(shift)),
            distance
        );
        prop_assert_eq!(
            video_seq_newer(a.wrapping_add(shift), b.wrapping_add(shift)),
            video_seq_newer(a, b)
        );
    }

    /// Within any run of fewer than 2^31 consecutive numbers, "newer"
    /// orders them as they were counted.
    #[test]
    fn seq_newer_orders_a_window(base in seq(), i in 0_u32..100_000, j in 0_u32..100_000) {
        let (a, b) = (base.wrapping_add(i), base.wrapping_add(j));
        prop_assert_eq!(video_seq_newer(a, b), i > j);
    }
}

// ---------------------------------------------------------------------------
// The reorder buffer
// ---------------------------------------------------------------------------

/// A frame that knows which one it is.
#[derive(Debug)]
struct TestFrame {
    /// Unique among the frames of a script.
    id: u32,
    seq: u32,
    bytes: Vec<u8>,
}

impl AsRef<[u8]> for TestFrame {
    fn as_ref(&self) -> &[u8] {
        &self.bytes
    }
}

#[derive(Clone, Debug)]
enum ReorderOp {
    /// A frame near the cursor of the script, which then moves on by one.
    Frame {
        ahead: i32,
        keyframe: bool,
        len: usize,
    },
    /// A frame anywhere in the sequence space.
    FarFrame {
        seq: u32,
        keyframe: bool,
        len: usize,
    },
    Started {
        ahead: i32,
        keyframe: bool,
    },
    Aborted {
        ahead: i32,
    },
    Poll,
    SetRtt(u32),
    Reset,
}

fn reorder_op() -> impl Strategy<Value = ReorderOp> {
    let near = -4_i32..=12;
    prop_oneof![
        12 => (near.clone(), prop::bool::weighted(0.15), 0_usize..400)
            .prop_map(|(ahead, keyframe, len)| ReorderOp::Frame { ahead, keyframe, len }),
        1 => (seq(), any::<bool>(), 0_usize..400)
            .prop_map(|(seq, keyframe, len)| ReorderOp::FarFrame { seq, keyframe, len }),
        2 => (near.clone(), prop::bool::weighted(0.6))
            .prop_map(|(ahead, keyframe)| ReorderOp::Started { ahead, keyframe }),
        2 => near.prop_map(|ahead| ReorderOp::Aborted { ahead }),
        4 => Just(ReorderOp::Poll),
        1 => prop_oneof![Just(0_u32), 0_u32..600_000, any::<u32>()].prop_map(ReorderOp::SetRtt),
        1 => Just(ReorderOp::Reset),
    ]
}

fn reorder_config() -> impl Strategy<Value = VideoFrameReorderConfig> {
    (
        0_u32..400,
        0_u32..2_000,
        0_u32..5,
        0_u32..200,
        0_usize..10,
        0_usize..2_000,
    )
        .prop_map(
            |(
                min_hold_ms,
                max_hold_ms,
                rtt_hold_factor,
                hold_extra_ms,
                max_held_frames,
                max_bytes,
            )| {
                VideoFrameReorderConfig {
                    min_hold_ms,
                    max_hold_ms,
                    rtt_hold_factor,
                    hold_extra_ms,
                    max_held_frames,
                    max_bytes,
                }
            },
        )
}

/// What a reorder buffer did during a script, checked as it happens.
#[derive(Default)]
struct ReorderWitness {
    /// The last frame delivered since the last reset.
    last: Option<u32>,
    /// A loss was reported since the last delivery.
    loss_open: bool,
    delivered_ids: BTreeSet<u32>,
    delivered: Vec<u32>,
    lost: Vec<u32>,
    /// The first rule broken, if any.
    broken: Option<String>,
}

impl ReorderWitness {
    fn fail(&mut self, what: String) {
        self.broken.get_or_insert(what);
    }

    fn reset(&mut self) {
        self.last = None;
        self.loss_open = false;
    }
}

impl ReorderSink<TestFrame> for ReorderWitness {
    fn deliver(&mut self, header: &VideoFrameHeader, frame: TestFrame) {
        let seq = header.frame_seq;
        if frame.seq != seq {
            self.fail(format!(
                "frame {} delivered with the header of {seq}",
                frame.seq
            ));
        }
        if !self.delivered_ids.insert(frame.id) {
            self.fail(format!("frame {seq} delivered twice"));
        }
        match self.last {
            // Decoding starts at a keyframe.
            None if !header.is_keyframe() => {
                self.fail(format!("delta {seq} delivered before any keyframe"));
            }
            None => {}
            Some(last) => {
                if !video_seq_newer(seq, last) {
                    self.fail(format!("{seq} delivered after {last}: not newer"));
                }
                // A delta needs the frame right before it.
                if !header.is_keyframe() && seq != last.wrapping_add(1) {
                    self.fail(format!("delta {seq} delivered after {last}: over a gap"));
                }
            }
        }
        self.last = Some(seq);
        self.loss_open = false;
        self.delivered.push(seq);
    }

    fn lost(&mut self, first_missing_seq: u32) {
        match self.last {
            None => self.fail(format!(
                "loss of {first_missing_seq} reported without a baseline"
            )),
            Some(last) if first_missing_seq != last.wrapping_add(1) => {
                self.fail(format!("loss of {first_missing_seq} reported after {last}"))
            }
            Some(_) => {}
        }
        if self.loss_open {
            self.fail(format!("loss of {first_missing_seq} reported twice"));
        }
        self.loss_open = true;
        self.lost.push(first_missing_seq);
    }
}

proptest! {
    #![proptest_config(config(512, REGRESSIONS))]

    /// Whatever arrives, in whatever order and at whatever times:
    ///
    /// - the buffer holds at most `max_held_frames` frames and `max_bytes`
    ///   bytes after every call;
    /// - what it delivers starts at a keyframe, every frame is newer than
    ///   the one before, and a delta follows its predecessor directly;
    /// - no frame is delivered twice;
    /// - a broken chain is reported once, at the frame after the last one
    ///   delivered.
    #[test]
    fn reorder_is_bounded_and_in_order(
        cfg in reorder_config(),
        start_seq in seq(),
        start in start_time(),
        ops in vec((reorder_op(), time_step()), 0..120),
    ) {
        let mut buffer = VideoFrameReorderBuffer::new(cfg);
        let mut witness = ReorderWitness::default();
        let max_frames = cfg.max_held_frames.max(1);
        let mut cursor = start_seq;
        let mut now = start;
        let mut next_id = 0_u32;
        let mut feed = |buffer: &mut VideoFrameReorderBuffer<TestFrame>,
                        witness: &mut ReorderWitness,
                        seq: u32,
                        keyframe: bool,
                        len: usize,
                        now: i64| {
            let frame = TestFrame { id: next_id, seq, bytes: vec![0; len] };
            next_id += 1;
            buffer.on_frame(&header(seq, keyframe), frame, now, witness);
        };
        for (op, step) in ops {
            now = now.saturating_add(step);
            match op {
                ReorderOp::Frame { ahead, keyframe, len } => {
                    let seq = cursor.wrapping_add_signed(ahead);
                    cursor = cursor.wrapping_add(1);
                    feed(&mut buffer, &mut witness, seq, keyframe, len, now);
                }
                ReorderOp::FarFrame { seq, keyframe, len } => {
                    feed(&mut buffer, &mut witness, seq, keyframe, len, now);
                }
                ReorderOp::Started { ahead, keyframe } => {
                    buffer.on_frame_started(&header(cursor.wrapping_add_signed(ahead), keyframe), now);
                }
                ReorderOp::Aborted { ahead } => {
                    buffer.on_frame_aborted(cursor.wrapping_add_signed(ahead), now, &mut witness);
                }
                ReorderOp::Poll => buffer.poll(now, &mut witness),
                ReorderOp::SetRtt(rtt_us) => buffer.set_rtt(rtt_us),
                ReorderOp::Reset => {
                    buffer.reset();
                    witness.reset();
                }
            }
            prop_assert_eq!(witness.broken.as_ref(), None);
            prop_assert!(buffer.held_frames() <= max_frames, "{} frames held", buffer.held_frames());
            prop_assert!(buffer.held_bytes() <= cfg.max_bytes, "{} bytes held", buffer.held_bytes());
            prop_assert_eq!(buffer.has_baseline(), witness.last.is_some());
            if let Some(last) = witness.last {
                prop_assert_eq!(buffer.last_delivered(), last);
            }
            prop_assert!(buffer.has_baseline() || buffer.needs_keyframe());
            prop_assert_eq!(
                buffer.should_request_keyframe(now),
                buffer.needs_keyframe() && !buffer.keyframe_in_flight(now)
            );
            if buffer.held_frames() == 0 {
                prop_assert_eq!(buffer.held_bytes(), 0);
            }
        }
    }

    /// A keyframe and the deltas that follow it, complete but in any order,
    /// come out complete and in order, with no loss reported: the buffer
    /// only reorders. The run may cross the wrap of the counter.
    #[test]
    fn reorder_restores_any_arrival_order(
        start_seq in seq(),
        start in start_time(),
        arrival in (1_usize..=60).prop_flat_map(|count| Just((0..count).collect::<Vec<_>>()).prop_shuffle()),
    ) {
        let mut buffer = VideoFrameReorderBuffer::new(VideoFrameReorderConfig::default());
        let mut witness = ReorderWitness::default();
        for (id, &position) in (0_u32..).zip(&arrival) {
            // Every position is below 60.
            let seq = start_seq.wrapping_add(position as u32);
            let frame = TestFrame { id, seq, bytes: vec![0; 50] };
            buffer.on_frame(&header(seq, position == 0), frame, start, &mut witness);
        }
        prop_assert_eq!(witness.broken.as_ref(), None);
        let expected: Vec<u32> = (0..arrival.len() as u32).map(|i| start_seq.wrapping_add(i)).collect();
        prop_assert_eq!(&witness.delivered, &expected);
        prop_assert!(witness.lost.is_empty());
        prop_assert_eq!(buffer.held_frames(), 0);
        prop_assert_eq!(buffer.held_bytes(), 0);
        prop_assert!(!buffer.needs_keyframe());
    }
}

// ---------------------------------------------------------------------------
// The send controller
// ---------------------------------------------------------------------------

#[derive(Clone, Debug)]
enum SendOp {
    Enqueued(usize),
    Completed(usize),
    SendFailed,
    EncoderDrop,
    Admit,
    Stats {
        rtt_us: u32,
        suspected: u64,
        spurious: u64,
        sent: u64,
    },
    Tick,
    SetTarget(u32),
    Reset,
    ClearOutstanding,
    TakeUpdate,
    TakeKeyframeRequest,
}

fn send_op() -> impl Strategy<Value = SendOp> {
    let bytes = prop_oneof![0_usize..200_000, 0_usize..5_000_000, any::<usize>()];
    let counter = prop_oneof![0_u64..5_000, any::<u64>()];
    prop_oneof![
        6 => bytes.clone().prop_map(SendOp::Enqueued),
        5 => bytes.prop_map(SendOp::Completed),
        1 => Just(SendOp::SendFailed),
        1 => Just(SendOp::EncoderDrop),
        6 => Just(SendOp::Admit),
        3 => (
            prop_oneof![Just(0_u32), 1_u32..2_000_000, any::<u32>()],
            counter.clone(),
            counter.clone(),
            counter,
        )
            .prop_map(|(rtt_us, suspected, spurious, sent)| SendOp::Stats {
                rtt_us,
                suspected,
                spurious,
                sent,
            }),
        12 => Just(SendOp::Tick),
        1 => prop_oneof![Just(0_u32), 1_u32..30_000_000, any::<u32>()].prop_map(SendOp::SetTarget),
        1 => Just(SendOp::Reset),
        1 => Just(SendOp::ClearOutstanding),
        2 => Just(SendOp::TakeUpdate),
        1 => Just(SendOp::TakeKeyframeRequest),
    ]
}

/// A configuration that makes sense, or one that does not: the limits hold
/// for both.
fn send_config() -> impl Strategy<Value = VideoSendControllerConfig> {
    let bitrate = prop_oneof![3 => 1_u32..30_000_000, 1 => any::<u32>()];
    let factor = prop_oneof![4 => 0.0_f64..2.0, 1 => any_f64()];
    (
        (bitrate.clone(), bitrate, 0_u32..1_000, 0_u32..1_000),
        (
            factor.clone(),
            factor.clone(),
            factor.clone(),
            factor.clone(),
            factor,
        ),
        (
            0_u32..1_500,
            0_u32..4,
            0_u32..4,
            0_u32..3_000_000,
            0_u32..2_000,
        ),
    )
        .prop_map(|(rates, factors, windows)| VideoSendControllerConfig {
            target_bitrate_bps: rates.0,
            min_bitrate_bps: rates.1,
            queue_budget_ms: rates.2,
            congestion_queue_ms: rates.3,
            admission_drop_ratio: factors.0,
            decrease_factor: factors.1,
            goodput_factor: factors.2,
            increase_factor: factors.3,
            min_reconfigure_delta: factors.4,
            window_ms: windows.0,
            congested_windows: windows.1,
            clean_windows: windows.2,
            default_rtt_us: windows.3,
            min_reconfigure_ms: windows.4,
        })
}

/// What the limits of a controller are, tracked beside it.
struct SendLimits {
    min_bitrate: u32,
    /// The ceiling now.
    target: u32,
    /// The lowest the bitrate may be: the floor, which follows every target
    /// below it since the last reset.
    low: u32,
    /// The highest ceiling since the last reset.
    high: u32,
    outstanding: u128,
}

impl SendLimits {
    fn new(cfg: &VideoSendControllerConfig) -> Self {
        let target = cfg.target_bitrate_bps.max(1);
        Self {
            min_bitrate: cfg.min_bitrate_bps,
            target,
            low: cfg.min_bitrate_bps.min(target),
            high: target,
            outstanding: 0,
        }
    }

    fn restart(&mut self) {
        self.low = self.min_bitrate.min(self.target);
        self.high = self.target;
    }
}

proptest! {
    #![proptest_config(config(512, REGRESSIONS))]

    /// For any configuration and any sequence of feedback:
    ///
    /// - the adapted bitrate never exceeds the user's target and never goes
    ///   below the floor (the configured minimum, or a target below it);
    /// - only a tick, a new target or a reset changes it;
    /// - every update handed to the encoder was a bitrate within the limits
    ///   of the share;
    /// - the outstanding bytes are what was enqueued minus what completed,
    ///   never negative, and survive a reset.
    #[test]
    fn send_controller_bitrate_stays_within_its_limits(
        cfg in send_config(),
        start in start_time(),
        ops in vec((send_op(), time_step()), 0..200),
    ) {
        let mut controller = VideoSendController::new(cfg);
        let mut limits = SendLimits::new(&cfg);
        let mut now = start;
        prop_assert_eq!(controller.bitrate_bps(), limits.target);
        for (op, step) in ops {
            now = now.saturating_add(step);
            let before = controller.bitrate_bps();
            let mut may_change = false;
            match op {
                SendOp::Enqueued(bytes) => {
                    controller.on_enqueued(bytes);
                    limits.outstanding = (limits.outstanding + bytes as u128).min(i64::MAX as u128);
                }
                SendOp::Completed(bytes) => {
                    controller.on_completed(bytes);
                    limits.outstanding = limits.outstanding.saturating_sub(bytes as u128);
                }
                SendOp::SendFailed => controller.on_send_failed(),
                SendOp::EncoderDrop => controller.on_encoder_drop(),
                SendOp::Admit => {
                    let _ = controller.admit_frame();
                }
                SendOp::Stats { rtt_us, suspected, spurious, sent } => {
                    controller.on_connection_stats(now, &ConnectionStatsSample {
                        rtt_us,
                        suspected_lost_packets: suspected,
                        spurious_lost_packets: spurious,
                        sent_packets: sent,
                    });
                }
                SendOp::Tick => {
                    controller.tick(now);
                    may_change = true;
                }
                SendOp::SetTarget(bps) => {
                    controller.set_target_bitrate(bps);
                    if bps != 0 {
                        limits.target = bps;
                        limits.low = limits.low.min(bps);
                        limits.high = limits.high.max(bps);
                    }
                    may_change = true;
                }
                SendOp::Reset => {
                    controller.reset();
                    limits.restart();
                    may_change = true;
                }
                SendOp::ClearOutstanding => {
                    controller.clear_outstanding();
                    limits.outstanding = 0;
                }
                SendOp::TakeUpdate => {
                    if let Some(update) = controller.take_bitrate_update() {
                        prop_assert!(
                            (limits.low..=limits.high).contains(&update),
                            "update {update} outside {}..={}", limits.low, limits.high
                        );
                    }
                    prop_assert_eq!(controller.take_bitrate_update(), None);
                }
                SendOp::TakeKeyframeRequest => {
                    let _ = controller.take_keyframe_request();
                    prop_assert!(!controller.take_keyframe_request());
                }
            }
            let bitrate = controller.bitrate_bps();
            prop_assert!(bitrate <= limits.target, "{bitrate} above the target {}", limits.target);
            prop_assert!(bitrate >= limits.low, "{bitrate} below the floor {}", limits.low);
            if !may_change {
                prop_assert_eq!(bitrate, before);
            }
            prop_assert_eq!(u128::try_from(controller.outstanding_bytes()), Ok(limits.outstanding));
            let stats = controller.stats();
            prop_assert_eq!(stats.bitrate_bps, bitrate);
            // The counters of the script are arbitrary, so "lost" can exceed
            // "sent"; the ratio is a number all the same.
            prop_assert!(stats.loss_ratio >= 0.0 && stats.loss_ratio.is_finite());
        }
    }

    /// With a target that never changes, the bitrate stays between the
    /// floor and the target: the plain statement of the limits.
    #[test]
    fn send_controller_stays_between_floor_and_target(
        target in 1_u32..30_000_000,
        min_bitrate in 0_u32..30_000_000,
        start in start_time(),
        ops in vec((send_op(), time_step()), 0..200),
    ) {
        let cfg = VideoSendControllerConfig {
            target_bitrate_bps: target,
            min_bitrate_bps: min_bitrate,
            ..VideoSendControllerConfig::default()
        };
        let floor = min_bitrate.min(target);
        let mut controller = VideoSendController::new(cfg);
        let mut now = start;
        for (op, step) in ops {
            now = now.saturating_add(step);
            match op {
                SendOp::Enqueued(bytes) => controller.on_enqueued(bytes),
                SendOp::Completed(bytes) => controller.on_completed(bytes),
                SendOp::SendFailed => controller.on_send_failed(),
                SendOp::EncoderDrop => controller.on_encoder_drop(),
                SendOp::Admit => {
                    let _ = controller.admit_frame();
                }
                SendOp::Stats { rtt_us, suspected, spurious, sent } => {
                    controller.on_connection_stats(now, &ConnectionStatsSample {
                        rtt_us,
                        suspected_lost_packets: suspected,
                        spurious_lost_packets: spurious,
                        sent_packets: sent,
                    });
                }
                SendOp::Reset => controller.reset(),
                SendOp::ClearOutstanding => controller.clear_outstanding(),
                SendOp::TakeUpdate => {
                    if let Some(update) = controller.take_bitrate_update() {
                        prop_assert!((floor..=target).contains(&update));
                    }
                }
                SendOp::TakeKeyframeRequest => {
                    let _ = controller.take_keyframe_request();
                }
                // The target stays as configured in this test.
                SendOp::Tick | SendOp::SetTarget(_) => controller.tick(now),
            }
            prop_assert!((floor..=target).contains(&controller.bitrate_bps()));
        }
    }

    /// Admission is a threshold on the outstanding bytes: once a frame is
    /// skipped, enqueueing more never gets one admitted, and once a frame
    /// is admitted, completions never get one skipped.
    #[test]
    fn send_controller_admission_is_monotonic(
        cfg in send_config(),
        outstanding in 0_usize..10_000_000,
        more in 0_usize..10_000_000,
    ) {
        let mut controller = VideoSendController::new(cfg);
        controller.on_enqueued(outstanding);
        let admitted = controller.admit_frame();
        if admitted {
            controller.on_completed(more);
            prop_assert!(controller.admit_frame());
        } else {
            controller.on_enqueued(more);
            prop_assert!(!controller.admit_frame());
        }
        // An empty queue always admits.
        controller.clear_outstanding();
        prop_assert!(controller.admit_frame());
    }

    /// The helpers of the controller take anything.
    #[test]
    fn send_controller_helpers_are_total(
        outstanding in any::<i64>(),
        bitrate in any::<u32>(),
        rtt_us in any::<u32>(),
        loss in any_f64(),
    ) {
        let delay = VideoSendController::queue_delay_ms(outstanding, bitrate, rtt_us);
        if outstanding <= 0 || bitrate == 0 {
            prop_assert_eq!(delay, 0);
        }
        // More outstanding bytes are never less queueing.
        prop_assert!(
            VideoSendController::queue_delay_ms(outstanding.saturating_add(1_000), bitrate, rtt_us)
                >= delay
        );
        let in_flight = VideoSendController::in_flight_time_us(rtt_us, loss);
        if !loss.is_nan() {
            // One round trip at least, two and a half at most.
            prop_assert!(in_flight >= rtt_us);
            prop_assert!(f64::from(in_flight) <= f64::from(rtt_us) * 2.5);
        }
    }
}

// ---------------------------------------------------------------------------
// The backlog gates
// ---------------------------------------------------------------------------

#[derive(Clone, Debug)]
enum DatagramOp {
    /// A media datagram: queued only when admitted.
    Media,
    /// A datagram that is not media: queued without asking.
    Control,
    SendFailed,
    Dequeued(Option<i64>),
    Reset,
}

fn datagram_op() -> impl Strategy<Value = DatagramOp> {
    prop_oneof![
        10 => Just(DatagramOp::Media),
        1 => Just(DatagramOp::Control),
        1 => Just(DatagramOp::SendFailed),
        8 => prop_oneof![
            Just(None),
            (0_i64..600_000).prop_map(Some),
            any::<i64>().prop_map(Some),
        ]
        .prop_map(DatagramOp::Dequeued),
        1 => Just(DatagramOp::Reset),
    ]
}

fn datagram_limits() -> impl Strategy<Value = DatagramBacklogLimits> {
    (
        prop_oneof![4 => 0_i32..40, 1 => any::<i32>()],
        prop_oneof![4 => 0_i64..500_000, 1 => any::<i64>()],
        prop_oneof![4 => 0_i64..300_000, 1 => any::<i64>()],
    )
        .prop_map(
            |(max_queued, max_delay_us, holdoff_us)| DatagramBacklogLimits {
                max_queued,
                max_delay_us,
                holdoff_us,
            },
        )
}

proptest! {
    #![proptest_config(config(512, REGRESSIONS))]

    /// The datagram gate never admits a media datagram into a queue that is
    /// at its cap or whose head has waited too long, it counts every
    /// refusal, and after a refusal that found the queue drained it stays
    /// shut until the holdoff it started has passed.
    #[test]
    fn datagram_gate_never_admits_above_its_cap(
        limits in datagram_limits(),
        start in start_time(),
        ops in vec((datagram_op(), time_step()), 0..200),
    ) {
        let mut gate = DatagramSendBacklog::new(limits);
        let mut now = start;
        let mut refused = 0_u64;
        // No admission before then: the holdoff the test saw start.
        let mut shut_until: Option<i64> = None;
        for (op, step) in ops {
            now = now.saturating_add(step);
            match op {
                DatagramOp::Media => {
                    let queued = gate.queued();
                    let head_wait = gate.head_wait_us(now);
                    if gate.admit(now) {
                        prop_assert!(
                            queued <= 0 || (queued < limits.max_queued && head_wait < limits.max_delay_us),
                            "admitted with {queued} queued and a head wait of {head_wait}"
                        );
                        if let Some(until) = shut_until {
                            prop_assert!(now >= until, "admitted at {now}, in a holdoff until {until}");
                        }
                        gate.on_queued(now);
                    } else {
                        refused += 1;
                        // A refusal on an empty queue is a holdoff: one
                        // that runs already, or one that starts now.
                        if queued <= 0 {
                            prop_assert!(limits.holdoff_us > 0);
                            shut_until.get_or_insert(now.saturating_add(limits.holdoff_us));
                        }
                    }
                }
                DatagramOp::Control => gate.on_queued(now),
                DatagramOp::SendFailed => gate.on_send_failed(),
                DatagramOp::Dequeued(waited) => gate.on_dequeued(now, waited),
                DatagramOp::Reset => {
                    gate.reset();
                    shut_until = None;
                }
            }
            if shut_until.is_some_and(|until| now >= until) {
                shut_until = None;
            }
            prop_assert_eq!(gate.dropped(), refused);
            prop_assert!(gate.head_wait_us(now) >= 0);
            if gate.queued() <= 0 {
                prop_assert_eq!(gate.head_wait_us(now), 0);
            }
        }
    }

    /// When every datagram is media and every one that was queued leaves
    /// once, the queue never holds more than the cap (or one datagram, for
    /// a cap below one: an empty queue always admits).
    #[test]
    fn datagram_queue_of_media_stays_within_the_cap(
        limits in datagram_limits(),
        start in start_time(),
        ops in vec((any::<bool>(), 0_i64..100_000, time_step()), 0..300),
    ) {
        let mut gate = DatagramSendBacklog::new(limits);
        let cap = limits.max_queued.max(1);
        let mut now = start;
        for (arrival, waited, step) in ops {
            now = now.saturating_add(step);
            if arrival {
                if gate.admit(now) {
                    gate.on_queued(now);
                }
            } else if gate.queued() > 0 {
                gate.on_dequeued(now, Some(waited));
            }
            prop_assert!((0..=cap).contains(&gate.queued()), "{} queued, cap {cap}", gate.queued());
        }
    }

    /// The viewer gate never forwards a frame to a viewer over its budget,
    /// and after any drop forwards nothing but a keyframe, which is the
    /// only thing a decoder could use.
    #[test]
    fn viewer_gate_never_forwards_above_the_budget(
        frames in vec((any::<i64>(), any::<i64>(), any::<bool>(), any::<bool>(), time_step()), 0..300),
        start in start_time(),
    ) {
        let mut gate = ViewerVideoGate::new();
        let mut awaiting = false;
        let mut now = start;
        let mut last_request: Option<i64> = None;
        let mut forwarded_in_a_row = 0_u32;
        for (outstanding, threshold, keyframe, send_failed, step) in frames {
            now = now.saturating_add(step);
            let decision = gate.admit(outstanding, threshold, keyframe);
            let expected = if outstanding > threshold {
                ViewerGateDecision::DropOverBudget
            } else if awaiting && !keyframe {
                ViewerGateDecision::DropAwaitingKeyframe
            } else {
                ViewerGateDecision::Forward
            };
            prop_assert_eq!(decision, expected);
            match decision {
                ViewerGateDecision::Forward => {
                    prop_assert!(outstanding <= threshold);
                    awaiting = false;
                    forwarded_in_a_row += 1;
                }
                ViewerGateDecision::DropOverBudget => {
                    awaiting = true;
                    forwarded_in_a_row = 0;
                }
                ViewerGateDecision::DropAwaitingKeyframe => {}
            }
            if forwarded_in_a_row >= ViewerVideoGate::HEALTHY_FRAMES {
                // The backoff of the requests starts over.
                last_request = None;
            }
            if decision.forward() && send_failed {
                gate.require_keyframe();
                awaiting = true;
            }
            prop_assert_eq!(gate.awaiting_keyframe(), awaiting);
            if decision.needs_keyframe() && gate.allow_keyframe_request(now) {
                // Requests on behalf of one viewer are at least a second
                // apart while it is not healthy.
                if let Some(last) = last_request {
                    prop_assert!(
                        now.saturating_sub(last) >= ViewerVideoGate::REQUEST_BACKOFF_BASE_US,
                        "requests at {last} and {now}"
                    );
                }
                last_request = Some(now);
            }
        }
    }

    /// Every form of the byte budget stays within 64 KiB..=2 MiB whatever
    /// it is given, and none of its inputs lowers it by growing.
    #[test]
    fn backlog_threshold_is_clamped_and_monotonic(
        rate in any_f64(),
        more_rate in 0.0_f64..1.0e9,
        rtts in (any::<u32>(), any::<u32>(), any::<u32>(), any::<u32>()),
        headrooms in (any::<i64>(), any::<i64>()),
        losses in (any::<u32>(), any::<u32>()),
    ) {
        let bounds = VIDEO_BACKLOG_MIN_THRESHOLD_BYTES..=VIDEO_BACKLOG_MAX_THRESHOLD_BYTES;
        let (min_rtt, more_min_rtt) = (rtts.0.min(rtts.1), rtts.0.max(rtts.1));
        let (smoothed, more_smoothed) = (rtts.2.min(rtts.3), rtts.2.max(rtts.3));
        let (headroom, more_headroom) = (headrooms.0.min(headrooms.1), headrooms.0.max(headrooms.1));
        let (loss, more_loss) = (losses.0.min(losses.1), losses.0.max(losses.1));

        let simple = video_backlog_threshold_bytes(rate);
        let with_rtt = video_backlog_threshold_bytes_rtt(rate, min_rtt, headroom);
        let loss_aware =
            video_backlog_threshold_bytes_loss_aware(rate, min_rtt, headroom, smoothed, loss);
        prop_assert!(bounds.contains(&simple));
        prop_assert!(bounds.contains(&with_rtt));
        prop_assert!(bounds.contains(&loss_aware));

        if rate.is_finite() && rate >= 0.0 {
            let faster = rate + more_rate;
            prop_assert!(video_backlog_threshold_bytes(faster) >= simple);
            prop_assert!(video_backlog_threshold_bytes_rtt(faster, min_rtt, headroom) >= with_rtt);
            prop_assert!(
                video_backlog_threshold_bytes_loss_aware(faster, min_rtt, headroom, smoothed, loss)
                    >= loss_aware
            );
            prop_assert!(video_backlog_threshold_bytes_rtt(rate, more_min_rtt, headroom) >= with_rtt);
            prop_assert!(
                video_backlog_threshold_bytes_loss_aware(rate, more_min_rtt, headroom, smoothed, loss)
                    >= loss_aware
            );
            prop_assert!(
                video_backlog_threshold_bytes_loss_aware(rate, min_rtt, headroom, more_smoothed, loss)
                    >= loss_aware
            );
            prop_assert!(
                video_backlog_threshold_bytes_loss_aware(rate, min_rtt, headroom, smoothed, more_loss)
                    >= loss_aware
            );
        }
        prop_assert!(video_backlog_threshold_bytes_rtt(rate, min_rtt, more_headroom) >= with_rtt);
        prop_assert!(
            video_backlog_threshold_bytes_loss_aware(rate, min_rtt, more_headroom, smoothed, loss)
                >= loss_aware
        );
        // The loss-aware form is never the tighter one.
        prop_assert!(loss_aware >= with_rtt);
    }

    /// A token bucket never grants more than its burst plus what its rate
    /// refills in the time that passed, however the takes are spread.
    #[test]
    fn token_bucket_never_exceeds_burst_plus_refill(
        rate in 0.0_f64..50.0,
        burst in 0.0_f64..20.0,
        start in -1_000_000_000_i64..1_000_000_000,
        steps in vec(0_i64..400_000, 0..300),
    ) {
        let mut bucket = TokenBucket::new(rate, burst);
        let mut now = start;
        let mut granted = 0_u32;
        for step in steps {
            now += step;
            if bucket.try_take(now) {
                granted += 1;
            }
            let elapsed_s = (now - start) as f64 / 1e6;
            let budget = burst + rate * elapsed_s;
            prop_assert!(
                f64::from(granted) <= budget + 1e-6,
                "{granted} granted, budget {budget}"
            );
        }
    }

    /// Two events a coalescer allows are at least one interval apart, and
    /// an event one interval after the last allowed one is allowed.
    #[test]
    fn coalescer_spaces_events(
        interval in 0_i64..2_000_000,
        start in start_time(),
        steps in vec(time_step(), 0..200),
    ) {
        let mut coalescer = Coalescer::new(interval);
        let mut now = start;
        let mut last_allowed: Option<i64> = None;
        for step in steps {
            now = now.saturating_add(step);
            let due = last_allowed.is_none_or(|last| now.saturating_sub(last) >= interval);
            prop_assert_eq!(coalescer.allow(now), due);
            if due {
                last_allowed = Some(now);
            }
        }
    }

    /// The rate estimator takes any clock and any sizes, and with a steady
    /// flow reports that flow.
    #[test]
    fn rate_estimator_is_total_and_finds_a_steady_rate(
        samples in vec((time_step(), any::<usize>()), 0..100),
        start in start_time(),
        bytes in 1_usize..100_000,
        interval_ms in 1_i64..200,
    ) {
        let mut estimator = RateEstimator::new(1.0);
        let mut now = start;
        for (step, size) in samples {
            now = now.saturating_add(step);
            estimator.add(now, size);
            prop_assert_eq!(estimator.ready(), estimator.bytes_per_second(-1.0) >= 0.0);
        }

        let mut steady = RateEstimator::new(1.0);
        let mut now = 0_i64;
        for _ in 0..(20_000 / interval_ms) {
            steady.add(now, bytes);
            now += interval_ms * 1_000;
        }
        prop_assert!(steady.ready());
        let expected = bytes as f64 * 1000.0 / interval_ms as f64;
        let measured = steady.bytes_per_second(0.0);
        // A window closes on the first sample at or after one second, so it
        // holds one sample more than its length accounts for.
        prop_assert!(
            (measured - expected).abs() <= expected * 0.25,
            "measured {measured}, sent {expected}"
        );
    }
}

// ---------------------------------------------------------------------------
// The playout clock and the receive router
// ---------------------------------------------------------------------------

fn playout_config() -> impl Strategy<Value = VideoPlayoutConfig> {
    (
        0_u32..2_000,
        0_u32..5_000,
        prop_oneof![4 => 0.0_f64..=1.0, 1 => any_f64()],
        0_u32..1_000,
    )
        .prop_map(
            |(max_delay_ms, window_ms, percentile, decay_ms_per_s)| VideoPlayoutConfig {
                max_delay_ms,
                window_ms,
                percentile,
                decay_ms_per_s,
            },
        )
}

proptest! {
    #![proptest_config(config(512, REGRESSIONS))]

    /// A frame is never presented before it arrived and never held longer
    /// than the cap, whatever the capture times say; the cushion stays
    /// within the cap; and a frame without a capture time plays on arrival
    /// and leaves the clock alone.
    #[test]
    fn playout_time_is_within_the_cap(
        cfg in playout_config(),
        start in start_time(),
        frames in vec((prop::option::weighted(0.9, any::<u32>()), time_step()), 0..200),
    ) {
        let mut clock = VideoPlayoutClock::new(cfg);
        let max_delay = i64::from(cfg.max_delay_ms) * 1000;
        let mut now = start;
        for (capture_ts_ms, step) in frames {
            now = now.saturating_add(step);
            let delay_before = clock.delay_us();
            let at = clock.playout_time(capture_ts_ms, now);
            prop_assert!(at >= now, "presented at {at}, arrived at {now}");
            prop_assert!(at <= now.saturating_add(max_delay));
            prop_assert!((0..=max_delay).contains(&clock.delay_us()), "delay {}", clock.delay_us());
            if capture_ts_ms.is_none() {
                prop_assert_eq!(at, now);
                prop_assert_eq!(clock.delay_us(), delay_before);
            }
        }
        clock.reset();
        prop_assert_eq!(clock.delay_us(), 0);
    }

    /// A stream whose frames all took the same time plays on arrival, at
    /// any frame rate and across the wrap of the capture clock.
    #[test]
    fn playout_of_an_even_stream_adds_no_delay(
        first_capture_ms in any::<u32>(),
        frame_ms in 1_u32..200,
        transit in start_time(),
        count in 1_usize..200,
    ) {
        let mut clock = VideoPlayoutClock::default();
        let mut capture = first_capture_ms;
        let mut elapsed_ms = 0_i64;
        for _ in 0..count {
            let arrival = transit.saturating_add(elapsed_ms * 1000);
            prop_assert_eq!(clock.playout_time(Some(capture), arrival), arrival);
            prop_assert_eq!(clock.delay_us(), 0);
            capture = capture.wrapping_add(frame_ms);
            elapsed_ms += i64::from(frame_ms);
        }
    }
}

#[derive(Clone, Debug)]
enum RouterOp {
    Open {
        track: u32,
        timed: bool,
    },
    Close {
        track: u32,
    },
    CloseAll,
    SetRtt(u32),
    Started {
        track: u32,
        ahead: i32,
        keyframe: bool,
    },
    Frame {
        track: u32,
        ahead: i32,
        keyframe: bool,
        capture_ms: u32,
    },
    Aborted {
        track: u32,
        ahead: Option<i32>,
    },
    Request {
        track: u32,
    },
    Tick {
        decoder_wants: u32,
    },
    PollPlayout,
}

fn router_op() -> impl Strategy<Value = RouterOp> {
    let track = 1_u32..=3;
    let near = -3_i32..=8;
    prop_oneof![
        3 => (track.clone(), any::<bool>()).prop_map(|(track, timed)| RouterOp::Open { track, timed }),
        1 => track.clone().prop_map(|track| RouterOp::Close { track }),
        1 => Just(RouterOp::CloseAll),
        1 => (0_u32..500_000).prop_map(RouterOp::SetRtt),
        2 => (track.clone(), near.clone(), prop::bool::weighted(0.7))
            .prop_map(|(track, ahead, keyframe)| RouterOp::Started { track, ahead, keyframe }),
        16 => (track.clone(), near.clone(), prop::bool::weighted(0.2), any::<u32>())
            .prop_map(|(track, ahead, keyframe, capture_ms)| RouterOp::Frame {
                track,
                ahead,
                keyframe,
                capture_ms,
            }),
        2 => (track.clone(), prop::option::of(near))
            .prop_map(|(track, ahead)| RouterOp::Aborted { track, ahead }),
        2 => track.prop_map(|track| RouterOp::Request { track }),
        6 => (0_u32..16).prop_map(|decoder_wants| RouterOp::Tick { decoder_wants }),
        4 => Just(RouterOp::PollPlayout),
    ]
}

/// What a router did during a script, checked as it happens.
#[derive(Default)]
struct RouterWitness {
    now: i64,
    base_backoff_us: i64,
    /// The tracks that are open, each with the last frame handed over since
    /// it was opened.
    open: BTreeMap<TrackId, Option<u32>>,
    /// Per track, the last keyframe request sent since the track was last
    /// opened, closed or whole again.
    last_request: BTreeMap<TrackId, i64>,
    /// The ids of the frames handed over.
    delivered_ids: BTreeSet<u32>,
    check_order: bool,
    broken: Option<String>,
}

impl RouterWitness {
    fn fail(&mut self, what: String) {
        self.broken.get_or_insert(what);
    }
}

impl VideoReceiveSink<TestFrame> for RouterWitness {
    fn deliver(&mut self, track: TrackId, header: &VideoFrameHeader, frame: TestFrame) {
        let seq = header.frame_seq;
        if frame.seq != seq {
            self.fail(format!(
                "frame {} delivered with the header of {seq}",
                frame.seq
            ));
        }
        if !self.delivered_ids.insert(frame.id) {
            self.fail(format!("track {track}: frame {seq} delivered twice"));
        }
        let check_order = self.check_order;
        let Some(last) = self.open.get_mut(&track) else {
            self.fail(format!(
                "frame {seq} delivered for track {track}, which is not open"
            ));
            return;
        };
        if check_order {
            match *last {
                None if !header.is_keyframe() => {
                    self.broken
                        .get_or_insert(format!("track {track}: delta {seq} before any keyframe"));
                }
                None => {}
                Some(previous) => {
                    let follows = header.is_keyframe() || seq == previous.wrapping_add(1);
                    if !video_seq_newer(seq, previous) || !follows {
                        self.broken.get_or_insert(format!(
                            "track {track}: {seq} delivered after {previous}"
                        ));
                    }
                }
            }
        }
        *last = Some(seq);
        if check_order && header.is_keyframe() {
            // The track is whole again: the next gap may be requested at
            // once.
            self.last_request.remove(&track);
        }
    }

    fn send_keyframe_request(&mut self, track: TrackId) {
        if let Some(last) = self.last_request.insert(track, self.now)
            && self.check_order
            && self.now.saturating_sub(last) < self.base_backoff_us
        {
            self.fail(format!(
                "track {track}: keyframe requests at {last} and {}, less than one backoff apart",
                self.now
            ));
        }
    }
}

proptest! {
    #![proptest_config(config(512, REGRESSIONS))]

    /// For any script of watches, frames, aborts and ticks:
    ///
    /// - frames are delivered only for tracks that are open, each once,
    ///   and (delivered at once) in decode order;
    /// - keyframe requests for a broken track are at least one base backoff
    ///   apart (delivered at once: the pacing restarts at every keyframe
    ///   that leaves the reorder buffer);
    /// - after a playout pass no track has more than `MAX_PENDING_FRAMES`
    ///   frames waiting, nothing that is due is left, and nothing waits for
    ///   a track that is not open.
    #[test]
    fn router_paces_requests_and_bounds_its_queues(
        playout in any::<bool>(),
        base_backoff_ms in 0_u32..1_000,
        max_backoff_ms in 0_u32..5_000,
        start in start_time(),
        ops in vec((router_op(), time_step()), 0..200),
    ) {
        let cfg = VideoReceiveRouterConfig {
            base_backoff_ms,
            max_backoff_ms,
            playout,
            ..VideoReceiveRouterConfig::default()
        };
        let mut router = VideoReceiveRouter::new(cfg);
        let mut witness = RouterWitness {
            base_backoff_us: i64::from(base_backoff_ms.max(1)) * 1000,
            check_order: !playout,
            ..RouterWitness::default()
        };
        let mut cursors: BTreeMap<u32, u32> = BTreeMap::new();
        let mut now = start;
        let mut next_id = 0_u32;
        for (op, step) in ops {
            now = now.saturating_add(step);
            witness.now = now;
            match op {
                RouterOp::Open { track, timed } => {
                    router.open(TrackId(track), timed.then_some(now));
                    witness.open.insert(TrackId(track), None);
                    witness.last_request.remove(&TrackId(track));
                }
                RouterOp::Close { track } => {
                    router.close(TrackId(track));
                    witness.open.remove(&TrackId(track));
                    witness.last_request.remove(&TrackId(track));
                }
                RouterOp::CloseAll => {
                    router.close_all();
                    witness.open.clear();
                    witness.last_request.clear();
                }
                RouterOp::SetRtt(rtt_us) => router.set_rtt(rtt_us),
                RouterOp::Started { track, ahead, keyframe } => {
                    let cursor = *cursors.entry(track).or_insert(track.wrapping_mul(0x9E37_79B9));
                    router.on_frame_started(
                        TrackId(track),
                        &header(cursor.wrapping_add_signed(ahead), keyframe),
                        now,
                    );
                }
                RouterOp::Frame { track, ahead, keyframe, capture_ms } => {
                    let cursor = cursors.entry(track).or_insert(track.wrapping_mul(0x9E37_79B9));
                    let seq = cursor.wrapping_add_signed(ahead);
                    *cursor = cursor.wrapping_add(1);
                    let frame = TestFrame { id: next_id, seq, bytes: vec![0; 40] };
                    next_id += 1;
                    let header = VideoFrameHeader { capture_ts_ms: capture_ms, ..header(seq, keyframe) };
                    router.on_frame(TrackId(track), &header, frame, now, &mut witness);
                }
                RouterOp::Aborted { track, ahead } => {
                    let cursor = *cursors.entry(track).or_insert(track.wrapping_mul(0x9E37_79B9));
                    let frame_seq = ahead.map(|ahead| cursor.wrapping_add_signed(ahead));
                    router.on_frame_aborted(TrackId(track), frame_seq, now, &mut witness);
                }
                RouterOp::Request { track } => {
                    router.request_keyframe(TrackId(track), now, &mut witness);
                }
                RouterOp::Tick { decoder_wants } => {
                    router.tick(now, |track| decoder_wants & (1 << track.0) != 0, &mut witness);
                }
                RouterOp::PollPlayout => {
                    let next = router.poll_playout(now, &mut witness);
                    if let Some(next) = next {
                        prop_assert!(next > now, "a frame due at {next} was left at {now}");
                    }
                    for track in 1..=3 {
                        prop_assert!(router.pending_frames(TrackId(track)) <= MAX_PENDING_FRAMES);
                    }
                    prop_assert_eq!(
                        next.is_some(),
                        (1..=3).any(|track| router.pending_frames(TrackId(track)) > 0)
                    );
                }
            }
            prop_assert_eq!(witness.broken.as_ref(), None);
            for track in 1..=3 {
                let track = TrackId(track);
                let open = witness.open.contains_key(&track);
                prop_assert_eq!(router.is_open(track), open);
                if !open {
                    prop_assert_eq!(router.pending_frames(track), 0);
                    prop_assert!(!router.should_request_keyframe(track, now));
                }
                if !playout {
                    prop_assert_eq!(router.pending_frames(track), 0);
                }
                let stats = router.stats(track);
                prop_assert!(stats.keyframes_delivered <= stats.frames_delivered);
            }
        }
    }
}
