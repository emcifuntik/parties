//! The viewer's receive router and the playout clock. Port of
//! `tests/video_receive_router_test.cpp`: one test per C++ test function,
//! with the same frames, times and expectations. The name of the C++
//! function is above each test.
//!
//! The C++ router owns a playout thread; these tests, like the C++ ones,
//! switch it off (`playout: false`) and are about routing and pacing. The
//! part of the playout loop that is logic, which frames are due and when to
//! look again, is `poll_playout` here and has its own tests at the end.

mod common;

use common::{MS, frame_bytes, header};
use parties_media::{
    MAX_PENDING_FRAMES, VideoPlayoutClock, VideoPlayoutConfig, VideoReceiveRouter,
    VideoReceiveRouterConfig, VideoReceiveSink,
};
use parties_proto::ids::TrackId;
use parties_proto::media::VideoFrameHeader;

const T0: i64 = 10_000_000;

/// The C++ tests name the stream by a 1.4 stream id, 7. In 2.0 the stream
/// of a track is named by its track id.
const STREAM: TrackId = TrackId(7);

type Router = VideoReceiveRouter<Vec<u8>>;

/// C++ `frame`: a frame of 32 payload bytes.
fn frame(seq: u32) -> Vec<u8> {
    frame_bytes(seq, 32, 0x5A)
}

/// The harness of the C++ file: what was delivered, and the times at which
/// keyframe requests went out.
struct Harness {
    delivered: Vec<u32>,
    /// Request times.
    requests: Vec<i64>,
    now: i64,
}

impl Harness {
    fn new() -> Self {
        Self {
            delivered: Vec::new(),
            requests: Vec::new(),
            now: T0,
        }
    }
}

impl VideoReceiveSink<Vec<u8>> for Harness {
    fn deliver(&mut self, _track: TrackId, header: &VideoFrameHeader, _frame: Vec<u8>) {
        self.delivered.push(header.frame_seq);
    }

    fn send_keyframe_request(&mut self, _track: TrackId) {
        self.requests.push(self.now);
    }
}

/// C++ `Harness::inline_cfg`: deliver synchronously.
fn inline_router() -> Router {
    Router::new(VideoReceiveRouterConfig {
        playout: false,
        ..VideoReceiveRouterConfig::default()
    })
}

/// C++ `test_lifecycle`: frames for a stream nobody watches are dropped,
/// and a reopened stream starts from scratch: a restarted share (counter
/// back at 0) plays at once.
#[test]
fn lifecycle() {
    let mut h = Harness::new();
    let mut router = inline_router();
    let now = h.now;
    router.on_frame(STREAM, &header(1, true), frame(1), now, &mut h);
    assert!(
        h.delivered.is_empty(),
        "lifecycle: delivered without a watch"
    );
    router.open(STREAM, None);
    router.on_frame(STREAM, &header(5000, true), frame(5000), now, &mut h);
    router.on_frame(STREAM, &header(5001, false), frame(5001), now, &mut h);
    router.close(STREAM);
    router.on_frame(STREAM, &header(5002, false), frame(5002), now, &mut h);
    router.open(STREAM, None);
    router.on_frame(STREAM, &header(0, true), frame(0), now, &mut h);
    router.on_frame(STREAM, &header(1, false), frame(1), now, &mut h);
    assert_eq!(
        h.delivered,
        [5000, 5001, 0, 1],
        "lifecycle: reopen did not start from the new share"
    );
}

/// C++ `test_backoff`: while a stream stays broken, requests back off
/// 500 ms, 1 s, 2 s, 4 s, 4 s; a delivered keyframe resets the pacing.
#[test]
fn backoff() {
    let mut h = Harness::new();
    let mut router = inline_router();
    router.open(STREAM, None);
    for t in (0..=12_000).step_by(50) {
        h.now = T0 + t * MS;
        router.tick(h.now, |_| false, &mut h);
    }
    let expected = [
        T0,
        T0 + 500 * MS,
        T0 + 1_500 * MS,
        T0 + 3_500 * MS,
        T0 + 7_500 * MS,
        T0 + 11_500 * MS,
    ];
    assert_eq!(h.requests, expected, "backoff: unexpected request schedule");
    let now = h.now;
    router.on_frame(STREAM, &header(1, true), frame(1), now, &mut h);
    // A later gap is requested immediately, then paced from the base again.
    router.on_frame_aborted(STREAM, Some(2), now, &mut h);
    h.now += 100 * MS;
    router.tick(h.now, |_| false, &mut h);
    h.now += 450 * MS;
    router.tick(h.now, |_| false, &mut h);
    assert_eq!(
        h.requests.len(),
        expected.len() + 2,
        "backoff: a delivered keyframe did not reset the pacing"
    );
    assert_eq!(
        h.requests[expected.len()],
        T0 + 12_000 * MS,
        "backoff: a delivered keyframe did not reset the pacing"
    );
    assert_eq!(
        h.requests[expected.len() + 1],
        T0 + 12_550 * MS,
        "backoff: a delivered keyframe did not reset the pacing"
    );
    let stats = router.stats(STREAM);
    assert_eq!(stats.keyframes_delivered, 1, "backoff: stats");
    assert_eq!(
        stats.requests_sent,
        h.requests.len() as u64,
        "backoff: stats"
    );
}

/// C++ `test_keyframe_arriving`: no request while a keyframe is already
/// arriving, not even when the decoder asks or a frame is aborted before
/// its header.
#[test]
fn keyframe_arriving() {
    let mut h = Harness::new();
    let mut router = inline_router();
    let now = h.now;
    router.open(STREAM, None);
    router.on_frame_started(STREAM, &header(1, true), now);
    router.tick(now, |_| true, &mut h);
    router.on_frame_aborted(STREAM, None, now, &mut h);
    assert!(
        h.requests.is_empty(),
        "arriving: requested while a keyframe is arriving"
    );
    router.on_frame(STREAM, &header(1, true), frame(1), now, &mut h);
    router.on_frame_aborted(STREAM, None, now + 10 * MS, &mut h);
    assert_eq!(
        h.requests.len(),
        1,
        "arriving: a headerless abort must request a keyframe"
    );
}

/// C++ `test_decoder_requests_paced`: a decoder that lost its reference is
/// served through the same pacing.
#[test]
fn decoder_requests_paced() {
    let mut h = Harness::new();
    let mut router = inline_router();
    let now = h.now;
    router.open(STREAM, None);
    router.on_frame(STREAM, &header(1, true), frame(1), now, &mut h);
    for i in 0..10 {
        router.request_keyframe(STREAM, now + i * MS, &mut h);
    }
    assert_eq!(h.requests.len(), 1, "decoder: requests were not paced");
    let stats = router.stats(STREAM);
    assert_eq!(stats.requests_sent, 1);
    assert_eq!(stats.requests_paced, 9);
}

/// C++ `test_playout_clock_spreads_clumps`: frames captured every 16 ms; a
/// retransmission holds frame 10 back by 150 ms and frames 11..19 arrive
/// in the same instant behind it. The clock must spread them out again at
/// their capture spacing behind a cushion.
///
/// The C++ header carries the capture time when `VIDEO_FLAG_CAPTURE_TIME`
/// is set. The 2.0 header always carries it, so the clock takes
/// `Some(capture_ts_ms)`, and `None` for the 1.4 frame without the flag.
#[test]
fn playout_clock_spreads_clumps() {
    let mut clock = VideoPlayoutClock::default();
    let capture_ms = |seq: u32| 1000 + seq * 16;
    let transit = 40 * MS;
    for seq in 0..10 {
        let arrival = i64::from(capture_ms(seq)) * MS + transit;
        let at = clock.playout_time(Some(capture_ms(seq)), arrival);
        assert_eq!(at, arrival, "playout: an even stream must play on arrival");
    }
    let clump = i64::from(capture_ms(10)) * MS + transit + 150 * MS;
    let plays: Vec<i64> = (10..20)
        .map(|seq| clock.playout_time(Some(capture_ms(seq)), clump))
        .collect();
    assert_eq!(
        plays[0], clump,
        "playout: the late frame must play on arrival"
    );
    // The frames that are late even with the cushion play at once; the rest
    // are spread out again at their capture spacing.
    for i in 1..plays.len() {
        assert!(plays[i] >= plays[i - 1], "playout: out of order");
    }
    for i in 3..plays.len() {
        assert_eq!(
            plays[i] - plays[i - 1],
            16 * MS,
            "playout: clumped frames not spread at capture spacing"
        );
    }
    assert!(
        plays[plays.len() - 1] - plays[0] >= 7 * 16 * MS,
        "playout: clump still delivered at once"
    );
    // The cushion now covers that jitter: the next ordinary frame waits for
    // it.
    let arrival = i64::from(capture_ms(20)) * MS + transit;
    let at = clock.playout_time(Some(capture_ms(20)), arrival);
    assert!(at > arrival, "playout: cushion not applied");
    assert!(at - arrival <= 300 * MS, "playout: cushion not capped");
    assert!(
        clock.delay_us() >= 100 * MS,
        "playout: delay did not follow the jitter"
    );
    // Frames without a capture time play on arrival.
    assert_eq!(
        clock.playout_time(None, arrival + 5 * MS),
        arrival + 5 * MS,
        "playout: legacy frame delayed"
    );
}

// ---------------------------------------------------------------------------
// Not in the C++ file. The offline C++ tests leave the paths below to the
// end-to-end `tests/video_network_test.cpp`, which needs a real transport.
// ---------------------------------------------------------------------------

/// The defaults of `VideoPlayoutConfig` (`video_playout.h`) and of
/// `VideoReceiveRouterConfig` (`video_receive_router.h`).
#[test]
fn config_defaults() {
    let playout = VideoPlayoutConfig::default();
    assert_eq!(playout.max_delay_ms, 300);
    assert_eq!(playout.window_ms, 3000);
    assert!((playout.percentile - 0.95).abs() < f64::EPSILON);
    assert_eq!(playout.decay_ms_per_s, 100);

    let router = VideoReceiveRouterConfig::default();
    assert_eq!(router.base_backoff_ms, 500);
    assert_eq!(router.max_backoff_ms, 4000);
    assert!(router.playout);
    assert_eq!(MAX_PENDING_FRAMES, 64);
}

/// `open` with a time: the first keyframe request waits one base backoff,
/// because subscribing already makes the server ask the publisher
/// (`VideoReceiveRouter::open`, `video_receive_router.cpp`).
#[test]
fn open_with_a_time_waits_one_base_backoff() {
    let mut h = Harness::new();
    let mut router = inline_router();
    router.open(STREAM, Some(T0));
    assert!(router.is_open(STREAM));
    assert!(router.should_request_keyframe(STREAM, T0));
    for t in (0..=1_500).step_by(50) {
        h.now = T0 + t * MS;
        router.tick(h.now, |_| false, &mut h);
    }
    assert_eq!(h.requests, [T0 + 500 * MS, T0 + 1_000 * MS]);
    router.close_all();
    assert!(!router.is_open(STREAM));
    assert!(!router.should_request_keyframe(STREAM, h.now));
}

/// The decoder's own need for a keyframe is asked for through `tick`, but
/// only for open streams the buffer is content with.
#[test]
fn tick_asks_the_decoder() {
    let mut h = Harness::new();
    let mut router = inline_router();
    let other = TrackId(8);
    router.open(STREAM, None);
    router.open(other, None);
    router.on_frame(STREAM, &header(1, true), frame(1), T0, &mut h);
    router.on_frame(other, &header(1, true), frame(1), T0, &mut h);
    let mut asked = Vec::new();
    router.tick(
        T0 + MS,
        |track| {
            asked.push(track);
            track == other
        },
        &mut h,
    );
    assert_eq!(asked, [STREAM, other]);
    assert_eq!(h.requests.len(), 1);
    assert_eq!(router.stats(other).requests_sent, 1);
    assert_eq!(router.stats(STREAM).requests_sent, 0);
}

/// A sink that records what the playout queue hands over, with its time.
#[derive(Default)]
struct Played {
    frames: Vec<(TrackId, u32)>,
    requests: usize,
}

impl VideoReceiveSink<Vec<u8>> for Played {
    fn deliver(&mut self, track: TrackId, header: &VideoFrameHeader, _frame: Vec<u8>) {
        self.frames.push((track, header.frame_seq));
    }

    fn send_keyframe_request(&mut self, _track: TrackId) {
        self.requests += 1;
    }
}

/// A header whose capture time is `capture_ms`.
fn captured(seq: u32, keyframe: bool, capture_ms: u32) -> VideoFrameHeader {
    VideoFrameHeader {
        capture_ts_ms: capture_ms,
        ..header(seq, keyframe)
    }
}

/// With playout on, frames leave the reorder buffer into a queue and
/// `poll_playout` hands over those whose time has come
/// (`VideoReceiveRouter::playout_loop`, `video_receive_router.cpp`).
#[test]
fn playout_queue_delivers_when_due() {
    let mut played = Played::default();
    let mut router = Router::new(VideoReceiveRouterConfig::default());
    router.open(STREAM, None);
    let transit = 40 * MS;
    let capture_ms = |seq: u32| 1000 + seq * 16;
    let arrival = |seq: u32| i64::from(capture_ms(seq)) * MS + transit;

    // An even stream plays on arrival: queued, and due at once.
    for seq in 0..10 {
        router.on_frame(
            STREAM,
            &captured(seq, seq == 0, capture_ms(seq)),
            frame(seq),
            arrival(seq),
            &mut played,
        );
        assert_eq!(router.pending_frames(STREAM), 1);
        assert_eq!(router.poll_playout(arrival(seq), &mut played), None);
        assert_eq!(router.pending_frames(STREAM), 0);
    }
    assert_eq!(played.frames.len(), 10);

    // A clump: frame 10 is 150 ms late and 11..19 arrive with it.
    let clump = arrival(10) + 150 * MS;
    for seq in 10..20 {
        router.on_frame(
            STREAM,
            &captured(seq, false, capture_ms(seq)),
            frame(seq),
            clump,
            &mut played,
        );
    }
    assert_eq!(router.pending_frames(STREAM), 10);
    // Only what is due leaves; the rest waits for its capture spacing, and
    // the router says when to look again.
    let next = router.poll_playout(clump, &mut played);
    let due_now = played.frames.len() - 10;
    assert!((1..10).contains(&due_now), "{due_now} frames due at once");
    let next = next.expect("frames are still waiting");
    assert!(next > clump);
    assert_eq!(router.poll_playout(next - 1, &mut played), Some(next));
    assert_eq!(played.frames.len(), 10 + due_now);
    // Everything is out after the longest possible delay.
    assert_eq!(router.poll_playout(clump + 300 * MS, &mut played), None);
    let seqs: Vec<u32> = played.frames.iter().map(|&(_, seq)| seq).collect();
    assert_eq!(seqs, (0..20).collect::<Vec<u32>>());
    assert!(router.stats(STREAM).playout_delay_us >= 100 * MS);
    assert_eq!(router.stats(STREAM).frames_delivered, 20);
}

/// A queue longer than `MAX_PENDING_FRAMES` plays its oldest frames at
/// once: the clock is off, the sender's capture clock jumped for example.
#[test]
fn playout_queue_is_bounded() {
    let mut played = Played::default();
    // A delay cap long enough that nothing becomes due by time.
    let mut router = Router::new(VideoReceiveRouterConfig {
        playout_clock: VideoPlayoutConfig {
            max_delay_ms: 60_000,
            ..VideoPlayoutConfig::default()
        },
        ..VideoReceiveRouterConfig::default()
    });
    router.open(STREAM, None);
    // The first frame sets the base transit; every later one is captured
    // 10 s further on and arrives right away, so each is 10 s early.
    router.on_frame(STREAM, &captured(0, true, 0), frame(0), T0, &mut played);
    assert_eq!(router.poll_playout(T0, &mut played), None);
    let total = MAX_PENDING_FRAMES as u32 + 6;
    for seq in 1..=total {
        router.on_frame(
            STREAM,
            &captured(seq, false, seq * 10_000),
            frame(seq),
            T0 + i64::from(seq),
            &mut played,
        );
    }
    assert_eq!(router.pending_frames(STREAM), total as usize);
    let next = router.poll_playout(T0 + i64::from(total), &mut played);
    assert!(next.is_some());
    assert_eq!(router.pending_frames(STREAM), MAX_PENDING_FRAMES);
    let seqs: Vec<u32> = played.frames.iter().map(|&(_, seq)| seq).collect();
    assert_eq!(seqs, (0..=6).collect::<Vec<u32>>());
}

/// Feeds four frames from `start` on, of which the last has to wait in the
/// playout queue, and plays the first three. Returns when the last is due.
///
/// Frame 0 sets the base transit. Frames 1 and 2 are a second late, which
/// raises the cushion to its cap of 300 ms. Frame 3 is on time again, so it
/// waits for the cushion.
fn leave_one_frame_waiting(router: &mut Router, played: &mut Played, start: i64) -> i64 {
    let frames = [
        (0, 0, 0),
        (1, 100, 1_100),
        (2, 200, 1_200),
        (3, 1_300, 1_300),
    ];
    let mut now = start;
    for (seq, capture_ms, arrival_ms) in frames {
        now = start + arrival_ms * MS;
        router.on_frame(
            STREAM,
            &captured(seq, seq == 0, capture_ms),
            frame(seq),
            now,
            played,
        );
    }
    let due = router
        .poll_playout(now, played)
        .expect("frame 3 waits for the cushion");
    assert_eq!(due, now + 300 * MS);
    assert_eq!(router.pending_frames(STREAM), 1);
    due
}

/// Closing a stream drops what was queued for playout. Opening a stream
/// that is already open does not: the C++ `open` replaces the reorder
/// buffer, the clock and the pacing, and leaves the playout queue alone.
#[test]
fn playout_queue_follows_the_watch() {
    let mut played = Played::default();
    let mut router = Router::new(VideoReceiveRouterConfig::default());
    router.open(STREAM, None);
    let due = leave_one_frame_waiting(&mut router, &mut played, T0);
    assert_eq!(played.frames, [(STREAM, 0), (STREAM, 1), (STREAM, 2)]);

    // Reopen: the frame of the old watch is still played.
    router.open(STREAM, None);
    assert_eq!(router.pending_frames(STREAM), 1);
    assert_eq!(router.stats(STREAM).frames_delivered, 0);
    assert_eq!(router.poll_playout(due - 1, &mut played), Some(due));
    assert_eq!(router.poll_playout(due, &mut played), None);
    assert_eq!(played.frames.len(), 4);
    assert_eq!(played.frames[3], (STREAM, 3));

    // Close: the queue goes with the watch.
    let _ = leave_one_frame_waiting(&mut router, &mut played, T0 + 10_000 * MS);
    assert_eq!(played.frames.len(), 7);
    router.close(STREAM);
    assert_eq!(router.pending_frames(STREAM), 0);
    assert_eq!(router.poll_playout(i64::MAX, &mut played), None);
    assert_eq!(played.frames.len(), 7);
    assert_eq!(played.requests, 0);
}

/// The round-trip time reaches the buffers of open streams and of streams
/// opened later (`VideoReceiveRouter::set_rtt`, `open`).
#[test]
fn rtt_reaches_every_stream() {
    let mut h = Harness::new();
    let mut router = inline_router();
    let later = TrackId(9);
    router.open(STREAM, None);
    router.set_rtt(200_000);
    router.open(later, None);
    for track in [STREAM, later] {
        router.on_frame(track, &header(10, true), frame(10), T0, &mut h);
        router.on_frame(track, &header(12, false), frame(12), T0 + 10 * MS, &mut h);
    }
    // 3 x 200 ms + 100 ms = 700 ms of hold: 600 ms is too early for both.
    h.now = T0 + 610 * MS;
    router.tick(h.now, |_| false, &mut h);
    assert!(h.requests.is_empty());
    h.now = T0 + 710 * MS;
    router.tick(h.now, |_| false, &mut h);
    assert_eq!(h.requests.len(), 2);
}

/// The capture time and the arrival of frame `i` of a stream captured every
/// 16 ms from 1000 ms on that takes 40 ms to arrive, as in the C++ test.
fn even_frame(i: u32) -> (u32, i64) {
    let capture_ms = 1000 + 16 * i;
    (capture_ms, i64::from(capture_ms) * MS + 40 * MS)
}

/// The cushion is the 95th percentile of the window, counted as the C++
/// counts it: the sample at index `0.95 x (n - 1)`, truncated. One late
/// frame in twenty does not move it; the second one does. The expected
/// values are those of the C++ for the same frames.
#[test]
fn playout_percentile_is_taken_over_the_window() {
    let mut clock = VideoPlayoutClock::default();
    for i in 0..19 {
        let (capture, arrival) = even_frame(i);
        assert_eq!(clock.playout_time(Some(capture), arrival), arrival);
    }
    // Frame 19 is 100 ms late, and the frames behind it arrive with it.
    let late = even_frame(19).1 + 100 * MS;
    assert_eq!(late, 1_444_000);
    let expected = [
        (19, 1_444_000, 0),
        (20, 1_444_000, 84_000),
        (21, 1_460_000, 84_000),
        (22, 1_476_000, 84_000),
        (23, 1_492_000, 84_000),
    ];
    for (i, at, delay) in expected {
        assert_eq!(
            clock.playout_time(Some(even_frame(i).0), late),
            at,
            "frame {i}"
        );
        assert_eq!(clock.delay_us(), delay, "frame {i}");
    }
}

/// The cushion goes up at once and comes down slowly: by 100 ms per second
/// at most, and no further than the window's percentile. After the clump
/// of the C++ test the stream is even again; the expected values are those
/// of the C++ for the same frames.
#[test]
fn playout_cushion_comes_down_slowly() {
    let mut clock = VideoPlayoutClock::default();
    for i in 0..10 {
        let (capture, arrival) = even_frame(i);
        assert_eq!(clock.playout_time(Some(capture), arrival), arrival);
    }
    let clump = even_frame(10).1 + 150 * MS;
    for i in 10..20 {
        let _ = clock.playout_time(Some(even_frame(i).0), clump);
    }
    assert_eq!(clock.delay_us(), 134_000);
    // (frame, playout time, delay)
    let expected = [
        (20, 1_494_000, 134_000),
        // 16 ms later: 1.6 ms less.
        (21, 1_508_400, 132_400),
        // The percentile holds it up while the clump is in the window...
        (59, 2_086_000, 102_000),
        (99, 2_694_000, 70_000),
        (149, 3_447_600, 23_600),
        // ...and 3 s after the clump the cushion is gone.
        (189, 4_064_000, 0),
    ];
    let mut checks = expected.into_iter().peekable();
    let mut previous = clock.delay_us();
    for i in 20..=189 {
        let (capture, arrival) = even_frame(i);
        let at = clock.playout_time(Some(capture), arrival);
        let delay = clock.delay_us();
        assert!(delay <= previous, "frame {i}: the cushion grew");
        assert!(
            previous - delay <= 1_600,
            "frame {i}: the cushion fell by more than 100 ms per second"
        );
        previous = delay;
        if let Some((_, expected_at, expected_delay)) = checks.next_if(|check| check.0 == i) {
            assert_eq!(at, expected_at, "frame {i}");
            assert_eq!(delay, expected_delay, "frame {i}");
        }
    }
    assert!(checks.next().is_none());
}
