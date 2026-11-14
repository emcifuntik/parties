//! The server's video backlog policy helpers. Port of
//! `tests/video_backlog_test.cpp`: one test per C++ test function, with the
//! same inputs and the same expectations. The name of the C++ function is
//! above each test.
//!
//! The C++ has one name, `video_backlog_threshold_bytes`, with three
//! overloads. Here they are three functions:
//!
//! | C++ arguments | Rust |
//! |---|---|
//! | `(rate)` | `video_backlog_threshold_bytes` |
//! | `(rate, min_rtt, headroom)` | `video_backlog_threshold_bytes_rtt` |
//! | `(rate, min_rtt, headroom, smoothed_rtt, loss = 0)` | `video_backlog_threshold_bytes_loss_aware` |

mod common;

use common::MS;
use parties_media::{
    Coalescer, RateEstimator, TokenBucket, VIDEO_BACKLOG_MAX_THRESHOLD_BYTES,
    VIDEO_BACKLOG_MIN_THRESHOLD_BYTES, ViewerGateDecision, ViewerVideoGate,
    video_backlog_threshold_bytes, video_backlog_threshold_bytes_loss_aware,
    video_backlog_threshold_bytes_rtt,
};
use parties_proto::limits::RATE_KEYFRAME_REQUEST;

const T0: i64 = 3_000_000;

// The `static_assert`s of the C++ tests: the bounds, and that every form is
// usable in constant expressions.
const _: () = assert!(VIDEO_BACKLOG_MIN_THRESHOLD_BYTES == 64 * 1024);
const _: () = assert!(VIDEO_BACKLOG_MAX_THRESHOLD_BYTES == 2 * 1024 * 1024);
const _: () = assert!(video_backlog_threshold_bytes(1_000_000.0) == 250_000);
const _: () = assert!(video_backlog_threshold_bytes_rtt(250_000.0, 230_000, 0) == 120_000);
const _: () =
    assert!(video_backlog_threshold_bytes_loss_aware(250_000.0, 200_000, 0, 0, 0) == 225_000);

/// C++ `test_threshold`: the rate-only form (zero-RTT link) is 250 ms of
/// the sharer's rate, clamped.
#[test]
fn threshold() {
    assert_eq!(
        video_backlog_threshold_bytes(0.0),
        VIDEO_BACKLOG_MIN_THRESHOLD_BYTES,
        "threshold: zero rate must clamp to the minimum"
    );
    assert_eq!(
        video_backlog_threshold_bytes(-1.0),
        VIDEO_BACKLOG_MIN_THRESHOLD_BYTES,
        "threshold: negative rate must clamp to the minimum"
    );
    assert_eq!(
        video_backlog_threshold_bytes(100_000.0),
        VIDEO_BACKLOG_MIN_THRESHOLD_BYTES,
        "threshold: 100 KB/s (25 KB queue) must clamp to the minimum"
    );
    assert_eq!(
        video_backlog_threshold_bytes(1_000_000.0),
        250_000,
        "threshold: 1 MB/s must allow 250 ms = 250 KB"
    );
    // 6 MB/s x 0.25 s = 1.5 MB: above the former 1 MB ceiling, below the
    // 2 MB one.
    assert_eq!(
        video_backlog_threshold_bytes(6_000_000.0),
        1_500_000,
        "threshold: 6 MB/s must allow 1.5 MB (ceiling is 2 MB, not 1 MB)"
    );
    // 10 MB/s x 0.25 s = 2.5 MB: clamped to the 2 MB ceiling.
    assert_eq!(
        video_backlog_threshold_bytes(10_000_000.0),
        2 * 1024 * 1024,
        "threshold: 10 MB/s must clamp to 2 MB"
    );
    assert_eq!(
        video_backlog_threshold_bytes(100_000_000.0),
        VIDEO_BACKLOG_MAX_THRESHOLD_BYTES,
        "threshold: 100 MB/s must clamp to the maximum"
    );
}

/// C++ `test_threshold_rtt`: the full form is viewer_rate (the SUM over
/// every sharer the viewer watches) x (MinRtt + 250 ms) + keyframe
/// headroom, clamped to [64 KB, 2 MB]; then the loss-aware form.
#[test]
fn threshold_rtt() {
    // 250 KB/s at 230 ms MinRtt: 250000 x (0.25 + 0.23) = 120000. The
    // rate-only form would give 62500 -> the 64 KB floor, i.e. a long-RTT
    // viewer on a lossless link would be throttled by its own in-flight
    // bytes.
    assert_eq!(
        video_backlog_threshold_bytes_rtt(250_000.0, 230_000, 0),
        120_000,
        "rtt threshold: 250 KB/s at 230 ms must be 120000, not the floor"
    );

    // Multi-sharer: the caller passes the sum of the sharers' rates.
    // 3 x 250 KB/s at 90 ms: 750000 x 0.34 = 255000. The 0.34 s window is
    // not exactly representable (0.25 + 0.09 rounds one ulp below 0.34), so
    // the truncated product may land on 254999; either is the intended
    // budget.
    let v = video_backlog_threshold_bytes_rtt(3.0 * 250_000.0, 90_000, 0);
    assert!(
        (254_999..=255_000).contains(&v),
        "rtt threshold: 3 x 250 KB/s at 90 ms must be ~255000, got {v}"
    );
    // Same sum at an exactly representable window: 750000 x 0.4 = 300000.
    assert_eq!(
        video_backlog_threshold_bytes_rtt(3.0 * 250_000.0, 150_000, 0),
        300_000,
        "rtt threshold: 3 x 250 KB/s at 150 ms must be 300000"
    );

    // Keyframe headroom is added on top of the rate window; negative is
    // ignored.
    assert_eq!(
        video_backlog_threshold_bytes_rtt(250_000.0, 230_000, 300_000),
        420_000,
        "rtt threshold: keyframe headroom must be added"
    );
    assert_eq!(
        video_backlog_threshold_bytes_rtt(250_000.0, 230_000, -1),
        120_000,
        "rtt threshold: negative headroom must be ignored"
    );

    // MinRtt is clamped at 1 s: 250000 x (0.25 + 1.0) = 312500.
    assert_eq!(
        video_backlog_threshold_bytes_rtt(250_000.0, 1_000_000, 0),
        312_500,
        "rtt threshold: 250 KB/s at 1 s must be 312500"
    );
    assert_eq!(
        video_backlog_threshold_bytes_rtt(250_000.0, 5_000_000, 0),
        312_500,
        "rtt threshold: a 5 s MinRtt must clamp to 1 s"
    );
    assert_eq!(
        video_backlog_threshold_bytes_rtt(250_000.0, 0xFFFF_FFFF, 0),
        312_500,
        "rtt threshold: UINT32_MAX MinRtt must clamp to 1 s"
    );

    // Ceiling: 10 MB/s at 1 s = 12.5 MB -> 2 MB; headroom alone can hit it
    // too.
    assert_eq!(
        video_backlog_threshold_bytes_rtt(10_000_000.0, 1_000_000, 0),
        VIDEO_BACKLOG_MAX_THRESHOLD_BYTES,
        "rtt threshold: 10 MB/s at 1 s must clamp to 2 MB"
    );
    assert_eq!(
        video_backlog_threshold_bytes_rtt(0.0, 0, 5_000_000),
        VIDEO_BACKLOG_MAX_THRESHOLD_BYTES,
        "rtt threshold: 5 MB headroom must clamp to 2 MB"
    );

    // Loss-aware form: 0.4 s + 2.5 round trips. 250 KB/s at a 200 ms
    // MinRtt: 250000 x (0.4 + 0.5) = 225000.
    assert_eq!(
        video_backlog_threshold_bytes_loss_aware(250_000.0, 200_000, 0, 0, 0),
        225_000,
        "loss-aware threshold: 2.5 round trips at the MinRtt"
    );
    // A path whose smoothed RTT grew to 600 ms (MinRtt stuck at 20 ms) is
    // budgeted at half of it: 250000 x (0.4 + 2.5 x 0.3) = 287500.
    assert_eq!(
        video_backlog_threshold_bytes_loss_aware(250_000.0, 20_000, 0, 600_000, 0),
        287_500,
        "loss-aware threshold: half the smoothed RTT when MinRtt is stale"
    );
    // Queueing alone (smoothed RTT below 2 x MinRtt) does not raise it.
    assert_eq!(
        video_backlog_threshold_bytes_loss_aware(250_000.0, 200_000, 0, 350_000, 0),
        225_000,
        "loss-aware threshold: moderate queueing must not inflate the budget"
    );
    // 6 % loss adds two round trips: 250000 x (0.4 + 4.5 x 0.2) = 325000.
    assert_eq!(
        video_backlog_threshold_bytes_loss_aware(250_000.0, 200_000, 0, 0, 60),
        325_000,
        "loss-aware threshold: loss must widen the budget"
    );
    assert_eq!(
        video_backlog_threshold_bytes_loss_aware(250_000.0, 200_000, 0, 0, 500),
        325_000,
        "loss-aware threshold: the loss term is capped at two round trips"
    );

    // Floor: nothing, tiny rates and tiny headroom all clamp up to 64 KB.
    assert_eq!(
        video_backlog_threshold_bytes_rtt(0.0, 0, 0),
        VIDEO_BACKLOG_MIN_THRESHOLD_BYTES,
        "rtt threshold: zero must clamp to the minimum"
    );
    assert_eq!(
        video_backlog_threshold_bytes_rtt(100_000.0, 100_000, 0),
        VIDEO_BACKLOG_MIN_THRESHOLD_BYTES,
        "rtt threshold: 100 KB/s at 100 ms (35 KB) must clamp to the minimum"
    );
    assert_eq!(
        video_backlog_threshold_bytes_rtt(0.0, 0, 1000),
        VIDEO_BACKLOG_MIN_THRESHOLD_BYTES,
        "rtt threshold: 1 KB headroom alone must clamp to the minimum"
    );

    // Zero RTT and no headroom reduce to the rate-only form.
    assert_eq!(
        video_backlog_threshold_bytes_rtt(1_000_000.0, 0, 0),
        video_backlog_threshold_bytes(1_000_000.0),
        "rtt threshold: zero RTT must equal the rate-only form"
    );
}

/// What one `admit` call of the C++ test checks: the return value and the
/// `needs_keyframe` out-parameter.
fn admit(
    gate: &mut ViewerVideoGate,
    outstanding: i64,
    threshold: i64,
    keyframe: bool,
) -> (bool, bool) {
    let decision = gate.admit(outstanding, threshold, keyframe);
    (decision.forward(), decision.needs_keyframe())
}

/// C++ `test_viewer_gate`.
#[test]
fn viewer_gate() {
    let mut gate = ViewerVideoGate::new();
    assert_eq!(
        admit(&mut gate, 0, 100, false),
        (true, false),
        "gate: idle viewer must forward"
    );
    assert_eq!(
        admit(&mut gate, 100, 100, false),
        (true, false),
        "gate: exactly at threshold must forward"
    );
    // Over threshold: even a keyframe is dropped, and the viewer now waits.
    assert_eq!(
        admit(&mut gate, 101, 100, true),
        (false, false),
        "gate: over threshold must drop a keyframe too, without requesting one by itself"
    );
    assert!(
        gate.awaiting_keyframe(),
        "gate: drop must arm awaiting_keyframe"
    );
    // Back under threshold: delta frames are useless and a keyframe is
    // requested.
    assert_eq!(
        admit(&mut gate, 50, 100, false),
        (false, true),
        "gate: awaiting must skip delta frames and set needs_keyframe"
    );
    assert!(
        gate.awaiting_keyframe(),
        "gate: still awaiting after skipped delta"
    );
    // Still over threshold while awaiting: dropped without a request.
    assert_eq!(
        admit(&mut gate, 150, 100, false),
        (false, false),
        "gate: over threshold while awaiting"
    );
    // Keyframe under threshold clears the wait.
    assert_eq!(
        admit(&mut gate, 50, 100, true),
        (true, false),
        "gate: keyframe must resume delivery"
    );
    assert!(
        !gate.awaiting_keyframe(),
        "gate: keyframe must clear awaiting_keyframe"
    );
    assert_eq!(
        admit(&mut gate, 50, 100, false),
        (true, false),
        "gate: delta after keyframe must forward"
    );
    // The C++ repeats three calls with a null `needs_keyframe` pointer. The
    // port always returns the answer; the forwarding decisions are the
    // same three.
    assert_eq!(
        gate.admit(200, 100, false),
        ViewerGateDecision::DropOverBudget,
        "gate: null needs_keyframe drop"
    );
    assert_eq!(
        gate.admit(0, 100, false),
        ViewerGateDecision::DropAwaitingKeyframe,
        "gate: null needs_keyframe awaiting"
    );
    assert_eq!(
        gate.admit(0, 100, true),
        ViewerGateDecision::Forward,
        "gate: null needs_keyframe keyframe"
    );
}

/// Not in the C++ tests, which leave `allow_keyframe_request` and the
/// healthy-frame reset uncovered: requests back off 1 s, 2 s, 4 s, 4 s, and
/// 60 frames admitted in a row reset the backoff (`video_backlog.h`).
#[test]
fn viewer_gate_request_backoff() {
    let mut gate = ViewerVideoGate::new();
    let s = 1_000_000;
    assert!(gate.allow_keyframe_request(T0));
    assert!(!gate.allow_keyframe_request(T0 + s - 1));
    assert!(gate.allow_keyframe_request(T0 + s));
    assert!(!gate.allow_keyframe_request(T0 + 3 * s - 1));
    assert!(gate.allow_keyframe_request(T0 + 3 * s));
    assert!(!gate.allow_keyframe_request(T0 + 7 * s - 1));
    assert!(gate.allow_keyframe_request(T0 + 7 * s));
    assert!(!gate.allow_keyframe_request(T0 + 11 * s - 1));
    assert!(gate.allow_keyframe_request(T0 + 11 * s));

    // 59 healthy frames are not enough; a drop starts the count again.
    for _ in 0..59 {
        assert!(gate.admit(0, 100, true).forward());
    }
    assert!(!gate.allow_keyframe_request(T0 + 11 * s + 1));
    assert!(!gate.admit(101, 100, false).forward());
    assert!(gate.admit(0, 100, true).forward());
    assert!(!gate.allow_keyframe_request(T0 + 11 * s + 2));
    // 60 in a row: the next request passes at once and the backoff starts
    // from 1 s again.
    for _ in 0..59 {
        assert!(gate.admit(0, 100, false).forward());
    }
    assert!(gate.allow_keyframe_request(T0 + 11 * s + 3));
    assert!(!gate.allow_keyframe_request(T0 + 12 * s + 2));
    assert!(gate.allow_keyframe_request(T0 + 12 * s + 3));
}

/// C++ `test_token_bucket`.
#[test]
fn token_bucket() {
    let mut bucket = TokenBucket::new(4.0, 4.0);
    let mut t = T0;
    for _ in 0..4 {
        assert!(bucket.try_take(t), "bucket: burst must allow four takes");
    }
    assert!(!bucket.try_take(t), "bucket: fifth take must be refused");
    t += 250 * MS; // one token refilled
    assert!(bucket.try_take(t), "bucket: one token after 250 ms");
    assert!(!bucket.try_take(t), "bucket: only one token after 250 ms");
    t += 10_000 * MS; // refill saturates at the burst
    for _ in 0..4 {
        assert!(bucket.try_take(t), "bucket: refill to burst");
    }
    assert!(
        !bucket.try_take(t),
        "bucket: refill must not exceed the burst"
    );
    // Time going backwards never refills.
    assert!(
        !bucket.try_take(t - 1000 * MS),
        "bucket: backwards clock refilled"
    );
    // Cost larger than one.
    let mut big = TokenBucket::new(1.0, 3.0);
    assert!(big.try_take_cost(T0, 2.0), "bucket: cost 2 from 3 tokens");
    assert!(!big.try_take_cost(T0, 2.0), "bucket: cost 2 from 1 token");
    assert!(big.try_take_cost(T0, 1.0), "bucket: cost 1 from 1 token");
    // Default-constructed bucket: one token per second, burst one.
    let mut def = TokenBucket::default();
    assert!(def.try_take(T0), "bucket: default first take");
    assert!(
        !def.try_take(T0 + 500 * MS),
        "bucket: default refill too fast"
    );
    assert!(
        def.try_take(T0 + 1500 * MS),
        "bucket: default refill after one second"
    );
}

/// The bucket the C++ server builds for keyframe requests,
/// `TokenBucket(4.0, 4.0)` (`server/src/server.cpp`, `handle_video_control`),
/// is the 2.0 rate class `RATE_KEYFRAME_REQUEST` of `parties-proto`.
#[test]
fn token_bucket_from_the_keyframe_rate_class() {
    let mut bucket = TokenBucket::from_rate_limit(RATE_KEYFRAME_REQUEST);
    let mut reference = TokenBucket::new(4.0, 4.0);
    let mut t = T0;
    for step in 0..200 {
        assert_eq!(bucket.try_take(t), reference.try_take(t), "step {step}");
        t += 70 * MS;
    }
}

/// C++ `test_rate_estimator`.
#[test]
#[allow(clippy::float_cmp)] // The C++ test compares exactly, too.
fn rate_estimator() {
    let mut est = RateEstimator::new(1.0);
    assert!(!est.ready(), "rate: ready before any sample");
    assert_eq!(
        est.bytes_per_second(123.0),
        123.0,
        "rate: fallback before a full window"
    );
    est.add(T0, 1000);
    est.add(T0 + 500 * MS, 1000);
    assert!(!est.ready(), "rate: ready before the window elapsed");
    assert_eq!(
        est.bytes_per_second(123.0),
        123.0,
        "rate: fallback inside the first window"
    );
    est.add(T0 + 1000 * MS, 1000);
    assert!(est.ready(), "rate: not ready after a full window");
    assert_eq!(
        est.bytes_per_second(123.0),
        3000.0,
        "rate: first window average"
    );
    // Second window: 1000 bytes in one second -> EWMA (3000 + 1000) / 2.
    est.add(T0 + 2000 * MS, 1000);
    assert_eq!(
        est.bytes_per_second(123.0),
        2000.0,
        "rate: EWMA of the second window"
    );
    // Partial window does not change the estimate yet.
    est.add(T0 + 2500 * MS, 100_000);
    assert_eq!(
        est.bytes_per_second(123.0),
        2000.0,
        "rate: partial window changed the estimate"
    );
    // A long quiet period then a sample: 100'000 + 0 over 2 s = 50'000 B/s
    // instantaneous.
    est.add(T0 + 4000 * MS, 0);
    assert_eq!(
        est.bytes_per_second(123.0),
        0.5 * 2000.0 + 0.5 * 50_000.0,
        "rate: long window"
    );
}

/// C++ `test_coalescer`.
#[test]
fn coalescer() {
    let mut c = Coalescer::new(200 * MS);
    assert!(c.allow(T0), "coalescer: first event must pass");
    assert!(
        !c.allow(T0 + 100 * MS),
        "coalescer: event inside the interval must be suppressed"
    );
    assert!(
        !c.allow(T0 + 199 * MS),
        "coalescer: event just inside the interval"
    );
    assert!(
        c.allow(T0 + 200 * MS),
        "coalescer: event at the interval must pass"
    );
    assert!(
        !c.allow(T0 + 300 * MS),
        "coalescer: interval restarts at the allowed event"
    );
    assert!(c.allow(T0 + 400 * MS), "coalescer: next interval");
}

/// The C++ helpers treat a clock reading of 0 as "never"
/// (`server/src/server.cpp`: "which steady_clock never yields"). The port
/// has no such reading: a clock may start at 0.
#[test]
fn a_clock_may_start_at_zero() {
    let mut c = Coalescer::new(200 * MS);
    assert!(c.allow(0));
    assert!(!c.allow(100 * MS), "the event at 0 was recorded");

    let mut bucket = TokenBucket::new(4.0, 1.0);
    assert!(bucket.try_take(0));
    assert!(!bucket.try_take(125 * MS));
    assert!(bucket.try_take(250 * MS), "the refill counts from 0");

    let mut est = RateEstimator::new(1.0);
    est.add(0, 1000);
    est.add(1000 * MS, 1000);
    assert!(est.ready(), "the window started at 0");
}
