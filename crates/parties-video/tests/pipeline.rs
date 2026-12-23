//! End to end: a synthetic source, the send pipeline with the software
//! encoders, an in-memory link, the receive pipeline with the software
//! decoders. Every picture shown is checked against what was sent (the
//! source draws its index into the picture).
//!
//! These run in real time and in parallel with each other, in debug
//! builds, on machines that may be busy with anything else: a thread of
//! a pipeline may run late, and every picture after it. So a test runs
//! until it has seen what it needs, not for a time ([`LIMIT`] bounds the
//! wait), and judges what the pipelines did by their own counters and by
//! the stamps the pictures carry: when the sender captured each one, in
//! what order it was sent. A bound on time is a lower bound from a moment
//! known to come before; an upper bound is the wait. The numbers they
//! print (`--nocapture`) are the measurements.

mod support;

use std::sync::Arc;
use std::time::Duration;

use parties_encdec::{Backend, Codec, CodecSet};
use parties_proto::ids::TrackId;
use parties_video::clock::{now_us, wire_ms};
use parties_video::keyframe::KEYFRAME_COOLDOWN_US;
use parties_video::refusal::{REFUSAL_HOLD_MAX_US, REFUSAL_HOLD_US};
use parties_video::sizing::Scale;
use parties_video::{ReceiveDrop, SendDrop};
use support::doubles::{
    DoubleCounters, FailingDecoderFactory, FailingEncoderFactory, Failure, Rav1eEncoderFactory,
};
use support::{
    LinkConfig, LossMode, RefusedFrame, Session, Shown, Summary, codecs_with, collecting_receive,
    h264_send, software_codecs, summarize,
};

const SIZE: (u32, u32) = (320, 180);
const PSNR_FLOOR_DB: f64 = 30.0;
/// How long a test may take on a busy machine to see what it needs.
const LIMIT: Duration = Duration::from_secs(60);

/// From the capture of `earlier` to that of `later`, in microseconds, on
/// the sender's clock.
fn captured_apart_us(earlier: &Shown, later: &Shown) -> i64 {
    i64::from(
        later
            .capture_ms
            .wrapping_sub(earlier.capture_ms)
            .cast_signed(),
    ) * 1000
}

/// Whether `shown` was captured at or after `at_us` (on the sender's
/// clock, [`now_us`]).
fn captured_since(shown: &Shown, at_us: i64) -> bool {
    shown.capture_ms.wrapping_sub(wire_ms(at_us)).cast_signed() >= 0
}

/// The middle of the times between the captures of the pictures of
/// `shown` that follow each other, in microseconds: the frame rate the
/// sender's pacer let through, on the sender's clock.
fn median_spacing_us(shown: &[&Shown]) -> i64 {
    let mut spacings: Vec<i64> = shown
        .windows(2)
        .map(|pair| captured_apart_us(pair[0], pair[1]))
        .collect();
    assert!(!spacings.is_empty(), "pictures were shown");
    spacings.sort_unstable();
    spacings[spacings.len() / 2]
}

/// The pacer lets through no more than `fps` frames a second: the
/// pictures are captured an interval apart, less the quarter of one the
/// pacer allows a frame to come early (`parties_video::pacing`).
fn assert_paced(shown: &[&Shown], fps: u32, what: &str) {
    let interval = 1_000_000 / i64::from(fps);
    let spacing = median_spacing_us(shown);
    println!("{what}: pictures captured {spacing} us apart (median)");
    assert!(
        spacing >= interval - interval / 4,
        "{what}: pictures captured {spacing} us apart, faster than {fps} a second"
    );
}

/// The first run of `count` pictures in a row of `shown` that came in
/// time: their mean latency below 150 ms, and 95 in 100 below 300 ms. A
/// machine that keeps the debug codecs from running in time makes a run
/// late, which says nothing of the pipeline; the next run is looked at.
fn run_in_time(shown: &[Shown], count: usize) -> Option<Summary> {
    shown
        .chunks_exact(count)
        .map(summarize)
        .find(|run| run.mean_latency_us < 150_000 && run.p95_latency_us < 300_000)
}

fn assert_in_order(shown: &[Shown]) {
    for pair in shown.windows(2) {
        assert!(
            pair[1].frame_seq > pair[0].frame_seq,
            "pictures are shown in order: {} then {}",
            pair[0].frame_seq,
            pair[1].frame_seq
        );
    }
}

fn assert_quality(shown: &[Shown], what: &str) {
    for s in shown {
        let db = s
            .psnr_db
            .unwrap_or_else(|| panic!("{what}: picture {} carries its index", s.frame_seq));
        assert!(
            db >= PSNR_FLOOR_DB,
            "{what}: picture {} (index {:?}) at {db:.1} dB",
            s.frame_seq,
            s.index
        );
    }
}

fn round_trip(fps: u32, source_fps: u32, track: u32) {
    let link = LinkConfig {
        jitter_us: 3_000,
        ..LinkConfig::clean(7, 10_000)
    };
    let mut session = Session::start(
        h264_send(TrackId(track), fps, 1_500_000),
        software_codecs(),
        collecting_receive(TrackId(track)),
        software_codecs(),
        link,
        SIZE,
        source_fps,
    );
    // Two seconds of pictures at the rate, of which a second's in a row
    // came in time.
    let count = 2 * fps as usize;
    let run = fps as usize;
    let reached = session.run_until(LIMIT, |shown| {
        shown.len() >= count && run_in_time(shown, run).is_some()
    });
    let send = session.send.stats();
    let receive = session.receive.stats();
    let link_stats = session.link.stats();
    let shown = session.stop();

    let summary = summarize(&shown);
    println!(
        "{fps} fps: shown {}, PSNR min {:.1} mean {:.1} dB, latency mean {} p95 {} max {} us, \
         encode {} us, decode {} us, playout delay {} us, sent {:.0} fps {:.0} bps",
        summary.count,
        summary.min_psnr,
        summary.mean_psnr,
        summary.mean_latency_us,
        summary.p95_latency_us,
        summary.max_latency_us,
        send.encode_mean_us,
        receive.decode_mean_us,
        receive.router.playout_delay_us,
        send.fps_sent,
        send.bitrate_sent_bps,
    );
    println!("{fps} fps: send {send:?}");
    println!("{fps} fps: receive {receive:?}");
    println!("{fps} fps: link {link_stats:?}");

    assert!(
        reached,
        "{} shown, none of {run} in a row in time",
        summary.count
    );
    let in_time = run_in_time(&shown, run).expect("a run in time");
    println!(
        "{fps} fps: a run in time: latency mean {} p95 {} max {} us",
        in_time.mean_latency_us, in_time.p95_latency_us, in_time.max_latency_us
    );
    assert_eq!(send.encoder.map(|e| e.codec), Some(Codec::H264));
    assert!(!send.software_fallback);
    let all: Vec<&Shown> = shown.iter().collect();
    assert_paced(&all, fps, &format!("{fps} fps"));
    assert_in_order(&shown);
    assert_quality(&shown, &format!("{fps} fps"));
    assert_eq!(receive.drops.get(ReceiveDrop::DecodeFailed), 0);
    assert_eq!(receive.drops.get(ReceiveDrop::Discontinuity), 0);
    assert_eq!(send.drops.get(SendDrop::EncodeFailed), 0);
    assert_eq!(receive.decoders_created, 1);
    assert_eq!(send.encoders_created, 1);
}

#[test]
fn thirty_fps_round_trip() {
    round_trip(30, 60, 1);
}

#[test]
fn sixty_fps_round_trip() {
    round_trip(60, 60, 2);
}

#[test]
fn silent_loss_asks_for_a_keyframe_and_recovers() {
    let track = TrackId(3);
    let link = LinkConfig {
        loss: 0.05,
        ..LinkConfig::clean(11, 10_000)
    };
    let mut session = Session::start(
        h264_send(track, 30, 1_500_000),
        software_codecs(),
        collecting_receive(track),
        software_codecs(),
        link,
        SIZE,
        60,
    );
    // The link loses frames, and the receiver asks for keyframes.
    let lossy = session.run_until_with(LIMIT, |session| {
        session.shown().len() >= 45 && session.link.stats().lost > 0 && session.relay.count() > 0
    });
    assert!(lossy, "{} shown during the loss", session.shown().len());
    let lossy_until = now_us();
    session.link.set_loss(0.0);
    let requests_during_loss = session.relay.count();
    // The last request may wait for its backoff; then a keyframe, then
    // clean frames: a second of them, after a second for the backoff.
    let recovered_after = lossy_until + 1_000_000;
    let recovered = session.run_until(LIMIT, |shown| {
        shown
            .iter()
            .filter(|s| s.decoded_at_us > recovered_after)
            .count()
            >= 30
    });
    let send = session.send.stats();
    let receive = session.receive.stats();
    let link_stats = session.link.stats();
    let relay = session.relay.count();
    let shown = session.stop();
    println!("loss: link {link_stats:?}, requests {relay}");
    println!("loss: send {send:?}");
    println!("loss: receive {receive:?}");

    assert!(link_stats.lost > 0, "the link lost frames");
    assert!(requests_during_loss > 0, "the receiver asked for keyframes");
    assert!(
        send.keyframes_sent >= 2,
        "the sender answered: {} keyframes",
        send.keyframes_sent
    );
    assert!(send.keyframe_requests > 0);
    // Nothing broken was shown, during the loss or after.
    assert_in_order(&shown);
    assert_quality(&shown, "loss");
    // The stream recovered: a second of pictures after the loss ended.
    assert!(
        recovered,
        "{} pictures after the loss",
        shown
            .iter()
            .filter(|s| s.decoded_at_us > recovered_after)
            .count()
    );
    assert_eq!(receive.drops.get(ReceiveDrop::DecodeFailed), 0);
}

#[test]
fn reset_streams_make_the_sender_send_a_keyframe() {
    let track = TrackId(4);
    let link = LinkConfig {
        loss: 0.05,
        loss_mode: LossMode::Reset,
        ..LinkConfig::clean(13, 10_000)
    };
    let mut session = Session::start(
        h264_send(track, 30, 1_500_000),
        software_codecs(),
        collecting_receive(track),
        software_codecs(),
        link,
        SIZE,
        60,
    );
    let reset = session.run_until_with(LIMIT, |session| {
        let send = session.send.stats();
        session.shown().len() >= 60
            && send.drops.get(SendDrop::SendFailed) > 0
            && send.keyframes_sent >= 2
    });
    let send = session.send.stats();
    let link_stats = session.link.stats();
    let shown = session.stop();
    println!("reset: link {link_stats:?}, send {send:?}");

    assert!(reset, "{} shown", shown.len());
    assert!(link_stats.lost > 0);
    assert!(
        send.drops.get(SendDrop::SendFailed) > 0,
        "the sender learned of the failures"
    );
    assert!(send.keyframes_sent >= 2);
    assert_in_order(&shown);
    assert_quality(&shown, "reset");
    assert!(shown.len() >= 60, "{} shown", shown.len());
}

#[test]
fn reordering_and_jitter_are_absorbed() {
    let track = TrackId(5);
    let link = LinkConfig {
        jitter_us: 15_000,
        reorder: 0.1,
        reorder_us: 25_000,
        ..LinkConfig::clean(17, 10_000)
    };
    let mut session = Session::start(
        h264_send(track, 30, 1_500_000),
        software_codecs(),
        collecting_receive(track),
        software_codecs(),
        link,
        SIZE,
        60,
    );
    session.run_until_with(LIMIT, |session| {
        session.shown().len() >= 70 && session.link.stats().reordered > 0
    });
    let receive = session.receive.stats();
    let link_stats = session.link.stats();
    let shown = session.stop();
    println!("reorder: link {link_stats:?}, receive {receive:?}");

    assert!(link_stats.reordered > 0);
    assert_in_order(&shown);
    assert_quality(&shown, "reorder");
    assert!(shown.len() >= 70, "{} shown", shown.len());
    assert_eq!(receive.drops.get(ReceiveDrop::Discontinuity), 0);
}

#[test]
fn a_throttled_link_lowers_the_rate_and_bounds_what_is_outstanding() {
    let track = TrackId(6);
    let mut config = h264_send(track, 30, 2_000_000);
    config.min_bitrate_bps = 200_000;
    // A textured picture, so that the encoder spends what it is given.
    let mut session = Session::start_detailed(
        config,
        software_codecs(),
        collecting_receive(track),
        software_codecs(),
        LinkConfig::clean(19, 10_000),
        (640, 360),
        60,
        16,
    );
    // The stream runs at its frame rate before the link is throttled: a
    // busy machine may take longer to render the texture at the start.
    assert!(session.run_until_with(LIMIT, |session| {
        let stats = session.send.stats();
        stats.frames_sent >= 90 && stats.fps_sent >= 24.0
    }));
    let before = session.send.stats();
    let sent_bps = before.bitrate_sent_bps.max(1.0);
    // Well below what the encoder makes.
    let throttle = (sent_bps * 0.5) as u64;
    session.link.set_bandwidth(Some(throttle));
    let throttled_at = now_us();
    session.run_for(Duration::from_secs(8));
    // It goes up and down around the link: no single moment has to be low.
    let came_down = session.run_until_with(LIMIT, |session| {
        f64::from(session.send.stats().controller.bitrate_bps) < throttle as f64 * 1.5
    });
    let after = session.send.stats();
    let link_stats = session.link.stats();
    let shown = session.stop();
    println!(
        "throttle: {sent_bps:.0} bps before, link at {throttle} bps; controller {} -> {} bps, \
         sent {:.0} bps, peak outstanding {} B, link queue max {} us",
        before.controller.bitrate_bps,
        after.controller.bitrate_bps,
        after.bitrate_sent_bps,
        after.peak_outstanding_bytes,
        link_stats.max_queue_us
    );
    println!("throttle: before {before:?}, after {after:?}");

    assert!(
        sent_bps > 400_000.0,
        "the texture makes the encoder spend: {sent_bps:.0} bps"
    );
    assert!(
        after.controller.decreases > 0,
        "the controller lowered the bitrate"
    );
    let rate = after.controller.bitrate_bps;
    assert!(came_down, "still {rate} bps for a link of {throttle}");
    // What is outstanding stays within about a second of the throttled
    // link: admission skips frames instead of queueing them.
    let bound = i64::try_from(throttle / 8).unwrap() + 64_000;
    assert!(
        after.peak_outstanding_bytes <= bound.max(before.peak_outstanding_bytes),
        "peak outstanding {} B, bound {bound} B",
        after.peak_outstanding_bytes
    );
    assert!(
        link_stats.max_queue_us < 1_500_000,
        "the link queue stayed short: {} us",
        link_stats.max_queue_us
    );
    // Pictures still arrive, and recent ones are recent.
    let late: Vec<&Shown> = shown
        .iter()
        .filter(|s| s.decoded_at_us > throttled_at + 4_000_000)
        .collect();
    assert!(
        late.len() >= 10,
        "{} pictures after the throttle",
        late.len()
    );
    let summary = summarize(late.iter().copied());
    println!(
        "throttle: {} pictures in the last four seconds, latency mean {} us, PSNR mean {:.1} dB",
        late.len(),
        summary.mean_latency_us,
        summary.mean_psnr
    );
    assert!(
        summary.mean_latency_us < 1_000_000,
        "latency under the throttle {} us",
        summary.mean_latency_us
    );
    assert_in_order(&shown);
    assert!(
        shown.iter().all(|s| s.index.is_some()),
        "every picture is whole"
    );
}
#[test]
fn a_resolution_change_mid_stream() {
    let track = TrackId(7);
    let mut session = Session::start(
        h264_send(track, 30, 1_500_000),
        software_codecs(),
        collecting_receive(track),
        software_codecs(),
        LinkConfig::clean(23, 10_000),
        SIZE,
        60,
    );
    let of_size = |shown: &[Shown], size: (u32, u32)| {
        shown.iter().filter(|s| (s.width, s.height) == size).count()
    };
    let first = session.run_until(LIMIT, |shown| of_size(shown, (320, 180)) >= 20);
    // The captured size changes (a window resized)...
    session.set_source_size(256, 192);
    let second = session.run_until(LIMIT, |shown| of_size(shown, (256, 192)) >= 20);
    // ...and then the scale setting.
    session.send.set_scale(Scale::Half, None);
    let third = session.run_until(LIMIT, |shown| of_size(shown, (128, 96)) >= 20);
    let send = session.send.stats();
    let receive = session.receive.stats();
    let shown = session.stop();
    println!("resize: send {send:?}");
    println!("resize: receive {receive:?}");

    assert!(first && second && third, "{first} {second} {third}");
    // In the order they were sent, the pictures are of the first size,
    // then of the second, then of the third, and of no other.
    let mut sizes: Vec<(u32, u32)> = shown.iter().map(|s| (s.width, s.height)).collect();
    sizes.dedup();
    assert_eq!(sizes, [(320, 180), (256, 192), (128, 96)]);
    assert!(send.encoders_created >= 3);
    assert!(receive.decoders_created >= 3);
    assert_in_order(&shown);
    assert_quality(&shown, "resize");
}

#[test]
fn a_frame_rate_change_mid_stream() {
    let track = TrackId(8);
    let mut session = Session::start(
        h264_send(track, 30, 1_500_000),
        software_codecs(),
        collecting_receive(track),
        software_codecs(),
        LinkConfig::clean(29, 10_000),
        SIZE,
        60,
    );
    assert!(session.run_until(LIMIT, |shown| shown.len() >= 30));
    session.send.set_frame_rate(10);
    let changed_at = now_us();
    // What was captured from a fifth of a second after the change on is
    // at the new rate: the pacer's deadline that was set stays.
    let settled_at = changed_at + 200_000;
    let after = |shown: &[Shown]| {
        shown
            .iter()
            .filter(|s| captured_since(s, settled_at))
            .count()
    };
    assert!(session.run_until(LIMIT, |shown| after(shown) >= 20));
    let send = session.send.stats();
    let shown = session.stop();
    println!("fps change: send {send:?}");

    // The rates, as the sender captured what it sent: a 30th of a second
    // apart before the change, a tenth after it.
    let before: Vec<&Shown> = shown
        .iter()
        .filter(|s| !captured_since(s, changed_at))
        .collect();
    let after: Vec<&Shown> = shown
        .iter()
        .filter(|s| captured_since(s, settled_at))
        .collect();
    let before_us = median_spacing_us(&before);
    println!(
        "fps change: {} pictures before, {before_us} us apart (median); {} after",
        before.len(),
        after.len()
    );
    assert!(before_us <= 50_000, "{before_us} us apart at 30 fps");
    assert_paced(&after, 10, "fps change, after");
    assert_eq!(send.target_fps, 10);
    assert!(send.encoders_created >= 2, "the encoder is made anew");
    assert_in_order(&shown);
    assert_quality(&shown, "fps change");
}

fn encoder_fallback(failure: Failure, track: u32) {
    let counters = Arc::new(DoubleCounters::default());
    let codecs = codecs_with(|registry| {
        registry
            .register_encoder(Box::new(FailingEncoderFactory {
                failure,
                counters: Arc::clone(&counters),
            }))
            .expect("NVENC is in the chain");
    });
    let mut session = Session::start(
        h264_send(TrackId(track), 30, 1_500_000),
        codecs,
        collecting_receive(TrackId(track)),
        software_codecs(),
        LinkConfig::clean(31, 10_000),
        SIZE,
        60,
    );
    session.run_until_with(LIMIT, |session| {
        let shown = session.shown();
        shown.len() >= 60
            && shown.iter().any(|s| s.frame_seq > 60)
            && session.send.stats().software_fallback
    });
    let send = session.send.stats();
    let shown = session.stop();
    println!("encoder {failure:?}: send {send:?}");

    assert!(counters.failures() > 0, "the double failed");
    assert!(send.software_fallback);
    let encoder = send.encoder.expect("an encoder");
    assert_eq!(encoder.backend, Backend::OpenH264);
    assert!(send.drops.get(SendDrop::EncodeFailed) > 0);
    // The sequence went on across encoders: no reset, so the viewer saw
    // it in order, and it kept showing pictures after the switch.
    assert_in_order(&shown);
    assert_quality(&shown, "encoder fallback");
    assert!(shown.len() >= 60, "{} shown", shown.len());
    assert!(
        shown.iter().any(|s| s.frame_seq > 60),
        "the stream went on after the failure"
    );
}

#[test]
fn an_encoder_that_loses_its_device_falls_back_to_software() {
    encoder_fallback(Failure::DeviceLostAfter(20), 9);
}

#[test]
fn an_encoder_that_keeps_failing_falls_back_to_software() {
    encoder_fallback(Failure::BackendErrorsAfter(20), 10);
}

fn decoder_fallback(failure: Failure, track: u32) -> (parties_video::ReceiveStats, Vec<Shown>) {
    let counters = Arc::new(DoubleCounters::default());
    let codecs = codecs_with(|registry| {
        registry
            .register_decoder(Box::new(FailingDecoderFactory {
                failure,
                counters: Arc::clone(&counters),
            }))
            .expect("NVDEC is in the chain");
    });
    let mut session = Session::start(
        h264_send(TrackId(track), 30, 1_500_000),
        software_codecs(),
        collecting_receive(TrackId(track)),
        codecs,
        LinkConfig::clean(37, 10_000),
        SIZE,
        60,
    );
    // The double fails after its twentieth frame; the receiver asks for a
    // keyframe, makes a decoder anew, and the stream goes on.
    session.run_until_with(LIMIT, |session| {
        let receive = session.receive.stats();
        session.shown().iter().any(|s| s.frame_seq > 60)
            && receive.drops.get(ReceiveDrop::DecodeFailed) > 0
            && receive.decoders_created >= 2
            && session.send.stats().keyframe_requests > 0
    });
    let receive = session.receive.stats();
    let send = session.send.stats();
    let shown = session.stop();
    println!("decoder {failure:?}: receive {receive:?}");
    println!("decoder {failure:?}: send {send:?}");
    assert!(counters.failures() > 0, "the double failed");
    assert!(receive.drops.get(ReceiveDrop::DecodeFailed) > 0);
    assert!(
        send.keyframe_requests > 0,
        "the receiver asked for a keyframe"
    );
    assert_in_order(&shown);
    assert_quality(&shown, "decoder fallback");
    assert!(
        shown.iter().any(|s| s.frame_seq > 60),
        "the stream went on after the failure"
    );
    (receive, shown)
}

#[test]
fn a_decoder_that_loses_its_device_is_replaced_without_hardware() {
    let (receive, _) = decoder_fallback(Failure::DeviceLostAfter(20), 11);
    assert!(receive.hardware_disabled);
    assert_eq!(receive.decoder.map(|d| d.backend), Some(Backend::OpenH264));
    assert!(receive.decoders_created >= 2);
}

#[test]
fn a_decoder_error_recovers_at_a_keyframe() {
    // A corrupt-stream error keeps the hardware allowed: the double is made
    // again, and fails again on every frame after its twentieth, so the
    // stream keeps recovering at keyframes.
    let (receive, _) = decoder_fallback(Failure::BackendErrorsAfter(20), 12);
    assert!(!receive.hardware_disabled);
    assert!(receive.decoders_created >= 2);
}

#[test]
fn two_streams_at_once() {
    let start = |track: u32, size: (u32, u32), seed: u64| {
        Session::start(
            h264_send(TrackId(track), 30, 1_000_000),
            software_codecs(),
            collecting_receive(TrackId(track)),
            software_codecs(),
            LinkConfig::clean(seed, 10_000),
            size,
            60,
        )
    };
    let mut first = start(13, SIZE, 41);
    let mut second = start(14, (256, 144), 43);
    let end = std::time::Instant::now() + LIMIT;
    while (first.shown().len() < 60 || second.shown().len() < 60) && std::time::Instant::now() < end
    {
        first.run_for(Duration::from_millis(50));
        second.run_for(Duration::from_millis(50));
    }
    let first = first.stop();
    let second = second.stop();
    for (shown, size, what) in [(&first, SIZE, "first"), (&second, (256, 144), "second")] {
        assert!(shown.len() >= 60, "{what}: {} shown", shown.len());
        assert!(shown.iter().all(|s| (s.width, s.height) == size), "{what}");
        assert_in_order(shown);
        assert_quality(shown, what);
    }
}

#[test]
fn av1_round_trip_with_a_software_encoder() {
    let track = TrackId(15);
    let codecs = codecs_with(|registry| {
        registry
            .register_encoder(Box::new(Rav1eEncoderFactory))
            .expect("AMF is in the chain");
    });
    // rav1e is slow in a debug build (a quarter of a second per small
    // picture, and more on a busy machine): a low rate and a small
    // picture, and the time ten pictures take, not a time of the test's.
    let mut config = h264_send(track, 5, 1_000_000);
    config.preferred_codec = Codec::Av1;
    config.allowed_codecs = CodecSet::ALL;
    let mut session = Session::start(
        config,
        codecs,
        collecting_receive(track),
        software_codecs(),
        LinkConfig::clean(47, 10_000),
        (128, 64),
        30,
    );
    session.run_until(Duration::from_secs(60), |shown| shown.len() >= 10);
    let send = session.send.stats();
    let receive = session.receive.stats();
    let shown = session.stop();
    println!("av1: send {send:?}");
    println!("av1: receive {receive:?}");

    assert_eq!(send.encoder.map(|e| e.codec), Some(Codec::Av1));
    assert_eq!(
        receive.decoder.map(|d| d.backend),
        Some(Backend::SoftwareAv1)
    );
    assert!(shown.len() >= 10, "{} shown", shown.len());
    assert_in_order(&shown);
    assert_quality(&shown, "av1");
}

#[test]
fn keyframe_requests_are_coalesced_at_the_sender() {
    let track = TrackId(16);
    let mut session = Session::start(
        h264_send(track, 30, 1_000_000),
        software_codecs(),
        collecting_receive(track),
        software_codecs(),
        LinkConfig::clean(53, 5_000),
        SIZE,
        60,
    );
    // The stream runs: its first keyframe was sent.
    assert!(session.run_until(LIMIT, |shown| !shown.is_empty()));
    // A storm: fifty viewers asking at once, twice, a cooldown apart.
    let storm = |session: &Session| {
        let from = now_us();
        for _ in 0..50 {
            let _ = session.send.request_keyframe();
        }
        let lasted = now_us() - from;
        // What the test is about: the requests of one storm come within a
        // cooldown.
        assert!(lasted < KEYFRAME_COOLDOWN_US, "a storm took {lasted} us");
        from
    };
    let keyframes =
        |count: u64| move |session: &Session| session.send.stats().keyframes_sent >= count;
    let first = storm(&session);
    assert!(session.run_until_with(LIMIT, keyframes(2)));
    while now_us() < first + KEYFRAME_COOLDOWN_US + 100_000 {
        session.run_for(Duration::from_millis(20));
    }
    storm(&session);
    assert!(session.run_until_with(LIMIT, keyframes(3)));
    // And no other keyframe: half a second of pictures more.
    let seen = session.shown().len();
    assert!(session.run_until(LIMIT, |shown| shown.len() >= seen + 15));
    let send = session.send.stats();
    let receive = session.receive.stats();
    let from_receiver = session.relay.count();
    let _ = session.stop();
    println!("storm: {send:?}, {from_receiver} from the receiver, receive {receive:?}");
    // A clean stream needs no request of the receiver's own, unless the
    // machine kept its decoder from keeping up and it threw a stale
    // backlog away: each such request comes on top of the storms.
    let resynced = receive.drops.get(ReceiveDrop::BacklogFlushed)
        + receive.drops.get(ReceiveDrop::Discontinuity)
        + receive.drops.get(ReceiveDrop::DecodeQueueFull);
    assert!(
        from_receiver == 0 || resynced > 0,
        "a clean stream needs no request: {from_receiver} with nothing thrown away"
    );
    assert_eq!(send.keyframe_requests, 100 + from_receiver);
    // Each storm is one keyframe: of its fifty requests, forty-nine are
    // coalesced. A request of the receiver's is either coalesced too or
    // one keyframe more.
    let accepted = send.keyframe_requests - send.keyframe_requests_coalesced;
    assert!(
        (2..=2 + from_receiver).contains(&accepted),
        "{accepted} requests accepted of {}",
        send.keyframe_requests
    );
    // The first keyframe, then one per accepted request.
    assert_eq!(send.keyframes_sent, 1 + accepted);
}

/// Runs `session` until it shows pictures, and the sender's statistics
/// say so: the first keyframe left.
fn until_running(session: &mut Session) {
    assert!(session.run_until_with(LIMIT, |session| {
        session.shown().len() >= 10 && session.send.stats().frames_sent >= 10
    }));
}

/// What is shown of the frames after `refused`, the first frame the far
/// end refused.
fn shown_after<'a>(shown: &'a [Shown], refused: &RefusedFrame) -> impl Iterator<Item = &'a Shown> {
    shown
        .iter()
        .filter(move |s| s.frame_seq.wrapping_sub(refused.frame_seq).cast_signed() > 0)
}

/// What one refusal leaves, however the sender heard of it: the refused
/// frames are the one that was refused and those that were on their way
/// when the pipeline began to hold; nothing was sent during the hold; the
/// viewer goes on from the keyframe after it, without asking for one.
fn assert_one_refusal(refused: &[RefusedFrame], shown: &[Shown], held_from_us: i64, what: &str) {
    let first = *refused.first().expect("a frame was refused");
    let last = *refused.last().expect("a frame was refused");
    assert!(
        refused.iter().all(|frame| frame.sent_us <= held_from_us),
        "{what}: every refused frame left before the hold: {refused:?}, the hold from {held_from_us}"
    );
    assert!(
        refused
            .windows(2)
            .all(|pair| pair[1].frame_seq == pair[0].frame_seq.wrapping_add(1)),
        "{what}: the refused frames follow each other: {refused:?}"
    );
    let resumed = shown_after(shown, &first)
        .next()
        .expect("pictures after the hold");
    assert!(
        resumed.keyframe,
        "{what}: the stream resumes at the keyframe: {resumed:?} after {refused:?}"
    );
    assert_eq!(
        resumed.frame_seq,
        last.frame_seq.wrapping_add(1),
        "{what}: nothing was sent during the hold"
    );
    // The viewer froze for the hold at least: the keyframe was made a
    // hold after the pipeline began to hold.
    assert!(
        resumed.decoded_at_us >= held_from_us + REFUSAL_HOLD_US,
        "{what}: pictures again {} us after the hold began",
        resumed.decoded_at_us - held_from_us
    );
}

#[test]
fn a_refused_frame_is_answered_with_a_hold_and_one_keyframe() {
    let track = TrackId(17);
    let mut session = Session::start(
        h264_send(track, 30, 1_000_000),
        software_codecs(),
        collecting_receive(track),
        software_codecs(),
        LinkConfig::clean(59, 10_000),
        SIZE,
        60,
    );
    until_running(&mut session);
    let before = session.send.stats();
    assert_eq!(before.keyframes_sent, 1);
    assert_eq!(before.refusal_episodes, 0);

    // The far end refuses a frame for a limit. Its budget is spent for
    // 300 ms: a keyframe sent at once, as after a lost frame, would be
    // refused as well.
    session.link.refuse_next(300_000);
    assert!(
        session.run_until_with(LIMIT, |session| session.send.stats().holding),
        "the pipeline holds"
    );
    assert_eq!(session.send.refusal_episodes(), 1);
    let held_from = session.send.refusal_episode_us();
    // Then it goes on: forty pictures after the refused frame.
    let after = |session: &Session| {
        session.link.refused().first().is_some_and(|first| {
            shown_after(session.shown(), first).count() >= 40 && !session.send.stats().holding
        })
    };
    assert!(session.run_until_with(LIMIT, after));

    let send = session.send.stats();
    let link_stats = session.link.stats();
    let requests = session.relay.count();
    let refused = session.link.refused();
    println!("refused: link {link_stats:?}, {requests} requests");
    println!("refused: send {send:?}");
    let shown = session.stop();

    // The frame that was refused and the ones that were on their way
    // behind it: all of them one episode, answered with one keyframe that
    // the far end let pass.
    assert_eq!(refused.len() as u64, link_stats.refused);
    assert_eq!(link_stats.refused_keyframes, 0, "no keyframe was wasted");
    assert_eq!(send.drops.get(SendDrop::Refused), link_stats.refused);
    assert_eq!(send.refusal_episodes, 1);
    assert_eq!(send.keyframes_sent, 2, "one keyframe for the refusal");
    assert!(!send.holding);
    // Frames were held, not encoded, during the hold: at most a second of
    // them at 30 frames a second.
    let held = send.drops.get(SendDrop::LimitHold);
    assert!((1..=34).contains(&held), "{held} frames were held");
    // It is not the path's doing: no failure, no congestion, no decrease.
    assert_eq!(send.drops.get(SendDrop::SendFailed), 0);
    assert_eq!(send.controller.send_failures, 0);
    assert_eq!(send.controller.decreases, 0);
    // The viewer saw nothing broken, froze for the hold, and went on from
    // the keyframe without asking for one.
    assert_in_order(&shown);
    assert_quality(&shown, "refused");
    assert_one_refusal(&refused, &shown, held_from, "refused");
    assert!(requests <= 1, "{requests} keyframe requests of the viewer");
}

#[test]
fn refusals_that_go_on_cost_one_keyframe_per_hold() {
    let track = TrackId(18);
    let mut session = Session::start(
        h264_send(track, 30, 1_000_000),
        software_codecs(),
        collecting_receive(track),
        software_codecs(),
        LinkConfig::clean(61, 10_000),
        SIZE,
        60,
    );
    until_running(&mut session);
    let keyframes_before = session.send.stats().keyframes_sent;

    // The far end refuses everything: a publisher that does not get under
    // its limit. The holds are 1 s, 2 s and 4 s long; the keyframes after
    // the first two are refused too.
    session.link.set_refuse_all(true);
    assert!(session.run_until_with(LIMIT, |session| session.send.refusal_episodes() >= 3));
    // The far end lets frames pass again while the third hold runs: its
    // keyframe gets through, and the stream is back.
    session.link.set_refuse_all(false);
    let third_from = session.send.refusal_episode_us();
    let refused = session.link.refused();
    let last = *refused.last().expect("frames were refused");
    let back = |session: &Session| {
        shown_after(session.shown(), &last).count() >= 30 && !session.send.stats().holding
    };
    assert!(session.run_until_with(LIMIT, back));
    let send = session.send.stats();
    let link_stats = session.link.stats();
    println!("refusing: link {link_stats:?}");
    println!("refusing: send {send:?}");
    println!("refusing: refused {refused:?}");
    let shown = session.stop();

    // Three episodes, each one hold and one keyframe, where a keyframe per
    // refused frame would have been one for each frame of seven seconds.
    assert_eq!(send.refusal_episodes, 3);
    assert_eq!(send.keyframes_sent - keyframes_before, 3);
    assert_eq!(send.controller.send_failures, 0);
    assert!(send.drops.get(SendDrop::LimitHold) > 0);
    // What was sent to be refused: the frames on their way when the
    // refusals began, and after each of the first two holds its keyframe
    // and what followed it before the refusal of the keyframe was heard.
    // Between those runs nothing was sent for a hold, and the holds grew.
    let mut runs: Vec<Vec<RefusedFrame>> = Vec::new();
    for frame in &refused {
        match runs.last_mut() {
            Some(run)
                if frame.sent_us - run.last().expect("a run").sent_us < REFUSAL_HOLD_US / 2 =>
            {
                run.push(*frame);
            }
            _ => runs.push(vec![*frame]),
        }
    }
    assert_eq!(runs.len(), 3, "three runs of refused frames: {refused:?}");
    assert_eq!(link_stats.refused_keyframes, 2);
    for (index, run) in runs.iter().enumerate().skip(1) {
        assert!(run[0].keyframe, "a hold ends with a keyframe: {run:?}");
        let held_us = run[0].sent_us - runs[index - 1][0].sent_us;
        let hold_us = REFUSAL_HOLD_US << (index - 1);
        assert!(held_us >= hold_us, "hold {index} lasted {held_us} us");
    }
    // The third hold, four times the first and the longest there is: the
    // stream is back at its keyframe after it, and nothing was sent
    // during it.
    let resumed = shown_after(&shown, &last).next().expect("pictures after");
    assert!(resumed.keyframe);
    assert_eq!(resumed.frame_seq, last.frame_seq.wrapping_add(1));
    let third_hold_us = (REFUSAL_HOLD_US << 2).min(REFUSAL_HOLD_MAX_US);
    assert!(resumed.decoded_at_us >= third_from + third_hold_us);
    assert!(!send.holding);
    assert_in_order(&shown);
    assert_quality(&shown, "refusing");
}

/// One refusal, heard in each of the three ways a publisher hears of it:
/// the stop of the stream alone, the server's report alone (a fast path:
/// the frame was acknowledged whole before the server looked at it), and
/// both.
fn one_refusal(track: u32, seen: bool, reported: bool) {
    let track = TrackId(track);
    let mut session = Session::start(
        h264_send(track, 30, 1_000_000),
        software_codecs(),
        collecting_receive(track),
        software_codecs(),
        LinkConfig::clean(67, 10_000),
        SIZE,
        60,
    );
    session.link.set_refusal_signals(seen, reported);
    until_running(&mut session);
    session.link.refuse_next(300_000);
    assert!(session.run_until_with(LIMIT, |session| session.send.refusal_episodes() >= 1));
    let held_from = session.send.refusal_episode_us();
    let after = |session: &Session| {
        session.link.refused().first().is_some_and(|first| {
            shown_after(session.shown(), first).count() >= 40 && !session.send.stats().holding
        })
    };
    assert!(session.run_until_with(LIMIT, after));
    let send = session.send.stats();
    let link_stats = session.link.stats();
    let refused = session.link.refused();
    let shown = session.stop();
    println!("refusal seen {seen}, reported {reported}: link {link_stats:?}");
    println!("refusal seen {seen}, reported {reported}: send {send:?}");

    // However it was heard, and however many frames were on their way:
    // one episode, one hold, one keyframe that passes.
    assert_eq!(link_stats.refused_keyframes, 0);
    assert_eq!(send.refusal_episodes, 1);
    assert_eq!(send.keyframes_sent, 2);
    let seen_stops = if seen { link_stats.refused } else { 0 };
    assert_eq!(send.drops.get(SendDrop::Refused), seen_stops);
    let held = send.drops.get(SendDrop::LimitHold);
    assert!((1..=34).contains(&held), "{held} frames were held");
    assert_eq!(send.controller.send_failures, 0);
    assert_in_order(&shown);
    assert_quality(&shown, "one refusal");
    assert_one_refusal(&refused, &shown, held_from, "one refusal");
}

#[test]
fn a_refusal_that_is_only_reported_is_answered_like_one_that_is_seen() {
    one_refusal(19, false, true);
}

#[test]
fn a_refusal_that_is_seen_and_reported_is_answered_once() {
    one_refusal(20, true, true);
}
