//! End to end: a synthetic source, the send pipeline with the software
//! encoders, an in-memory link, the receive pipeline with the software
//! decoders. Every picture shown is checked against what was sent (the
//! source draws its index into the picture).
//!
//! These run in real time and in parallel with each other, in debug
//! builds: the pictures are small and the bounds generous, so that a
//! loaded machine does not fail them. The numbers they print
//! (`--nocapture`) are the measurements.

mod support;

use std::sync::Arc;
use std::time::Duration;

use parties_encdec::{Backend, Codec, CodecSet};
use parties_proto::ids::TrackId;
use parties_video::clock::now_us;
use parties_video::sizing::Scale;
use parties_video::{ReceiveDrop, SendDrop};
use support::doubles::{
    DoubleCounters, FailingDecoderFactory, FailingEncoderFactory, Failure, Rav1eEncoderFactory,
};
use support::{
    LinkConfig, LossMode, Session, Shown, codecs_with, collecting_receive, h264_send,
    software_codecs, summarize,
};

const SIZE: (u32, u32) = (320, 180);
const PSNR_FLOOR_DB: f64 = 30.0;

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
    session.run_for(Duration::from_secs(4));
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

    assert_eq!(send.encoder.map(|e| e.codec), Some(Codec::H264));
    assert!(!send.software_fallback);
    // Four seconds at the rate, minus the start; a loaded machine skips some.
    let expected = u64::from(fps) * 4;
    assert!(
        summary.count as u64 >= expected * 6 / 10,
        "{} of about {expected} shown",
        summary.count
    );
    assert!(
        send.frames_sent <= expected + u64::from(fps) / 2,
        "the pacer holds the rate: {} sent",
        send.frames_sent
    );
    assert_in_order(&shown);
    assert_quality(&shown, &format!("{fps} fps"));
    assert!(
        summary.mean_latency_us < 150_000,
        "mean latency {} us",
        summary.mean_latency_us
    );
    assert!(
        summary.p95_latency_us < 300_000,
        "p95 latency {} us",
        summary.p95_latency_us
    );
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
    session.run_for(Duration::from_secs(3));
    let lossy_until = now_us();
    session.link.set_loss(0.0);
    let requests_during_loss = session.relay.count();
    // The last request may wait for its backoff; then a keyframe, then
    // clean frames.
    session.run_for(Duration::from_secs(3));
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
    // The stream recovered: the last two seconds are shown at about the rate.
    let recovered: Vec<&Shown> = shown
        .iter()
        .filter(|s| s.decoded_at_us > lossy_until + 1_000_000)
        .collect();
    assert!(
        recovered.len() >= 30,
        "{} pictures in the last two seconds",
        recovered.len()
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
    session.run_for(Duration::from_secs(4));
    let send = session.send.stats();
    let link_stats = session.link.stats();
    let shown = session.stop();
    println!("reset: link {link_stats:?}, send {send:?}");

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
    session.run_for(Duration::from_secs(4));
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
    session.run_for(Duration::from_secs(3));
    let before = session.send.stats();
    let sent_bps = before.bitrate_sent_bps.max(1.0);
    // Well below what the encoder makes.
    let throttle = (sent_bps * 0.5) as u64;
    session.link.set_bandwidth(Some(throttle));
    let throttled_at = now_us();
    session.run_for(Duration::from_secs(8));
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
    println!("throttle: before {before:?}");
    println!("throttle: after {after:?}");

    assert!(
        sent_bps > 400_000.0,
        "the texture makes the encoder spend: {sent_bps:.0} bps"
    );
    assert!(
        after.controller.decreases > 0,
        "the controller lowered the bitrate"
    );
    assert!(
        f64::from(after.controller.bitrate_bps) < throttle as f64 * 1.5,
        "the bitrate came down to the link: {} bps for a link of {throttle}",
        after.controller.bitrate_bps
    );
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
    session.run_for(Duration::from_secs(2));
    // The captured size changes (a window resized)...
    session.set_source_size(256, 192);
    let resized_at = now_us();
    session.run_for(Duration::from_secs(2));
    // ...and then the scale setting.
    session.send.set_scale(Scale::Half, None);
    let scaled_at = now_us();
    session.run_for(Duration::from_secs(2));
    let send = session.send.stats();
    let receive = session.receive.stats();
    let shown = session.stop();
    println!("resize: send {send:?}");
    println!("resize: receive {receive:?}");

    let sizes = |from: i64, to: i64| {
        shown
            .iter()
            .filter(|s| s.decoded_at_us > from && s.decoded_at_us <= to)
            .map(|s| (s.width, s.height))
            .collect::<Vec<_>>()
    };
    let first = sizes(0, resized_at);
    let second = sizes(resized_at + 500_000, scaled_at);
    let third = sizes(scaled_at + 500_000, i64::MAX);
    assert!(!first.is_empty() && first.iter().all(|&s| s == (320, 180)));
    assert!(
        second.len() >= 20 && second.iter().all(|&s| s == (256, 192)),
        "{second:?}"
    );
    assert!(
        third.len() >= 20 && third.iter().all(|&s| s == (128, 96)),
        "{third:?}"
    );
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
    session.run_for(Duration::from_secs(2));
    session.send.set_frame_rate(10);
    let changed_at = now_us();
    session.run_for(Duration::from_secs(3));
    let send = session.send.stats();
    let shown = session.stop();
    println!("fps change: send {send:?}");

    let window = |from: i64, to: i64| {
        shown
            .iter()
            .filter(|s| s.decoded_at_us > from && s.decoded_at_us <= to)
            .count()
    };
    let before = window(changed_at - 1_000_000, changed_at);
    let after = window(changed_at + 1_000_000, changed_at + 3_000_000);
    println!(
        "fps change: {before} pictures in the second before, {after} in the two seconds after"
    );
    assert!(before >= 18, "{before} pictures at 30 fps");
    assert!(
        (14..=22).contains(&after),
        "{after} pictures in two seconds at 10 fps"
    );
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
    session.run_for(Duration::from_secs(4));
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
    session.run_for(Duration::from_secs(5));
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
    for _ in 0..40 {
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
    // picture): a low rate and a small picture.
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
    session.run_for(Duration::from_secs(5));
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
    session.run_for(Duration::from_millis(500));
    // A storm: fifty viewers asking at once, twice a second apart.
    for _ in 0..50 {
        let _ = session.send.request_keyframe();
    }
    session.run_for(Duration::from_millis(1_100));
    for _ in 0..50 {
        let _ = session.send.request_keyframe();
    }
    session.run_for(Duration::from_millis(500));
    let send = session.send.stats();
    let from_receiver = session.relay.count();
    let _ = session.stop();
    println!("storm: {send:?}, {from_receiver} from the receiver");
    assert_eq!(from_receiver, 0, "a clean stream needs no request");
    assert_eq!(send.keyframe_requests, 100);
    assert_eq!(send.keyframe_requests_coalesced, 98);
    // The first keyframe, then one per accepted request.
    assert_eq!(send.keyframes_sent, 3);
}
