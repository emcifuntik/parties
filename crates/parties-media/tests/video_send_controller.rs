//! The publisher's send controller: admission and bitrate adaptation. Port
//! of `tests/video_send_controller_test.cpp`: one test per C++ test
//! function, with the same inputs and the same expectations. The name of
//! the C++ function is above each test. No transport, no clock: time is
//! passed in.

mod common;

use common::MS;
use parties_media::{
    ConnectionStatsSample, VIDEO_ADAPT_MIN_BITRATE, VIDEO_DEFAULT_BITRATE, VideoSendController,
    VideoSendControllerConfig,
};

/// 10 s: mimics a monotonic clock that is not near zero.
const T0: i64 = 10_000_000;

/// C++ `expect_update`.
#[track_caller]
fn expect_update(c: &mut VideoSendController, expected: u32, label: &str) {
    assert_eq!(c.take_bitrate_update(), Some(expected), "{label}");
}

/// C++ `expect_no_update`.
#[track_caller]
fn expect_no_update(c: &mut VideoSendController, label: &str) {
    assert_eq!(c.take_bitrate_update(), None, "{label}");
}

/// C++ `default_cfg`.
fn default_cfg() -> VideoSendControllerConfig {
    VideoSendControllerConfig {
        target_bitrate_bps: 2_000_000,
        min_bitrate_bps: 800_000,
        default_rtt_us: 50_000,
        // The step tests below were written for these factors.
        decrease_factor: 0.8,
        increase_factor: 1.08,
        clean_windows: 4,
        ..VideoSendControllerConfig::default()
    }
}

/// C++ `run_windows`: advances `count` windows of `cfg.window_ms` starting
/// after `t`, and returns the time of the last tick.
fn run_windows(
    c: &mut VideoSendController,
    cfg: &VideoSendControllerConfig,
    mut t: i64,
    count: u32,
) -> i64 {
    for _ in 0..count {
        t += i64::from(cfg.window_ms) * MS;
        c.tick(t);
    }
    t
}

/// The five arguments of the C++ `on_connection_stats`, in its order.
fn connection_stats(
    c: &mut VideoSendController,
    now_us: i64,
    rtt_us: u32,
    suspected_lost_packets: u64,
    spurious_lost_packets: u64,
    sent_packets: u64,
) {
    c.on_connection_stats(
        now_us,
        &ConnectionStatsSample {
            rtt_us,
            suspected_lost_packets,
            spurious_lost_packets,
            sent_packets,
        },
    );
}

/// C++ `test_queue_delay_helper`.
#[test]
fn queue_delay_helper() {
    assert_eq!(
        VideoSendController::queue_delay_ms(100_000, 4_000_000, 50_000),
        150,
        "queue_delay_ms: 100 KB at 4 Mbps with 50 ms RTT should be 150 ms"
    );
    assert_eq!(
        VideoSendController::queue_delay_ms(0, 4_000_000, 50_000),
        0,
        "queue_delay_ms: nothing outstanding should be 0"
    );
    assert_eq!(
        VideoSendController::queue_delay_ms(100_000, 0, 50_000),
        0,
        "queue_delay_ms: zero bitrate should be 0"
    );
    assert_eq!(
        VideoSendController::queue_delay_ms(10_000, 4_000_000, 50_000),
        0,
        "queue_delay_ms: less than one RTT in flight should be 0"
    );
    assert_eq!(
        VideoSendController::queue_delay_ms(-5, 4_000_000, 50_000),
        0,
        "queue_delay_ms: negative outstanding should be 0"
    );
}

/// C++ `test_admission`.
#[test]
fn admission() {
    let mut c = VideoSendController::new(default_cfg());
    // allowance = 2 Mbps / 8 * (50 ms + 120 ms) = 42'500 bytes
    expect_update(&mut c, 2_000_000, "initial publish");
    assert!(c.admit_frame(), "admission: empty queue must admit");
    c.on_enqueued(42_500);
    assert_eq!(
        c.outstanding_bytes(),
        42_500,
        "admission: outstanding accounting"
    );
    assert!(
        c.admit_frame(),
        "admission: exactly at the allowance must admit"
    );
    c.on_enqueued(1);
    assert!(!c.admit_frame(), "admission: above the allowance must skip");
    assert_eq!(c.stats().admission_drops, 1, "admission: drop not counted");
    c.on_completed(1);
    assert!(
        c.admit_frame(),
        "admission: back at the allowance must admit"
    );
    assert_eq!(
        c.stats().admission_drops,
        1,
        "admission: admitted frame counted as drop"
    );
    // Over-completion never goes negative.
    c.on_completed(1_000_000);
    assert_eq!(
        c.outstanding_bytes(),
        0,
        "admission: outstanding went negative"
    );
    c.on_enqueued(10);
    assert_eq!(
        c.outstanding_bytes(),
        10,
        "admission: counter drifted after clamp"
    );

    // A larger RTT widens the allowance: 2 Mbps / 8 * (200 + 120) ms =
    // 80'000.
    c.on_completed(10);
    connection_stats(&mut c, T0, 200_000, 0, 0, 0);
    c.on_enqueued(80_000);
    assert!(
        c.admit_frame(),
        "admission: allowance did not follow the RTT"
    );
    c.on_enqueued(1);
    assert!(
        !c.admit_frame(),
        "admission: allowance too wide after RTT update"
    );
}

/// C++ `test_decrease_and_floor`.
#[test]
fn decrease_and_floor() {
    let cfg = default_cfg();
    let mut c = VideoSendController::new(cfg);
    let _ = c.take_bitrate_update();
    // 200 KB queued at 2 Mbps = 800 ms drain - 50 ms RTT = 750 ms of
    // queueing, standing from the first sample of the window on.
    c.on_enqueued(200_000);
    c.tick(T0);
    let mut t = run_windows(&mut c, &cfg, T0, 1);
    assert_eq!(
        c.bitrate_bps(),
        2_000_000,
        "decrease: one congested window must not decrease"
    );
    expect_no_update(&mut c, "decrease: no publish after one window");
    t = run_windows(&mut c, &cfg, t, 1);
    assert_eq!(
        c.bitrate_bps(),
        1_600_000,
        "decrease: two congested windows must apply 0.8x"
    );
    assert_eq!(c.stats().decreases, 1, "decrease: decreases counter");
    expect_update(&mut c, 1_600_000, "decrease: publish");
    // Keep it congested: 1.6M -> 1.28M -> 1.024M -> 819'200 -> 800'000
    // (floor).
    t = run_windows(&mut c, &cfg, t, 2);
    assert_eq!(c.bitrate_bps(), 1_280_000, "decrease: second step");
    t = run_windows(&mut c, &cfg, t, 2);
    assert_eq!(c.bitrate_bps(), 1_024_000, "decrease: third step");
    t = run_windows(&mut c, &cfg, t, 2);
    assert_eq!(c.bitrate_bps(), 819_200, "decrease: fourth step");
    t = run_windows(&mut c, &cfg, t, 2);
    assert_eq!(c.bitrate_bps(), 800_000, "decrease: floor clamp");
    assert_eq!(
        c.stats().decreases,
        5,
        "decrease: decreases counter at floor"
    );
    run_windows(&mut c, &cfg, t, 10);
    assert_eq!(c.bitrate_bps(), 800_000, "decrease: went below the floor");
    assert_eq!(
        c.stats().decreases,
        5,
        "decrease: counted decreases that did nothing"
    );
    assert_ne!(
        c.stats().queue_delay_ms,
        0,
        "decrease: stats queue delay not sampled"
    );
    // The last step onto the floor (819'200 -> 800'000, 2.3 %) is below the
    // delta gate but must still reach the encoder: the pending update holds
    // the floor, not the previous step.
    expect_update(
        &mut c,
        800_000,
        "decrease: floor must be published despite the delta gate",
    );
}

/// C++ `test_increase_and_ceiling`.
#[test]
fn increase_and_ceiling() {
    let cfg = default_cfg();
    let mut c = VideoSendController::new(cfg);
    let _ = c.take_bitrate_update();
    c.on_enqueued(200_000);
    c.tick(T0);
    let mut t = run_windows(&mut c, &cfg, T0, 2);
    assert_eq!(c.bitrate_bps(), 1_600_000, "increase: setup decrease");
    let _ = c.take_bitrate_update();
    c.on_completed(200_000);
    // Three clean windows: nothing yet.
    t = run_windows(&mut c, &cfg, t, 3);
    assert_eq!(
        c.bitrate_bps(),
        1_600_000,
        "increase: raised before four clean windows"
    );
    t = run_windows(&mut c, &cfg, t, 1);
    assert_eq!(
        c.bitrate_bps(),
        1_728_000,
        "increase: four clean windows must apply 1.08x"
    );
    // Enough clean windows to hit the ceiling.
    t = run_windows(&mut c, &cfg, t, 40);
    assert_eq!(c.bitrate_bps(), 2_000_000, "increase: ceiling clamp");
    run_windows(&mut c, &cfg, t, 8);
    assert_eq!(
        c.bitrate_bps(),
        2_000_000,
        "increase: went above the ceiling"
    );
}

/// C++ `test_clean_window_resets_congestion_count`.
#[test]
fn clean_window_resets_congestion_count() {
    let cfg = default_cfg();
    let mut c = VideoSendController::new(cfg);
    let _ = c.take_bitrate_update();
    c.on_enqueued(200_000);
    c.tick(T0);
    let mut t = run_windows(&mut c, &cfg, T0, 1); // congested
    c.on_completed(200_000);
    t = run_windows(&mut c, &cfg, t, 1); // clean: resets the streak
    c.on_enqueued(200_000);
    t = run_windows(&mut c, &cfg, t, 1); // congested (streak = 1)
    assert_eq!(
        c.bitrate_bps(),
        2_000_000,
        "streak: non-consecutive congested windows decreased"
    );
    run_windows(&mut c, &cfg, t, 1); // congested (streak = 2)
    assert_eq!(
        c.bitrate_bps(),
        1_600_000,
        "streak: consecutive congested windows did not decrease"
    );
}

/// C++ `test_loss_driven_decrease`. Despite its name it pins that loss
/// alone does not decrease the bitrate, and that it widens the admission
/// allowance.
#[test]
fn loss_driven_decrease() {
    let cfg = default_cfg();
    let mut c = VideoSendController::new(cfg);
    let _ = c.take_bitrate_update();
    c.tick(T0);
    // First sample only establishes the baseline.
    connection_stats(&mut c, T0, 50_000, 0, 0, 0);
    // Window 1: 10 % real loss.
    connection_stats(&mut c, T0 + 250 * MS, 50_000, 10, 0, 100);
    let mut t = run_windows(&mut c, &cfg, T0, 1);
    let loss = c.stats().loss_ratio;
    assert!(
        (0.099..=0.101).contains(&loss),
        "loss: window loss ratio {loss}"
    );
    // Window 2: 10 more suspected, all of them spurious -> 0 % real loss ->
    // clean.
    connection_stats(&mut c, t + 250 * MS, 50_000, 20, 10, 200);
    t = run_windows(&mut c, &cfg, t, 1);
    assert!(
        c.stats().loss_ratio == 0.0,
        "loss: spurious losses were counted as loss"
    );
    assert_eq!(
        c.bitrate_bps(),
        2_000_000,
        "loss: decreased on a clean window"
    );
    // Windows 3 and 4: 10 % loss each. Loss alone is not congestion (BBR
    // carries the rate through random loss): no decrease.
    connection_stats(&mut c, t + 250 * MS, 50_000, 30, 10, 300);
    t = run_windows(&mut c, &cfg, t, 1);
    connection_stats(&mut c, t + 250 * MS, 50_000, 40, 10, 400);
    run_windows(&mut c, &cfg, t, 1);
    assert_eq!(
        c.bitrate_bps(),
        2_000_000,
        "loss: random loss decreased the bitrate"
    );
    assert_eq!(c.stats().rtt_us, 50_000, "loss: rtt not stored");
    // ...but it widens the admission allowance: 10 % loss adds 1.5 RTTs of
    // retransmission wait: 2 Mbps / 8 x (2.5 x 50 ms + 120 ms) = 61'250
    // bytes.
    c.on_enqueued(61_250);
    assert!(
        c.admit_frame(),
        "loss: allowance did not include the retransmission wait"
    );
    c.on_enqueued(1);
    assert!(!c.admit_frame(), "loss: allowance too wide");
}

/// C++ `test_publish_rate_limit`.
#[test]
fn publish_rate_limit() {
    let cfg = VideoSendControllerConfig {
        window_ms: 100,
        congested_windows: 1,
        min_bitrate_bps: 100_000,
        min_reconfigure_ms: 500,
        ..default_cfg()
    };
    let mut c = VideoSendController::new(cfg);
    expect_update(&mut c, 2_000_000, "rate limit: initial publish");
    c.on_enqueued(1_000_000);
    c.tick(T0);
    let mut t = run_windows(&mut c, &cfg, T0, 1);
    expect_update(&mut c, 1_600_000, "rate limit: first decrease publishes");
    t = run_windows(&mut c, &cfg, t, 1); // 1'280'000 at +200 ms: too soon
    expect_no_update(&mut c, "rate limit: +100 ms");
    t = run_windows(&mut c, &cfg, t, 1); // 1'024'000 at +300 ms
    expect_no_update(&mut c, "rate limit: +200 ms");
    t = run_windows(&mut c, &cfg, t, 1); // 819'200 at +400 ms
    expect_no_update(&mut c, "rate limit: +300 ms");
    t = run_windows(&mut c, &cfg, t, 1); // 655'360 at +500 ms
    expect_no_update(&mut c, "rate limit: +400 ms");
    // 524'288 at +600 ms: 500 ms since the last publish.
    run_windows(&mut c, &cfg, t, 1);
    assert_eq!(c.bitrate_bps(), 524_288, "rate limit: bitrate progression");
    expect_update(
        &mut c,
        524_288,
        "rate limit: publish after min_reconfigure_ms",
    );
}

/// C++ `test_publish_delta_gate`.
#[test]
fn publish_delta_gate() {
    let cfg = default_cfg();
    let mut c = VideoSendController::new(cfg);
    let _ = c.take_bitrate_update();
    c.on_enqueued(200_000);
    c.tick(T0);
    let mut t = run_windows(&mut c, &cfg, T0, 2);
    expect_update(&mut c, 1_600_000, "delta gate: decrease publishes");
    c.on_completed(200_000);
    // 1'728'000: +8 % vs published, below the 10 % gate.
    t = run_windows(&mut c, &cfg, t, 4);
    assert_eq!(c.bitrate_bps(), 1_728_000, "delta gate: first increase");
    expect_no_update(&mut c, "delta gate: 8 % change must not publish");
    // 1'866'240: +16.6 % vs published.
    run_windows(&mut c, &cfg, t, 4);
    assert_eq!(c.bitrate_bps(), 1_866_240, "delta gate: second increase");
    expect_update(&mut c, 1_866_240, "delta gate: 16 % change publishes");
}

/// C++ `test_publish_at_target_bypasses_delta_gate`: the delta gate must
/// not apply once the adapted bitrate sits on the target. The last step
/// there (+7 %) would otherwise never be published and the encoder would
/// stay below the target for the rest of the share. Windows of 250 ms with
/// single-window reactions make the 500 ms publish rate gate visible in the
/// sequence.
#[test]
fn publish_at_target_bypasses_delta_gate() {
    let cfg = VideoSendControllerConfig {
        window_ms: 250,
        congested_windows: 1,
        clean_windows: 1,
        min_reconfigure_ms: 500,
        ..default_cfg()
    };
    let mut c = VideoSendController::new(cfg);
    expect_update(&mut c, 2_000_000, "at target: initial publish");
    c.on_enqueued(200_000);
    c.tick(T0);
    // T0 + 250 ms: congested -> 1'600'000.
    let mut t = run_windows(&mut c, &cfg, T0, 1);
    assert_eq!(c.bitrate_bps(), 1_600_000, "at target: decrease");
    expect_update(&mut c, 1_600_000, "at target: decrease publishes");
    c.on_completed(200_000);
    // T0 + 500 ms: 1'728'000, +8 % -> delta gate.
    t = run_windows(&mut c, &cfg, t, 1);
    assert_eq!(c.bitrate_bps(), 1_728_000, "at target: first increase");
    expect_no_update(
        &mut c,
        "at target: 8 % step below the delta gate must not publish",
    );
    // T0 + 750 ms: 1'866'240, +16.6 %, 500 ms since the last publish.
    t = run_windows(&mut c, &cfg, t, 1);
    assert_eq!(c.bitrate_bps(), 1_866_240, "at target: second increase");
    expect_update(&mut c, 1_866_240, "at target: 16 % step publishes");
    // T0 + 1000 ms: 2'000'000 (clamped), only 250 ms since the last
    // publish.
    t = run_windows(&mut c, &cfg, t, 1);
    assert_eq!(c.bitrate_bps(), 2_000_000, "at target: ceiling reached");
    expect_no_update(&mut c, "at target: rate gate must still hold at the target");
    // T0 + 1250 ms: rate gate satisfied -> the target is published.
    t = run_windows(&mut c, &cfg, t, 1);
    assert_eq!(
        c.bitrate_bps(),
        2_000_000,
        "at target: bitrate moved off the ceiling"
    );
    expect_update(
        &mut c,
        2_000_000,
        "at target: target must be published on the next tick after the rate gate",
    );
    run_windows(&mut c, &cfg, t, 8);
    assert_eq!(
        c.bitrate_bps(),
        2_000_000,
        "at target: went above the ceiling"
    );
    expect_no_update(&mut c, "at target: nothing to publish once at the target");
}

/// C++ `test_reset_publishes_initial`.
#[test]
fn reset_publishes_initial() {
    let mut c = VideoSendController::new(default_cfg());
    expect_update(&mut c, 2_000_000, "reset: constructor publishes the target");
    expect_no_update(&mut c, "reset: publish must be consumed once");
    c.on_enqueued(12_345);
    c.on_send_failed();
    c.reset_with(VideoSendControllerConfig {
        target_bitrate_bps: 1_500_000,
        ..default_cfg()
    });
    expect_update(&mut c, 1_500_000, "reset: publishes the new target");
    assert_eq!(
        c.outstanding_bytes(),
        12_345,
        "reset: must keep the bytes of sends still in flight"
    );
    assert!(
        !c.take_keyframe_request(),
        "reset: keyframe request not cleared"
    );
    let s = c.stats();
    assert_eq!(s.send_failures, 0, "reset: stats not cleared");
    assert_eq!(s.admission_drops, 0, "reset: stats not cleared");
    assert_eq!(s.decreases, 0, "reset: stats not cleared");
    assert_eq!(s.bitrate_bps, 1_500_000, "reset: stats not cleared");
}

/// C++ `test_reset_keeps_outstanding`: a share restart must not forget
/// bytes that are still in flight on the same connection (their
/// completions still arrive); only the disconnect-time `clear_outstanding`
/// zeroes the counter.
#[test]
fn reset_keeps_outstanding() {
    let cfg = default_cfg();
    let mut c = VideoSendController::new(cfg);
    c.on_enqueued(1000);
    c.reset_with(cfg);
    assert_eq!(
        c.outstanding_bytes(),
        1000,
        "reset(cfg): outstanding bytes must survive"
    );
    c.reset();
    assert_eq!(
        c.outstanding_bytes(),
        1000,
        "reset(): outstanding bytes must survive"
    );
    // Completions of the previous share still settle against the counter.
    c.on_completed(400);
    assert_eq!(
        c.outstanding_bytes(),
        600,
        "reset: completion after reset not matched"
    );
    c.clear_outstanding();
    assert_eq!(
        c.outstanding_bytes(),
        0,
        "clear_outstanding: counter not zeroed"
    );
    // clear_outstanding touches nothing else: the pending publish from
    // reset() is still there and the adapted bitrate is unchanged.
    assert_eq!(
        c.bitrate_bps(),
        2_000_000,
        "clear_outstanding: bitrate changed"
    );
    expect_update(&mut c, 2_000_000, "clear_outstanding: pending publish lost");
    c.on_enqueued(10);
    assert_eq!(
        c.outstanding_bytes(),
        10,
        "clear_outstanding: counter drifted afterwards"
    );
}

/// C++ `test_set_target`.
#[test]
fn set_target() {
    let cfg = default_cfg();
    let mut c = VideoSendController::new(cfg);
    let _ = c.take_bitrate_update();
    c.set_target_bitrate(1_000_000);
    assert_eq!(
        c.bitrate_bps(),
        1_000_000,
        "set_target: lowering must clamp immediately"
    );
    expect_update(&mut c, 1_000_000, "set_target: lowering forces a publish");
    c.set_target_bitrate(3_000_000);
    assert_eq!(
        c.bitrate_bps(),
        1_000_000,
        "set_target: raising must not change the bitrate"
    );
    expect_no_update(&mut c, "set_target: raising must not publish");
    // Clean windows now climb toward the new ceiling.
    c.tick(T0);
    run_windows(&mut c, &cfg, T0, 4);
    assert_eq!(
        c.bitrate_bps(),
        1_080_000,
        "set_target: increase after raising the ceiling"
    );
    // Lowering below the adaptation floor still clamps (the floor follows
    // the target).
    c.set_target_bitrate(500_000);
    assert_eq!(
        c.bitrate_bps(),
        500_000,
        "set_target: target below the floor"
    );
}

/// C++ `test_send_failure_keyframe_and_congestion`.
#[test]
fn send_failure_keyframe_and_congestion() {
    let cfg = default_cfg();
    let mut c = VideoSendController::new(cfg);
    let _ = c.take_bitrate_update();
    assert!(
        !c.take_keyframe_request(),
        "send failure: spurious keyframe request"
    );
    c.on_enqueued(1000);
    c.on_send_failed();
    assert_eq!(
        c.outstanding_bytes(),
        1000,
        "send failure: must not touch outstanding bytes"
    );
    assert!(
        c.take_keyframe_request(),
        "send failure: keyframe request missing"
    );
    assert!(
        !c.take_keyframe_request(),
        "send failure: keyframe request must be one-shot"
    );
    assert_eq!(c.stats().send_failures, 1, "send failure: counter");
    // A failure in each of two consecutive windows is congestion.
    c.tick(T0);
    let t = run_windows(&mut c, &cfg, T0, 1); // failure above landed in this window
    c.on_send_failed();
    run_windows(&mut c, &cfg, t, 1);
    assert_eq!(
        c.bitrate_bps(),
        1_600_000,
        "send failure: two failing windows must decrease"
    );
}

/// C++ `test_encoder_and_admission_drops_congest`.
#[test]
fn encoder_and_admission_drops_congest() {
    let cfg = default_cfg();
    let mut c = VideoSendController::new(cfg);
    let _ = c.take_bitrate_update();
    c.tick(T0);
    c.on_encoder_drop();
    let t = run_windows(&mut c, &cfg, T0, 1);
    // Admission drop in the second window.
    c.on_enqueued(1_000_000);
    assert!(!c.admit_frame(), "drops: admission should skip");
    c.on_completed(1_000_000);
    run_windows(&mut c, &cfg, t, 1);
    assert_eq!(
        c.bitrate_bps(),
        1_600_000,
        "drops: encoder + admission drops must decrease"
    );
}

// ---------------------------------------------------------------------------
// Not in the C++ file.
// ---------------------------------------------------------------------------

/// The defaults of `VideoSendControllerConfig` (`video_send_controller.h`).
/// The C++ tests override the two factors and `clean_windows`, so nothing
/// there pins the defaults.
#[test]
fn config_defaults() {
    let cfg = VideoSendControllerConfig::default();
    assert_eq!(cfg.target_bitrate_bps, VIDEO_DEFAULT_BITRATE);
    assert_eq!(cfg.target_bitrate_bps, 2_000_000);
    assert_eq!(cfg.min_bitrate_bps, VIDEO_ADAPT_MIN_BITRATE);
    assert_eq!(cfg.min_bitrate_bps, 800_000);
    assert_eq!(cfg.queue_budget_ms, 120);
    assert_eq!(cfg.congestion_queue_ms, 100);
    assert!((cfg.admission_drop_ratio - 0.2).abs() < f64::EPSILON);
    assert_eq!(cfg.window_ms, 500);
    assert_eq!(cfg.congested_windows, 2);
    assert_eq!(cfg.clean_windows, 2);
    assert!((cfg.decrease_factor - 0.85).abs() < f64::EPSILON);
    assert!((cfg.goodput_factor - 0.9).abs() < f64::EPSILON);
    assert!((cfg.increase_factor - 1.10).abs() < f64::EPSILON);
    assert_eq!(cfg.default_rtt_us, 50_000);
    assert_eq!(cfg.min_reconfigure_ms, 500);
    assert!((cfg.min_reconfigure_delta - 0.10).abs() < f64::EPSILON);
    assert_eq!(VideoSendController::default().bitrate_bps(), 2_000_000);
}

/// With the default factors a decrease goes to 0.85 of the bitrate, or to
/// 0.9 of the goodput of the window when that is lower
/// (`VideoSendController::tick`, `video_send_controller.cpp`).
#[test]
fn decrease_goes_below_the_goodput() {
    let cfg = VideoSendControllerConfig::default();

    // No goodput measured: the multiplicative step.
    let mut c = VideoSendController::new(cfg);
    c.on_enqueued(200_000);
    c.tick(T0);
    run_windows(&mut c, &cfg, T0, 2);
    assert_eq!(c.bitrate_bps(), 1_700_000);
    assert_eq!(c.stats().goodput_bps, 0);

    // 75'000 bytes acknowledged in the second window: 1.2 Mbps of goodput,
    // so the decrease goes to 0.9 x 1.2 Mbps = 1'080'000.
    let mut c = VideoSendController::new(cfg);
    c.on_enqueued(400_000);
    c.tick(T0);
    let t = run_windows(&mut c, &cfg, T0, 1);
    c.on_completed(75_000);
    run_windows(&mut c, &cfg, t, 1);
    assert_eq!(c.stats().goodput_bps, 1_200_000);
    assert_eq!(c.bitrate_bps(), 1_080_000);
    assert_eq!(c.stats().decreases, 1);
}

/// The base round-trip time is the minimum over two blocks of 5 s of the
/// samples: it follows a path that got longer within 5 to 10 s and ignores
/// spikes (`VideoSendController::on_connection_stats`,
/// `video_send_controller.cpp`).
#[test]
fn rtt_is_a_windowed_minimum() {
    let mut c = VideoSendController::new(default_cfg());
    assert_eq!(c.stats().rtt_us, 50_000, "the default until a sample");
    connection_stats(&mut c, T0, 30_000, 0, 0, 0);
    assert_eq!(c.stats().rtt_us, 30_000);
    // A spike does not raise the minimum.
    connection_stats(&mut c, T0 + 1_000 * MS, 90_000, 0, 0, 0);
    assert_eq!(c.stats().rtt_us, 30_000);
    // An unknown round-trip time (0) is no sample.
    connection_stats(&mut c, T0 + 2_000 * MS, 0, 0, 0, 0);
    assert_eq!(c.stats().rtt_us, 30_000);
    // The path got longer. The second block starts, the first still counts.
    connection_stats(&mut c, T0 + 5_000 * MS, 80_000, 0, 0, 0);
    assert_eq!(c.stats().rtt_us, 30_000);
    // The third block starts: the first is forgotten.
    connection_stats(&mut c, T0 + 10_000 * MS, 85_000, 0, 0, 0);
    assert_eq!(c.stats().rtt_us, 80_000);
    connection_stats(&mut c, T0 + 15_000 * MS, 85_000, 0, 0, 0);
    assert_eq!(c.stats().rtt_us, 85_000);
}

/// A configuration that makes no sense is repaired as in C++, and a target
/// of zero is ignored (`VideoSendController::reset`, `set_target_bitrate`).
#[test]
fn nonsense_configuration() {
    let cfg = VideoSendControllerConfig {
        target_bitrate_bps: 0,
        window_ms: 0,
        congested_windows: 0,
        clean_windows: 0,
        ..default_cfg()
    };
    let mut c = VideoSendController::new(cfg);
    assert_eq!(c.bitrate_bps(), 1);
    expect_update(&mut c, 1, "a target of zero becomes one bit per second");
    c.set_target_bitrate(0);
    assert_eq!(c.bitrate_bps(), 1);
    c.set_target_bitrate(3_000_000);
    // A window of 0 ms becomes 1 ms, and "after no clean window" becomes
    // "after one": the tick one millisecond later raises the bitrate, by
    // one bit per second where the factor rounds to nothing.
    c.tick(T0);
    assert_eq!(c.bitrate_bps(), 1);
    c.tick(T0 + MS);
    assert_eq!(c.bitrate_bps(), 2);
}

/// A wart of the C++, kept: `set_target_bitrate` publishes only when it has
/// to clamp the adapted bitrate. When the adapted bitrate is already below
/// the new target, an update that was published earlier and not taken yet
/// stays pending, although it is above the new target. The header promises
/// that "a lower ceiling takes effect on the next take_bitrate_update()";
/// here it takes until the next periodic publish
/// (`VideoSendController::set_target_bitrate`, `video_send_controller.cpp`).
#[test]
fn update_published_before_a_lower_target_is_still_handed_out() {
    // The configuration of `publish_rate_limit`.
    let cfg = VideoSendControllerConfig {
        window_ms: 100,
        congested_windows: 1,
        min_bitrate_bps: 100_000,
        min_reconfigure_ms: 500,
        ..default_cfg()
    };
    let mut c = VideoSendController::new(cfg);
    expect_update(&mut c, 2_000_000, "initial publish");
    c.on_enqueued(1_000_000);
    c.tick(T0);
    // +100 ms: 1'600'000 is published; the encoder has not taken it yet.
    let mut t = run_windows(&mut c, &cfg, T0, 1);
    // +200 ms: 1'280'000, held back by the rate gate.
    t = run_windows(&mut c, &cfg, t, 1);
    assert_eq!(c.bitrate_bps(), 1_280_000);

    c.set_target_bitrate(1_500_000);
    assert_eq!(c.bitrate_bps(), 1_280_000);
    expect_update(&mut c, 1_600_000, "the update above the new target");

    // +600 ms: the next periodic publish hands out the adapted bitrate.
    run_windows(&mut c, &cfg, t, 4);
    expect_update(&mut c, 524_288, "the next periodic publish");
}

/// A queue spike that drains within the window is not congestion: only a
/// standing queue is, the minimum of the window's samples. Here every
/// window sees 750 ms of queue at one tick and none at the next. The
/// expected values are those of the C++ for the same calls.
#[test]
fn queue_spike_is_not_congestion() {
    let cfg = default_cfg();
    let mut c = VideoSendController::new(cfg);
    let _ = c.take_bitrate_update();
    c.tick(T0);
    for window in 0..4 {
        let start = T0 + window * 500 * MS;
        c.on_enqueued(200_000);
        c.tick(start + 100 * MS);
        assert_eq!(c.stats().queue_delay_ms, 750, "the spike");
        c.on_completed(200_000);
        c.tick(start + 200 * MS);
        assert_eq!(c.stats().queue_delay_ms, 0, "drained");
        c.tick(start + 500 * MS);
        assert_eq!(c.bitrate_bps(), 2_000_000, "window {window}");
        assert_eq!(c.stats().goodput_bps, 3_200_000, "window {window}");
    }
    assert_eq!(c.stats().decreases, 0);
    expect_no_update(&mut c, "nothing changed");
}

/// The configuration a share runs with: the defaults, at `target`.
fn share_cfg(target: u32) -> VideoSendControllerConfig {
    VideoSendControllerConfig {
        target_bitrate_bps: target,
        ..VideoSendControllerConfig::default()
    }
}

/// One window of a clean link at 60 frames per second: every frame of the
/// current bitrate is handed over and has left before the window ends.
/// Returns the time of the tick.
fn clean_window(c: &mut VideoSendController, cfg: &VideoSendControllerConfig, t: i64) -> i64 {
    let frames = 60 * cfg.window_ms / 1000;
    let frame = (c.bitrate_bps() / 8 / 60) as usize;
    for _ in 0..frames {
        assert!(c.admit_frame(), "a clean link turned a frame away");
        c.on_enqueued(frame);
        c.on_completed(frame);
    }
    let t = t + i64::from(cfg.window_ms) * MS;
    c.tick(t);
    t
}

/// How many seconds of a clean link the controller needs to be back at
/// its target.
fn seconds_to_target(c: &mut VideoSendController, cfg: &VideoSendControllerConfig, t: i64) -> f64 {
    let mut now = t;
    // Bounded: two minutes.
    for _ in 0..120_000 / cfg.window_ms {
        if c.bitrate_bps() == cfg.target_bitrate_bps {
            break;
        }
        now = clean_window(c, cfg, now);
    }
    assert_eq!(c.bitrate_bps(), cfg.target_bitrate_bps, "never back");
    (now - t) as f64 / 1e6
}

/// Not in the C++. A share on a clean link encodes at the bitrate it was
/// given from its first frame, and stays there: there is no ramp-up. The
/// owner's 5.8 Mbit/s of 20 asked for was not the controller's (the roles
/// allowed 8, and the encoder spent three quarters of that).
#[test]
fn a_share_starts_at_its_bitrate_and_stays_there_on_a_clean_link() {
    for target in [8_000_000, 20_000_000] {
        let cfg = share_cfg(target);
        let mut c = VideoSendController::new(cfg);
        expect_update(&mut c, target, "the first bitrate is the target");
        c.tick(T0);
        let mut t = T0;
        // Thirty seconds.
        for _ in 0..30_000 / cfg.window_ms {
            t = clean_window(&mut c, &cfg, t);
            assert_eq!(c.bitrate_bps(), target);
        }
        assert_eq!(c.stats().decreases, 0);
        assert_eq!(c.stats().admission_drops, 0);
        expect_no_update(&mut c, "nothing changed");
    }
}

/// Not in the C++. How long a clean link needs to bring the bitrate back:
/// two seconds after one step down, and from the floor ten per cent a
/// second, which is 25 seconds to 8 Mbit/s and 34 to 20. A ceiling that is
/// raised while a share runs (the roles, the slider) is reached at the
/// same pace: ten seconds from 8 to 20 Mbit/s.
#[test]
fn a_clean_link_brings_the_bitrate_back_within_bounds() {
    // One step down.
    let cfg = share_cfg(8_000_000);
    let mut c = VideoSendController::new(cfg);
    // The queue stands from before the first window.
    c.on_enqueued(4_000_000);
    c.tick(T0);
    let t = run_windows(&mut c, &cfg, T0, cfg.congested_windows);
    assert_eq!(c.stats().decreases, 1);
    assert!(c.bitrate_bps() < 8_000_000);
    c.on_completed(4_000_000);
    let seconds = seconds_to_target(&mut c, &cfg, t);
    assert!(seconds <= 2.0, "one step down: {seconds} s");

    // From the floor.
    for (target, bound) in [(8_000_000, 25.0), (20_000_000, 34.0)] {
        let cfg = share_cfg(target);
        let mut c = VideoSendController::new(cfg);
        c.on_enqueued(40_000_000);
        c.tick(T0);
        let mut t = T0;
        // Bounded: a minute of a standing queue.
        for _ in 0..60_000 / cfg.window_ms {
            t = run_windows(&mut c, &cfg, t, 1);
        }
        assert_eq!(c.bitrate_bps(), VIDEO_ADAPT_MIN_BITRATE, "the floor");
        c.on_completed(40_000_000);
        let seconds = seconds_to_target(&mut c, &cfg, t);
        assert!(seconds <= bound, "from the floor to {target}: {seconds} s");
        assert!(seconds >= bound - 3.0, "the bound is stale: {seconds} s");
    }

    // A ceiling raised while the share runs.
    let cfg = share_cfg(8_000_000);
    let mut c = VideoSendController::new(cfg);
    c.tick(T0);
    c.set_target_bitrate(20_000_000);
    assert_eq!(c.bitrate_bps(), 8_000_000, "raising widens the room only");
    let raised = share_cfg(20_000_000);
    let seconds = seconds_to_target(&mut c, &raised, T0);
    assert!(seconds <= 10.0, "from 8 to 20 Mbit/s: {seconds} s");
}
