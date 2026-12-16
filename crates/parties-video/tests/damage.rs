//! The receive pipeline under damage: frames lost alone and in bursts, a
//! lost keyframe, frames reordered, a stream reset in the middle of a
//! frame, frames that come long after their successors, a flood of
//! events, and frames whose bytes are garbage or cut short.
//!
//! The frames are real: the software H.264 encoder encodes the synthetic
//! pattern, which draws each picture's index into it, so every picture
//! that comes out is checked against the one that went in. A test then
//! feeds the pipeline's [`ReceiveInput`] directly, frame by frame, and
//! decides exactly which frames are lost, late or broken.
//!
//! The promises (the rules of `parties_video::receive`, carried over from
//! the C++ client):
//!
//! - A delta frame is never decoded without its reference: after a loss
//!   a keyframe is asked for, and nothing is shown until the lost frame
//!   comes after all or a keyframe does.
//! - Pictures are shown in order, never one older than a picture shown.
//! - Garbage does not panic a thread; the stream recovers at the next
//!   keyframe.
//! - Every queue is bounded, and what goes over a bound is counted.
//!
//! The playout clock is off in these tests: frames are handed on as they
//! leave the reorder buffer, so what is measured is the rules, not the
//! clock. Waiting is for events, with generous bounds; nothing here
//! proves anything by sleeping, except that a request is *not* sent,
//! which a sleep can only make likelier to be seen.

mod support;

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use bytes::Bytes;
use parties_encdec::backends::openh264::OpenH264Encoder;
use parties_encdec::{Codec, EncoderConfig, GpuFrame, VideoEncoder};
use parties_proto::ids::TrackId;
use parties_proto::media::{
    KeyframeRequest, VideoCodecId, VideoFlags, VideoFrameHeader, VideoLayer,
};
use parties_video::clock::{now_us, wire_ms};
use parties_video::limits::RECEIVE_EVENT_QUEUE;
use parties_video::source::synthetic::render;
use parties_video::{
    KeyframeRequestSink, ReceiveConfig, ReceiveDrop, ReceiveInput, ReceivePipeline,
};
use support::{Reference, Shown, collecting_receive, inspect, software_codecs};

/// The size of the pictures: small, so that a debug build encodes them
/// quickly.
const SIZE: (u32, u32) = (320, 180);
/// The quality below which a picture is broken: what a delta decoded on
/// the wrong reference, or garbage, looks like. A clean picture of the
/// pattern is far above it.
const PSNR_FLOOR_DB: f64 = 30.0;
/// How long a test waits for something that is due.
const WAIT: Duration = Duration::from_secs(10);
/// The time between two frames fed to the pipeline: about the 30 frames a
/// second of a share, a little faster so that the tests stay short.
const SPACING: Duration = Duration::from_millis(15);

/// One encoded frame, as it travels: its header and its payload.
#[derive(Clone)]
struct Frame {
    header: VideoFrameHeader,
    payload: Bytes,
}

/// Encodes `count` pictures of the pattern: picture `i` has frame number
/// `first_seq + i`, and is a keyframe at 0 and at every index of
/// `keyframes`.
fn encode(first_seq: u32, count: u32, keyframes: &[u32]) -> Vec<Frame> {
    let mut encoder = OpenH264Encoder::new(&EncoderConfig {
        fps: 30,
        bitrate: 1_000_000,
        preferred_codec: Codec::H264,
        ..EncoderConfig::new(SIZE.0, SIZE.1)
    })
    .expect("the software encoder starts");
    let start_ms = wire_ms(now_us());
    let mut frames = Vec::new();
    for index in 0..count {
        let picture = render(index, SIZE.0, SIZE.1).expect("a picture");
        let force = index == 0 || keyframes.contains(&index);
        let encoded = encoder
            .encode(
                &GpuFrame::from_i420(picture, i64::from(index) * 333_333),
                force,
            )
            .expect("the picture encodes")
            .expect("OpenH264 hands out every access unit at once");
        assert_eq!(encoded.keyframe, force, "picture {index}");
        frames.push(Frame {
            header: VideoFrameHeader {
                frame_seq: first_seq.wrapping_add(index),
                capture_ts_ms: start_ms.wrapping_add(index * 33),
                flags: if encoded.keyframe {
                    VideoFlags::KEYFRAME
                } else {
                    VideoFlags::EMPTY
                },
                layer: VideoLayer::BASE,
                codec: VideoCodecId::H264,
                width: SIZE.0 as u16,
                height: SIZE.1 as u16,
            },
            payload: Bytes::from(encoded.data),
        });
    }
    frames
}

/// The keyframe requests of the pipeline, counted.
#[derive(Clone, Default)]
struct Requests {
    count: Arc<AtomicU64>,
}

impl Requests {
    fn count(&self) -> u64 {
        self.count.load(Ordering::Acquire)
    }
}

impl KeyframeRequestSink for Requests {
    fn send_keyframe_request(&mut self, _request: KeyframeRequest) {
        self.count.fetch_add(1, Ordering::AcqRel);
    }
}

/// A pipeline under test: the receive pipeline with the software decoders
/// and the playout clock off, the requests it makes, and what it showed.
struct Watch {
    pipeline: ReceivePipeline,
    input: ReceiveInput,
    requests: Requests,
    shown: Vec<Shown>,
    reference: Reference,
}

impl Watch {
    fn start(track: u32) -> Self {
        let mut config: ReceiveConfig = collecting_receive(TrackId(track));
        config.router.playout = false;
        let requests = Requests::default();
        let pipeline =
            ReceivePipeline::start(config, software_codecs(), Box::new(requests.clone()))
                .expect("the pipeline starts");
        // A known round trip: the reorder buffer's hold is then its
        // shortest.
        pipeline.set_rtt(20_000);
        let input = pipeline.input();
        Self {
            pipeline,
            input,
            requests,
            shown: Vec::new(),
            reference: Reference {
                sizes: vec![SIZE],
                detail: 0,
            },
        }
    }

    /// One whole frame arrives.
    fn arrive(&self, frame: &Frame) {
        self.input.on_frame_started(&frame.header);
        self.input.on_frame(&frame.header, frame.payload.clone());
    }

    /// The frames arrive one after the other, at the pace of a stream.
    fn feed<'a>(&self, frames: impl IntoIterator<Item = &'a Frame>) {
        for frame in frames {
            self.arrive(frame);
            std::thread::sleep(SPACING);
        }
    }

    /// Takes what was shown since the last call.
    fn collect(&mut self) -> &[Shown] {
        for picture in self.pipeline.pictures().drain() {
            self.shown.push(inspect(&picture, &self.reference));
        }
        &self.shown
    }

    /// Waits until `wanted` holds for what was shown.
    fn until_shown(&mut self, what: &str, wanted: impl Fn(&[Shown]) -> bool) {
        let deadline = Instant::now() + WAIT;
        while !wanted(self.collect()) {
            assert!(
                Instant::now() < deadline,
                "{what}: shown {:?}",
                self.shown.iter().map(|s| s.frame_seq).collect::<Vec<_>>()
            );
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// Waits until at least `count` keyframe requests were made.
    fn until_requests(&self, count: u64) {
        let deadline = Instant::now() + WAIT;
        while self.requests.count() < count {
            assert!(
                Instant::now() < deadline,
                "{} keyframe requests, {count} expected",
                self.requests.count()
            );
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// Waits until the router has handed on everything it was given, and
    /// the decoder has worked through it: the frames received stop
    /// changing for a while.
    fn settle(&mut self) {
        let mut last = (u64::MAX, u64::MAX);
        let mut quiet_since = Instant::now();
        let deadline = Instant::now() + WAIT;
        loop {
            let stats = self.pipeline.stats();
            let now = (stats.router.frames_delivered, stats.pictures_decoded);
            if now != last {
                last = now;
                quiet_since = Instant::now();
            } else if quiet_since.elapsed() > Duration::from_millis(400) {
                break;
            }
            assert!(Instant::now() < deadline, "the pipeline never settles");
            std::thread::sleep(Duration::from_millis(10));
        }
        self.collect();
    }

    fn seqs(&self) -> Vec<u32> {
        self.shown.iter().map(|s| s.frame_seq).collect()
    }

    /// Every picture shown is in order, whole, and is the picture its
    /// frame number carries: `first_seq + index`.
    fn assert_sound(&self, first_seq: u32) {
        for pair in self.shown.windows(2) {
            assert!(
                pair[1]
                    .frame_seq
                    .wrapping_sub(pair[0].frame_seq)
                    .cast_signed()
                    > 0,
                "pictures in order: {:?}",
                self.seqs()
            );
        }
        for shown in &self.shown {
            let index = shown.frame_seq.wrapping_sub(first_seq);
            assert_eq!(
                shown.index,
                Some(index),
                "picture {} is the picture of its frame",
                shown.frame_seq
            );
            let db = shown.psnr_db.expect("an index was read");
            assert!(
                db >= PSNR_FLOOR_DB,
                "picture {} at {db:.1} dB: decoded on a wrong reference",
                shown.frame_seq
            );
        }
    }
}

/// A delta frame of the stream, with garbage in place of its bytes.
fn garbage(frame: &Frame, seed: u64, keyframe: bool) -> Frame {
    let mut state = seed | 1;
    let bytes: Vec<u8> = (0..frame.payload.len().max(64))
        .map(|_| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            state as u8
        })
        .collect();
    let mut header = frame.header;
    if keyframe {
        header.flags = VideoFlags::KEYFRAME;
    }
    Frame {
        header,
        payload: Bytes::from(bytes),
    }
}

/// A frame cut short: its first `share` of the bytes.
fn truncated(frame: &Frame, share: f64) -> Frame {
    let len = ((frame.payload.len() as f64) * share) as usize;
    Frame {
        header: frame.header,
        payload: frame.payload.slice(..len),
    }
}

#[test]
fn a_stream_whose_first_keyframe_was_lost_shows_nothing_and_asks_for_one() {
    let frames = encode(100, 30, &[15]);
    let mut watch = Watch::start(1);

    // The keyframe never arrives; its deltas do.
    watch.feed(&frames[1..15]);
    watch.until_requests(1);
    watch.settle();
    assert!(
        watch.seqs().is_empty(),
        "nothing without a keyframe: {:?}",
        watch.seqs()
    );
    // The reorder buffer holds the deltas until a keyframe sets the order:
    // none reaches the decoder.
    let stats = watch.pipeline.stats();
    assert_eq!(stats.frames_received, 14, "{stats:?}");
    assert_eq!(stats.router.frames_delivered, 0, "{stats:?}");
    assert_eq!(stats.pictures_decoded, 0, "{stats:?}");

    // The next keyframe: the stream starts there.
    watch.feed(&frames[15..]);
    watch.until_shown("the pictures after the keyframe", |shown| {
        shown.last().is_some_and(|s| s.frame_seq == 129)
    });
    watch.settle();
    assert_eq!(watch.shown[0].frame_seq, 115, "the keyframe is shown");
    assert!(watch.shown[0].keyframe);
    watch.assert_sound(100);
}

/// Loses `lost` frames from frame 10 on: the pictures stop at frame 9, and
/// a keyframe is asked for; the frames after the gap are held, and none is
/// decoded on a wrong reference. Then either the lost frames arrive after
/// all (`late`), and the stream goes on from them, every frame decoded in
/// order up to the newest; or they never do, and the next keyframe (30)
/// brings the stream back, the held frames thrown away.
fn loss_stops_the_pictures_until_the_gap_is_repaired(track: u32, lost: u32, late: bool) {
    let frames = encode(1_000, 40, &[30]);
    let mut watch = Watch::start(track);
    let gap = 10..10 + lost as usize;

    watch.feed(&frames[..gap.start]);
    watch.until_shown("the pictures before the loss", |shown| {
        shown.last().is_some_and(|s| s.frame_seq == 1_009)
    });
    let before = watch.requests.count();
    watch.feed(&frames[gap.end..30]);
    // The reorder buffer gives up waiting for the gap, and asks.
    watch.until_requests(before + 1);
    watch.settle();
    assert_eq!(
        watch.shown.last().map(|s| s.frame_seq),
        Some(1_009),
        "nothing after the gap: {:?}",
        watch.seqs()
    );
    assert_eq!(watch.pipeline.stats().router.frames_delivered, 10);

    if late {
        // The lost frames arrive after all, long after their successors:
        // the chain is whole again, and the stream catches up to the
        // newest frame without a keyframe.
        watch.feed(&frames[gap.clone()]);
        watch.until_shown("the pictures after the late frames", |shown| {
            shown.last().is_some_and(|s| s.frame_seq == 1_029)
        });
        watch.settle();
        assert_eq!(watch.pipeline.stats().router.frames_delivered, 30);
    }

    // The keyframe.
    watch.feed(&frames[30..]);
    watch.until_shown("the pictures after the keyframe", |shown| {
        shown.last().is_some_and(|s| s.frame_seq == 1_039)
    });
    watch.settle();
    if !late {
        let after: Vec<u32> = watch
            .seqs()
            .into_iter()
            .filter(|&seq| seq > 1_009)
            .collect();
        assert_eq!(after.first(), Some(&1_030), "recovered at the keyframe");
    }
    // Every picture shown is the picture of its frame: nothing was decoded
    // on a wrong reference.
    watch.assert_sound(1_000);
    let stats = watch.pipeline.stats();
    println!(
        "{lost} lost, late {late}: {stats:?}, requests {}",
        watch.requests.count()
    );
    assert_eq!(stats.decode_failures, 0, "{stats:?}");
    // One gap is one request, give or take the retry of a decoder that
    // still waits: not one per frame that could not be decoded.
    assert!(
        watch.requests.count() - before <= 4,
        "{} requests for one gap",
        watch.requests.count() - before
    );
}

#[test]
fn a_lost_delta_frame_that_comes_late_lets_the_stream_go_on_from_it() {
    loss_stops_the_pictures_until_the_gap_is_repaired(2, 1, true);
}

#[test]
fn a_lost_delta_frame_that_never_comes_stops_the_pictures_until_the_next_keyframe() {
    loss_stops_the_pictures_until_the_gap_is_repaired(5, 1, false);
}

#[test]
fn a_burst_of_lost_frames_that_comes_late_lets_the_stream_go_on_from_it() {
    loss_stops_the_pictures_until_the_gap_is_repaired(6, 8, true);
}

#[test]
fn a_burst_of_lost_frames_stops_the_pictures_until_the_next_keyframe() {
    loss_stops_the_pictures_until_the_gap_is_repaired(3, 8, false);
}

#[test]
fn a_stream_reset_in_the_middle_of_a_frame_skips_to_the_next_keyframe() {
    let frames = encode(50, 30, &[20]);
    let mut watch = Watch::start(4);
    watch.feed(&frames[..10]);
    watch.until_shown("the pictures before the reset", |shown| {
        shown.last().is_some_and(|s| s.frame_seq == 59)
    });
    let before = watch.requests.count();
    // Frame 10's stream began and was reset before its end.
    watch.input.on_frame_started(&frames[10].header);
    watch
        .input
        .on_frame_aborted(Some(frames[10].header.frame_seq));
    watch.feed(&frames[11..20]);
    watch.until_requests(before + 1);
    watch.settle();
    assert_eq!(watch.shown.last().map(|s| s.frame_seq), Some(59));
    // A stream that died before its header said which frame it was.
    watch.input.on_frame_aborted(None);
    watch.feed(&frames[20..]);
    watch.until_shown("the pictures after the keyframe", |shown| {
        shown.last().is_some_and(|s| s.frame_seq == 79)
    });
    watch.settle();
    assert!(watch.seqs().iter().all(|&seq| seq <= 59 || seq >= 70));
    watch.assert_sound(50);
}

#[test]
fn frames_reordered_within_the_hold_are_all_decoded_in_order_across_the_wrap() {
    // The frame numbers wrap in the middle of the stream.
    let first = u32::MAX - 9;
    let frames = encode(first, 30, &[]);
    let mut watch = Watch::start(5);
    // Pairs swapped: 1 before 0, 3 before 2, ...
    let mut order: Vec<&Frame> = Vec::new();
    for pair in frames.chunks(2) {
        order.extend(pair.iter().rev());
    }
    // The first keyframe is the second to arrive: it is not held up
    // behind its successor.
    watch.feed(order);
    let last = first.wrapping_add(29);
    watch.until_shown("the last picture", |shown| {
        shown.last().is_some_and(|s| s.frame_seq == last)
    });
    watch.settle();
    watch.assert_sound(first);
    let stats = watch.pipeline.stats();
    assert_eq!(
        stats.router.frames_delivered, 30,
        "every frame went to the decoder: {stats:?}"
    );
    assert_eq!(stats.drops.get(ReceiveDrop::Discontinuity), 0, "{stats:?}");
    assert_eq!(stats.pictures_decoded, 30, "{stats:?}");
    assert_eq!(watch.requests.count(), 0, "nothing was missing");
}

#[test]
fn garbage_and_truncated_frames_never_panic_and_the_stream_recovers_at_a_keyframe() {
    let frames = encode(0, 60, &[10, 20, 30, 40, 50]);
    let mut watch = Watch::start(6);
    let mut damaged: Vec<Frame> = frames.clone();
    // A delta of garbage, a delta cut in half, a keyframe that is garbage
    // under its flag, a keyframe cut short, a frame without a byte, and
    // a delta that claims an absurd size.
    damaged[3] = garbage(&frames[3], 3, false);
    damaged[12] = truncated(&frames[12], 0.5);
    damaged[20] = garbage(&frames[20], 20, true);
    damaged[30] = truncated(&frames[30], 0.3);
    damaged[35].payload = Bytes::new();
    damaged[44].header.width = u16::MAX;
    damaged[44].header.height = u16::MAX;
    watch.feed(&damaged[..50]);
    watch.settle();
    let requests_during_damage = watch.requests.count();

    // The clean keyframe at 50 and what follows it.
    watch.feed(&damaged[50..]);
    watch.until_shown("the pictures after the last keyframe", |shown| {
        shown.last().is_some_and(|s| s.frame_seq == 59)
    });
    watch.settle();
    let stats = watch.pipeline.stats();
    println!(
        "garbage: shown {:?}, requests {requests_during_damage}, {stats:?}",
        watch.seqs()
    );
    // Whatever the decoder made of the damage, nothing broken was shown:
    // every picture is the one its frame carries.
    watch.assert_sound(0);
    let seqs = watch.seqs();
    // The clean stretches are seen: before the first damage, and after
    // the last keyframe.
    assert!(seqs.contains(&2), "{seqs:?}");
    assert!((50..60).all(|seq| seqs.contains(&seq)), "{seqs:?}");
    assert!(
        requests_during_damage >= 1,
        "the damage made the pipeline ask for a keyframe"
    );
    // The threads are alive: the pipeline stops cleanly.
    let mut pipeline = watch.pipeline;
    pipeline.stop();
}

#[test]
fn a_flood_of_frames_is_held_to_the_bounds_of_the_queues_and_the_stream_recovers() {
    let frames = encode(0, 40, &[10, 20, 30]);
    let mut watch = Watch::start(7);
    watch.feed(&frames[..10]);
    watch.until_shown("the first pictures", |shown| {
        shown.last().is_some_and(|s| s.frame_seq == 9)
    });
    // A peer that sends far more than a stream can: the frames it sent and
    // the next ten, over and over, as fast as the input takes them.
    for round in 0..(4 * RECEIVE_EVENT_QUEUE) {
        let frame = &frames[round % 20];
        watch.input.on_frame(&frame.header, frame.payload.clone());
    }
    watch.settle();
    let stats = watch.pipeline.stats();
    println!("flood: {stats:?}");
    // Every event was either taken by the router or turned away at the
    // bound of its queue, and counted: whether the router kept up depends
    // on the machine, that nothing is lost without a count does not.
    let sent = 10 + 4 * RECEIVE_EVENT_QUEUE as u64;
    let refused = stats.drops.get(ReceiveDrop::EventQueueFull);
    println!("flood: {refused} of {sent} events turned away at the bound");
    assert_eq!(stats.frames_received + refused, sent, "{stats:?}");
    // Copies are not shown twice, nor out of order.
    watch.assert_sound(0);

    // The stream goes on: from its next keyframe at the latest.
    watch.feed(&frames[20..]);
    watch.until_shown("the pictures after the flood", |shown| {
        shown.last().is_some_and(|s| s.frame_seq == 39)
    });
    watch.settle();
    watch.assert_sound(0);
}
