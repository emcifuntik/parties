//! The reorder buffer for frames that complete out of order on per-frame
//! streams. Port of `tests/video_frame_reorder_test.cpp`: one test per C++
//! test function, with the same frames, times and expectations. The name of
//! the C++ function is above each test.

mod common;

use common::{CPP_FRAME_HEADER_SIZE, MS, frame_bytes, header, seq_of};
use parties_media::{ReorderSink, VideoFrameReorderBuffer, VideoFrameReorderConfig};
use parties_proto::media::VideoFrameHeader;

const T0: i64 = 5_000_000;

/// The size of a frame fed with the default payload of the C++ `feed`.
const FRAME: usize = CPP_FRAME_HEADER_SIZE + 100;

type Buffer = VideoFrameReorderBuffer<Vec<u8>>;

/// The test harness of the C++ file: records delivered sequence numbers and
/// reported gaps.
#[derive(Default)]
struct Sink {
    delivered: Vec<u32>,
    lost: Vec<u32>,
    delivered_bytes: usize,
}

impl ReorderSink<Vec<u8>> for Sink {
    fn deliver(&mut self, header: &VideoFrameHeader, frame: Vec<u8>) {
        if seq_of(&frame) != Some(header.frame_seq) {
            // The delivered buffer does not match its header.
            self.delivered.push(u32::MAX - 1);
            return;
        }
        self.delivered.push(header.frame_seq);
        self.delivered_bytes += frame.len();
    }

    fn lost(&mut self, first_missing_seq: u32) {
        self.lost.push(first_missing_seq);
    }
}

/// C++ `feed` with its default payload of 100 bytes.
fn feed(b: &mut Buffer, s: &mut Sink, seq: u32, keyframe: bool, now: i64) {
    feed_sized(b, s, seq, keyframe, now, 100);
}

/// C++ `feed` with an explicit payload.
fn feed_sized(b: &mut Buffer, s: &mut Sink, seq: u32, keyframe: bool, now: i64, payload: usize) {
    b.on_frame(
        &header(seq, keyframe),
        frame_bytes(seq, payload, 0xAB),
        now,
        s,
    );
}

/// C++ `test_in_order`.
#[test]
fn in_order() {
    let mut b = Buffer::default();
    let mut s = Sink::default();
    feed(&mut b, &mut s, 100, true, T0);
    feed(&mut b, &mut s, 101, false, T0 + 33 * MS);
    feed(&mut b, &mut s, 102, false, T0 + 66 * MS);
    assert_eq!(s.delivered, [100, 101, 102], "in-order: delivery order");
    assert!(s.lost.is_empty(), "in-order: spurious loss report");
    assert_eq!(b.held_frames(), 0, "in-order: nothing should be held");
    assert_eq!(b.held_bytes(), 0, "in-order: nothing should be held");
    assert!(b.has_baseline(), "in-order: baseline");
    assert_eq!(b.last_delivered(), 102, "in-order: baseline");
    assert_eq!(s.delivered_bytes, 3 * FRAME, "in-order: delivered bytes");
}

/// C++ `test_hold_then_fill`.
#[test]
fn hold_then_fill() {
    let mut b = Buffer::default();
    let mut s = Sink::default();
    feed(&mut b, &mut s, 10, true, T0);
    feed(&mut b, &mut s, 12, false, T0 + 10 * MS);
    feed(&mut b, &mut s, 13, false, T0 + 20 * MS);
    assert_eq!(s.delivered, [10], "hold: newer frames delivered over a gap");
    assert_eq!(b.held_frames(), 2, "hold: held accounting");
    assert_eq!(b.held_bytes(), 2 * FRAME, "hold: held accounting");
    // The timer has not expired yet.
    b.poll(T0 + 100 * MS, &mut s);
    assert_eq!(s.delivered, [10], "hold: poll gave up too early");
    assert!(s.lost.is_empty(), "hold: poll gave up too early");
    feed(&mut b, &mut s, 11, false, T0 + 120 * MS);
    assert_eq!(s.delivered, [10, 11, 12, 13], "hold: fill did not drain");
    assert!(s.lost.is_empty(), "hold: fill reported a loss");
    assert_eq!(b.held_frames(), 0, "hold: buffer not empty after drain");
    assert_eq!(b.held_bytes(), 0, "hold: buffer not empty after drain");
}

/// C++ `test_hold_then_timeout`.
#[test]
fn hold_then_timeout() {
    let mut b = Buffer::default();
    let mut s = Sink::default();
    feed(&mut b, &mut s, 10, true, T0);
    feed(&mut b, &mut s, 12, false, T0 + 10 * MS);
    feed(&mut b, &mut s, 13, false, T0 + 40 * MS);
    b.poll(T0 + 159 * MS, &mut s);
    assert_eq!(s.delivered, [10], "timeout: gave up too early");
    assert!(s.lost.is_empty(), "timeout: gave up too early");
    b.poll(T0 + 160 * MS, &mut s);
    assert_eq!(s.lost, [11], "timeout: recovery not requested");
    assert!(b.needs_keyframe(), "timeout: recovery not requested");
    assert_eq!(
        s.delivered,
        [10],
        "timeout: broken deltas advanced the decode baseline"
    );
    assert_eq!(
        b.last_delivered(),
        10,
        "timeout: broken deltas advanced the decode baseline"
    );
    // The chain up to 10 is intact, so the late delta itself resumes
    // playback.
    feed(&mut b, &mut s, 11, false, T0 + 170 * MS);
    assert_eq!(
        s.delivered,
        [10, 11, 12, 13],
        "timeout: late delta did not resume the intact chain"
    );
    assert!(
        !b.needs_keyframe(),
        "timeout: late delta did not resume the intact chain"
    );
    feed(&mut b, &mut s, 11, true, T0 + 180 * MS);
    assert_eq!(
        s.delivered,
        [10, 11, 12, 13],
        "timeout: stale keyframe delivered"
    );
    // Filling a later gap partially must not restart its timer.
    feed(&mut b, &mut s, 16, false, T0 + 300 * MS);
    feed(&mut b, &mut s, 15, false, T0 + 400 * MS);
    b.poll(T0 + 449 * MS, &mut s);
    assert_eq!(s.lost, [11], "timeout: second gap expired too early");
    b.poll(T0 + 450 * MS, &mut s);
    b.poll(T0 + 800 * MS, &mut s);
    assert_eq!(s.lost, [11, 14], "timeout: loss repeated");
    assert!(b.needs_keyframe(), "timeout: second gap not in recovery");
    assert_eq!(b.held_frames(), 2, "timeout: held successors discarded");
    feed(&mut b, &mut s, 14, true, T0 + 810 * MS);
    feed(&mut b, &mut s, 15, false, T0 + 820 * MS);
    assert_eq!(
        s.delivered,
        [10, 11, 12, 13, 14, 15, 16],
        "timeout: recovery keyframe did not drain held successors"
    );
    assert!(
        !b.needs_keyframe(),
        "timeout: recovery keyframe did not drain held successors"
    );
}

/// C++ `test_abort_resolves_gap`.
#[test]
fn abort_resolves_gap() {
    let mut b = Buffer::default();
    let mut s = Sink::default();
    feed(&mut b, &mut s, 10, true, T0);
    feed(&mut b, &mut s, 12, false, T0 + 10 * MS);
    b.on_frame_aborted(11, T0 + 20 * MS, &mut s);
    assert_eq!(s.lost, [11], "abort: missing frame did not enter recovery");
    assert_eq!(
        s.delivered,
        [10],
        "abort: missing frame did not enter recovery"
    );
    assert!(
        b.needs_keyframe(),
        "abort: missing frame did not enter recovery"
    );
    b.on_frame_aborted(11, T0 + 30 * MS, &mut s);
    b.on_frame_aborted(5, T0 + 30 * MS, &mut s);
    b.on_frame_aborted(20, T0 + 30 * MS, &mut s);
    assert_eq!(
        s.lost,
        [11],
        "abort: repeated or unrelated abort reported loss"
    );
    feed(&mut b, &mut s, 13, true, T0 + 40 * MS);
    b.on_frame_aborted(14, T0 + 50 * MS, &mut s);
    assert_eq!(
        s.lost,
        [11, 14],
        "abort: tail abort lost the last usable baseline"
    );
    assert_eq!(
        b.last_delivered(),
        13,
        "abort: tail abort lost the last usable baseline"
    );
    assert!(
        b.needs_keyframe(),
        "abort: tail abort lost the last usable baseline"
    );
    feed(&mut b, &mut s, 16, false, T0 + 60 * MS);
    feed(&mut b, &mut s, 17, false, T0 + 60 * MS);
    b.on_frame_aborted(17, T0 + 70 * MS, &mut s);
    assert_eq!(b.held_frames(), 1, "abort: held frame not removed");
    assert_eq!(b.held_bytes(), FRAME, "abort: held frame not removed");
    feed(&mut b, &mut s, 15, true, T0 + 80 * MS);
    assert_eq!(
        s.delivered,
        [10, 13, 15, 16],
        "abort: recovery keyframe did not resume delivery"
    );
    assert!(
        !b.needs_keyframe(),
        "abort: recovery keyframe did not resume delivery"
    );
}

/// C++ `test_keyframe_over_gap`.
#[test]
fn keyframe_over_gap() {
    let mut b = Buffer::default();
    let mut s = Sink::default();
    feed(&mut b, &mut s, 10, true, T0);
    feed(&mut b, &mut s, 12, false, T0 + 10 * MS);
    feed(&mut b, &mut s, 13, false, T0 + 20 * MS);
    // Behind a second gap, newer than the keyframe.
    feed(&mut b, &mut s, 21, false, T0 + 30 * MS);
    // Keyframe over the gap 11.
    feed(&mut b, &mut s, 20, true, T0 + 40 * MS);
    // The keyframe re-anchors the decoder by itself: no loss report (which
    // would only trigger a pointless keyframe request).
    assert!(
        s.lost.is_empty(),
        "keyframe: a gap closed by a keyframe must not be reported"
    );
    assert_eq!(
        s.delivered,
        [10, 20, 21],
        "keyframe: not delivered immediately with its successors"
    );
    assert_eq!(
        b.held_frames(),
        0,
        "keyframe: older held frames not discarded"
    );
    assert_eq!(
        b.held_bytes(),
        0,
        "keyframe: older held frames not discarded"
    );
    // A late pre-keyframe frame is stale.
    feed(&mut b, &mut s, 11, false, T0 + 50 * MS);
    feed(&mut b, &mut s, 13, false, T0 + 50 * MS);
    assert_eq!(s.delivered, [10, 20, 21], "keyframe: stale frame delivered");
    assert_eq!(b.last_delivered(), 21, "keyframe: baseline");
    // A later gap that has to be resumed at a delta frame is still
    // reported.
    feed(&mut b, &mut s, 23, false, T0 + 60 * MS);
    b.poll(T0 + 210 * MS, &mut s); // 150 ms after 23 arrived
    assert_eq!(s.lost, [22], "keyframe: later delta-frame gap not reported");
    assert_eq!(
        s.delivered,
        [10, 20, 21],
        "keyframe: later gap forwarded a broken delta"
    );
    assert!(
        b.needs_keyframe(),
        "keyframe: later gap forwarded a broken delta"
    );
    feed(&mut b, &mut s, 22, true, T0 + 220 * MS);
    assert_eq!(
        s.delivered,
        [10, 20, 21, 22, 23],
        "keyframe: late recovery keyframe did not drain its successor"
    );
}

/// C++ `test_late_frames_never_restart`.
#[test]
fn late_frames_never_restart() {
    let mut b = Buffer::default();
    let mut s = Sink::default();
    feed(&mut b, &mut s, 5000, true, T0);
    feed(&mut b, &mut s, 5002, false, T0 + 10 * MS);
    feed(&mut b, &mut s, 0, true, T0 + 20 * MS);
    feed(&mut b, &mut s, 1, false, T0 + 21 * MS);
    feed(&mut b, &mut s, 4700, false, T0 + 22 * MS);
    assert_eq!(
        s.delivered,
        [5000],
        "late: old streams reset the active decode baseline"
    );
    assert_eq!(
        b.last_delivered(),
        5000,
        "late: old streams reset the active decode baseline"
    );
    assert_eq!(
        b.held_frames(),
        1,
        "late: old streams reset the active decode baseline"
    );
    feed(&mut b, &mut s, 5001, false, T0 + 30 * MS);
    assert_eq!(
        s.delivered,
        [5000, 5001, 5002],
        "late: delayed frames disrupted the current chain"
    );
    assert!(
        s.lost.is_empty(),
        "late: delayed frames disrupted the current chain"
    );
    b.reset();
    feed(&mut b, &mut s, 0, true, T0 + 40 * MS);
    assert_eq!(
        s.delivered,
        [5000, 5001, 5002, 0],
        "late: explicit share restart did not reset the baseline"
    );
}

/// C++ `test_startup_reordering`.
#[test]
fn startup_reordering() {
    let mut b = Buffer::default();
    let mut s = Sink::default();
    feed(&mut b, &mut s, 12, false, T0);
    feed(&mut b, &mut s, 11, false, T0 + 5 * MS);
    feed(&mut b, &mut s, 12, false, T0 + 6 * MS);
    assert!(!b.has_baseline(), "startup: a delta committed the baseline");
    assert!(
        s.delivered.is_empty(),
        "startup: a delta committed the baseline"
    );
    assert_eq!(b.held_frames(), 2, "startup: duplicate was retained");
    feed(&mut b, &mut s, 10, true, T0 + 20 * MS);
    assert_eq!(
        s.delivered,
        [10, 11, 12],
        "startup: delayed first keyframe and successors not delivered in order"
    );
    assert!(s.lost.is_empty(), "startup: spurious loss");
    assert_eq!(b.held_bytes(), 0, "startup: successors still held");

    // The first observed frame can be after the u32 wrap.
    b.reset();
    let mut s = Sink::default();
    feed(&mut b, &mut s, 0, false, T0);
    feed(&mut b, &mut s, 1, false, T0 + MS);
    feed(&mut b, &mut s, u32::MAX, true, T0 + 2 * MS);
    assert_eq!(s.delivered, [u32::MAX, 0, 1], "startup: wrap-safe order");
    assert!(s.lost.is_empty(), "startup: wrap-safe order");
}

/// C++ `test_startup_bounds`.
#[test]
fn startup_bounds() {
    let cfg = VideoFrameReorderConfig {
        max_held_frames: 2,
        max_bytes: 250,
        ..VideoFrameReorderConfig::default()
    };
    let mut b = Buffer::new(cfg);
    let mut s = Sink::default();
    for seq in 1..=20_u32 {
        feed(&mut b, &mut s, seq, false, T0 + i64::from(seq) * MS);
    }
    assert!(!b.has_baseline(), "startup: unbounded delta accumulation");
    assert!(
        b.held_frames() <= 2,
        "startup: unbounded delta accumulation"
    );
    assert!(
        b.held_bytes() <= 250,
        "startup: unbounded delta accumulation"
    );
    assert!(
        s.delivered.is_empty(),
        "startup: unbounded delta accumulation"
    );
    b.poll(T0 + 200 * MS, &mut s);
    assert_eq!(b.held_bytes(), 0, "startup: timed-out deltas retained");
    assert_eq!(b.held_frames(), 0, "startup: timed-out deltas retained");
    assert!(
        s.lost.is_empty(),
        "startup: timed-out deltas reported as a decode gap"
    );
    feed_sized(&mut b, &mut s, 30, false, T0 + 210 * MS, 1000);
    assert_eq!(b.held_bytes(), 0, "startup: oversize delta retained");
    feed(&mut b, &mut s, 31, true, T0 + 220 * MS);
    assert_eq!(
        s.delivered,
        [31],
        "startup: keyframe could not recover after overflow"
    );
}

/// C++ `test_u32_wrap`.
#[test]
fn u32_wrap() {
    let mut b = Buffer::default();
    let mut s = Sink::default();
    let max = u32::MAX;
    feed(&mut b, &mut s, max - 1, true, T0);
    feed(&mut b, &mut s, 1, false, T0 + 10 * MS); // held (gap: max, 0)
    feed(&mut b, &mut s, max, false, T0 + 20 * MS);
    assert_eq!(s.delivered, [max - 1, max], "wrap: pre-wrap frame");
    feed(&mut b, &mut s, 0, false, T0 + 30 * MS);
    assert_eq!(
        s.delivered,
        [max - 1, max, 0, 1],
        "wrap: 0xFFFFFFFF -> 0 not treated as consecutive"
    );
    assert!(s.lost.is_empty(), "wrap: state");
    assert_eq!(b.held_frames(), 0, "wrap: state");
    // Frames from before the wrap are stale, not a counter reset.
    feed(&mut b, &mut s, max - 100, false, T0 + 40 * MS);
    assert_eq!(
        s.delivered,
        [max - 1, max, 0, 1],
        "wrap: pre-wrap frame delivered after wrap"
    );
    assert_eq!(
        b.last_delivered(),
        1,
        "wrap: baseline reset by a stale pre-wrap frame"
    );
    // A stale frame far before the wrap is still stale.
    feed(&mut b, &mut s, max - 5000, false, T0 + 40 * MS);
    assert_eq!(
        b.last_delivered(),
        1,
        "wrap: far pre-wrap frame treated as a restart"
    );
    assert_eq!(
        s.delivered,
        [max - 1, max, 0, 1],
        "wrap: far pre-wrap frame treated as a restart"
    );
    feed(&mut b, &mut s, 2, false, T0 + 50 * MS);
    assert_eq!(
        s.delivered,
        [max - 1, max, 0, 1, 2],
        "wrap: continuation after wrap"
    );
}

/// C++ `test_duplicates_and_old`.
#[test]
fn duplicates_and_old() {
    let mut b = Buffer::default();
    let mut s = Sink::default();
    feed(&mut b, &mut s, 10, true, T0);
    feed(&mut b, &mut s, 11, false, T0 + 10 * MS);
    feed(&mut b, &mut s, 11, false, T0 + 11 * MS); // duplicate of the last delivered
    feed(&mut b, &mut s, 10, true, T0 + 12 * MS); // old keyframe
    feed(&mut b, &mut s, 9, false, T0 + 12 * MS); // older
    assert_eq!(
        s.delivered,
        [10, 11],
        "duplicates: old or duplicate frame delivered"
    );
    feed(&mut b, &mut s, 13, false, T0 + 20 * MS);
    feed(&mut b, &mut s, 13, false, T0 + 21 * MS); // duplicate of a held frame
    assert_eq!(
        b.held_frames(),
        1,
        "duplicates: duplicate held frame stored twice"
    );
    assert_eq!(
        b.held_bytes(),
        FRAME,
        "duplicates: duplicate held frame stored twice"
    );
    feed(&mut b, &mut s, 12, false, T0 + 30 * MS);
    assert_eq!(s.delivered, [10, 11, 12, 13], "duplicates: drain");
    assert!(s.lost.is_empty(), "duplicates: spurious loss");
}

/// C++ `test_max_held_frames_overflow`.
#[test]
fn max_held_frames_overflow() {
    let cfg = VideoFrameReorderConfig {
        max_held_frames: 3,
        max_hold_ms: 10_000,
        ..VideoFrameReorderConfig::default()
    };
    let mut b = Buffer::new(cfg);
    let mut s = Sink::default();
    feed(&mut b, &mut s, 10, true, T0);
    for seq in 12..=14_u32 {
        feed(&mut b, &mut s, seq, false, T0 + i64::from(seq) * MS);
    }
    assert_eq!(b.held_frames(), 3, "overflow: below limit");
    assert!(s.lost.is_empty(), "overflow: below limit");
    feed(&mut b, &mut s, 15, false, T0 + 15 * MS);
    assert_eq!(s.lost, [11], "overflow: gap not reported");
    assert_eq!(
        s.delivered,
        [10],
        "overflow: broken deltas advanced the baseline"
    );
    assert!(b.needs_keyframe(), "overflow: not in recovery");
    // The newest frame is dropped: the oldest ones are what the missing
    // frame (or a keyframe at it) resumes from.
    assert_eq!(b.held_frames(), 3, "overflow: bounded recovery accounting");
    assert_eq!(
        b.held_bytes(),
        3 * FRAME,
        "overflow: bounded recovery accounting"
    );
    feed(&mut b, &mut s, 11, false, T0 + 20 * MS);
    assert_eq!(
        s.delivered,
        [10, 11, 12, 13, 14],
        "overflow: the late frame did not resume the retained chain"
    );
    assert_eq!(
        b.held_frames(),
        0,
        "overflow: the late frame did not resume the retained chain"
    );
    assert!(
        !b.needs_keyframe(),
        "overflow: the late frame did not resume the retained chain"
    );
}

/// C++ `test_max_bytes_overflow`.
#[test]
fn max_bytes_overflow() {
    let cfg = VideoFrameReorderConfig {
        max_bytes: 1000,
        max_hold_ms: 10_000,
        ..VideoFrameReorderConfig::default()
    };
    let mut b = Buffer::new(cfg);
    let mut s = Sink::default();
    feed(&mut b, &mut s, 10, true, T0);
    feed_sized(&mut b, &mut s, 12, false, T0 + MS, 400);
    feed_sized(&mut b, &mut s, 13, false, T0 + 2 * MS, 400);
    assert_eq!(b.held_bytes(), 828, "bytes: accounting");
    feed_sized(&mut b, &mut s, 14, false, T0 + 3 * MS, 400);
    assert_eq!(s.lost, [11], "bytes: overflow not reported");
    assert_eq!(s.delivered, [10], "bytes: overflow advanced the baseline");
    assert_eq!(
        b.held_bytes(),
        828,
        "bytes: overflow did not retain bounded recovery deltas"
    );
    feed_sized(&mut b, &mut s, 12, true, T0 + 4 * MS, 400);
    assert_eq!(s.delivered, [10, 12, 13], "bytes: recovery did not drain");
    assert_eq!(b.held_bytes(), 0, "bytes: recovery did not drain");
}

/// C++ `test_reset`.
#[test]
fn reset() {
    let mut b = Buffer::default();
    let mut s = Sink::default();
    feed(&mut b, &mut s, 10, true, T0);
    feed(&mut b, &mut s, 12, false, T0 + MS);
    b.reset();
    assert!(!b.has_baseline(), "reset: state");
    assert_eq!(b.held_frames(), 0, "reset: state");
    assert_eq!(b.held_bytes(), 0, "reset: state");
    feed(&mut b, &mut s, 3, true, T0 + 2 * MS); // new share keyframe
    assert_eq!(s.delivered, [10, 3], "reset: first frame after reset");
    assert!(s.lost.is_empty(), "reset: first frame after reset");
    // The old held frame is now a "newer with gap" frame; it is held, not
    // delivered.
    feed(&mut b, &mut s, 12, false, T0 + 3 * MS);
    assert_eq!(s.delivered, [10, 3], "reset: stale frame handling");
    assert_eq!(b.held_frames(), 1, "reset: stale frame handling");
}

/// C++ `test_delayed_recovery_keyframes`.
#[test]
fn delayed_recovery_keyframes() {
    let mut b = Buffer::default();
    let mut s = Sink::default();
    feed(&mut b, &mut s, 100, true, T0);
    // A large recovery keyframe completes after more than eight small
    // deltas. Repeating this pattern used to advance past every recovery
    // point forever.
    let bounds = VideoFrameReorderConfig::default();
    for round in 0..20_u32 {
        let key = 101 + round * 20;
        let now = T0 + i64::from(round) * 500 * MS;
        for delta in 1..=10_u32 {
            feed(
                &mut b,
                &mut s,
                key + delta,
                false,
                now + i64::from(delta) * MS,
            );
        }
        feed_sized(&mut b, &mut s, key, true, now + 200 * MS, 60_000);
        assert!(
            s.delivered.contains(&key),
            "recovery: delayed keyframe discarded after delta overflow"
        );
        assert!(
            b.held_frames() <= bounds.max_held_frames,
            "recovery: buffer exceeded its bounds"
        );
        assert!(
            b.held_bytes() <= bounds.max_bytes,
            "recovery: buffer exceeded its bounds"
        );
    }
}

/// C++ `test_recovery_wrap_and_independent_viewers`.
#[test]
fn recovery_wrap_and_independent_viewers() {
    let mut slow = Buffer::default();
    let mut healthy = Buffer::default();
    let mut stalled = Sink::default();
    let mut playing = Sink::default();
    let base = u32::MAX - 2;
    feed(&mut slow, &mut stalled, base, true, T0);
    feed(&mut healthy, &mut playing, base, true, T0);
    feed(&mut healthy, &mut playing, base + 1, false, T0 + MS);
    feed(&mut healthy, &mut playing, base + 2, false, T0 + 2 * MS);
    feed(&mut slow, &mut stalled, 0, false, T0 + 3 * MS);
    slow.poll(T0 + 160 * MS, &mut stalled);
    assert!(
        slow.needs_keyframe(),
        "recovery: the stalled viewer did not enter recovery"
    );
    assert!(
        !healthy.needs_keyframe(),
        "recovery: one viewer's loss affected another viewer"
    );
    feed(&mut slow, &mut stalled, base - 100, true, T0 + 161 * MS);
    feed(&mut slow, &mut stalled, base, true, T0 + 162 * MS);
    assert_eq!(
        stalled.delivered,
        [base],
        "recovery: stale keyframe rolled back the stream"
    );
    feed(&mut slow, &mut stalled, u32::MAX, true, T0 + 163 * MS);
    assert_eq!(
        stalled.delivered,
        [base, u32::MAX, 0],
        "recovery: delayed keyframe across wrap did not drain"
    );
    assert!(
        !slow.needs_keyframe(),
        "recovery: delayed keyframe across wrap did not drain"
    );
    feed(&mut slow, &mut stalled, 1, false, T0 + 164 * MS);
    assert_eq!(
        stalled.delivered,
        [base, u32::MAX, 0, 1],
        "recovery: playback did not continue after recovery"
    );
    slow.reset();
    assert!(slow.needs_keyframe(), "recovery: reset state");
    assert!(!slow.has_baseline(), "recovery: reset state");
}

/// C++ `test_retransmitted_frame_after_timeout_resumes`.
#[test]
fn retransmitted_frame_after_timeout_resumes() {
    const FRAME_US: i64 = 16_667;
    let mut b = Buffer::default();
    let mut s = Sink::default();
    feed(&mut b, &mut s, 0, true, T0);
    for seq in 2..=15_u32 {
        let now = T0 + i64::from(seq) * FRAME_US;
        feed(&mut b, &mut s, seq, false, now);
        b.poll(now, &mut s);
    }
    assert_eq!(
        s.lost,
        [1],
        "retransmit: gap past the hold time did not hedge with one keyframe request"
    );
    assert_eq!(
        s.delivered,
        [0],
        "retransmit: gap past the hold time delivered broken deltas"
    );
    feed(&mut b, &mut s, 1, false, T0 + 250 * MS);
    assert_eq!(
        s.delivered,
        (0..=15).collect::<Vec<u32>>(),
        "retransmit: late frame did not resume the intact chain"
    );
    assert!(
        !b.needs_keyframe(),
        "retransmit: recovered chain still waits for a keyframe"
    );
    assert_eq!(
        b.held_frames(),
        0,
        "retransmit: recovered chain still waits for a keyframe"
    );
    feed(&mut b, &mut s, 1, true, T0 + 400 * MS);
    feed(&mut b, &mut s, 16, false, T0 + 410 * MS);
    assert_eq!(
        s.delivered.last(),
        Some(&16),
        "retransmit: stale recovery keyframe disturbed playback"
    );
    assert_eq!(
        s.delivered.len(),
        17,
        "retransmit: stale recovery keyframe disturbed playback"
    );
}

/// C++ `test_rtt_scaled_hold`: the hold follows the path RTT. A
/// retransmission at 200 ms RTT needs more than the 150 ms floor, and must
/// not be mistaken for a lost frame.
#[test]
fn rtt_scaled_hold() {
    let mut b = Buffer::default();
    assert_eq!(b.hold_us(), 150 * MS, "rtt: floor while the RTT is unknown");
    b.set_rtt(200_000);
    assert_eq!(b.hold_us(), 700 * MS, "rtt: 3 x RTT + 100 ms");
    b.set_rtt(2_000_000);
    assert_eq!(b.hold_us(), 1500 * MS, "rtt: capped");
    b.set_rtt(200_000);
    let mut s = Sink::default();
    feed(&mut b, &mut s, 10, true, T0);
    feed(&mut b, &mut s, 12, false, T0 + 10 * MS);
    b.poll(T0 + 600 * MS, &mut s);
    assert!(
        s.lost.is_empty(),
        "rtt: a retransmission in flight was reported as lost"
    );
    feed(&mut b, &mut s, 11, false, T0 + 650 * MS);
    assert_eq!(s.delivered, [10, 11, 12], "rtt: late frame did not resume");
    assert!(s.lost.is_empty(), "rtt: late frame did not resume");
    feed(&mut b, &mut s, 14, false, T0 + 700 * MS);
    b.poll(T0 + 1400 * MS, &mut s);
    assert_eq!(
        s.lost,
        [13],
        "rtt: a real gap is still reported after the hold"
    );
}

/// C++ `test_keyframe_in_flight_suppresses_loss`: a newer keyframe already
/// arriving repairs a gap by itself. No keyframe request, and the owner's
/// retry stays quiet while it arrives.
#[test]
fn keyframe_in_flight_suppresses_loss() {
    let mut b = Buffer::default();
    let mut s = Sink::default();
    feed(&mut b, &mut s, 10, true, T0);
    b.on_frame_started(&header(13, true), T0 + 5 * MS);
    feed(&mut b, &mut s, 12, false, T0 + 10 * MS);
    b.poll(T0 + 200 * MS, &mut s);
    assert!(
        s.lost.is_empty(),
        "inflight: gap reported although a keyframe is arriving"
    );
    assert!(
        b.needs_keyframe(),
        "inflight: must wait for the arriving keyframe"
    );
    assert!(
        !b.should_request_keyframe(T0 + 200 * MS),
        "inflight: must wait for the arriving keyframe, not request another"
    );
    feed(&mut b, &mut s, 13, true, T0 + 300 * MS);
    assert_eq!(
        s.delivered,
        [10, 13],
        "inflight: the keyframe did not resume delivery"
    );
    assert!(
        !b.needs_keyframe(),
        "inflight: the keyframe did not resume delivery"
    );
    assert!(
        !b.keyframe_in_flight(T0 + 300 * MS),
        "inflight: the delivered keyframe is still tracked"
    );
    // An old keyframe header changes nothing.
    b.on_frame_started(&header(5, true), T0 + 310 * MS);
    assert!(
        !b.keyframe_in_flight(T0 + 310 * MS),
        "inflight: stale keyframe tracked"
    );
}

/// C++ `test_inflight_keyframe_aborted`: the keyframe we waited for is
/// aborted, so the gap is reported at once.
#[test]
fn inflight_keyframe_aborted() {
    let mut b = Buffer::default();
    let mut s = Sink::default();
    feed(&mut b, &mut s, 10, true, T0);
    b.on_frame_started(&header(13, true), T0);
    feed(&mut b, &mut s, 12, false, T0 + 10 * MS);
    b.poll(T0 + 200 * MS, &mut s);
    assert!(s.lost.is_empty(), "inflight abort: reported too early");
    b.on_frame_aborted(13, T0 + 210 * MS, &mut s);
    assert_eq!(
        s.lost,
        [11],
        "inflight abort: the gap was not reported once the keyframe was lost"
    );
    assert!(
        b.should_request_keyframe(T0 + 210 * MS),
        "inflight abort: the gap was not reported once the keyframe was lost"
    );
}

/// C++ `test_inflight_keyframe_expires`: a keyframe stream that never
/// completes stops being trusted.
#[test]
fn inflight_keyframe_expires() {
    let mut b = Buffer::default();
    let mut s = Sink::default();
    feed(&mut b, &mut s, 10, true, T0);
    b.on_frame_started(&header(12, true), T0);
    b.on_frame_aborted(11, T0 + 5 * MS, &mut s);
    assert!(s.lost.is_empty(), "expire: abort with a keyframe arriving");
    assert!(b.needs_keyframe(), "expire: abort with a keyframe arriving");
    b.poll(T0 + 1_000 * MS, &mut s);
    assert!(
        s.lost.is_empty(),
        "expire: gave up on the keyframe too early"
    );
    b.poll(T0 + 2_100 * MS, &mut s);
    assert_eq!(
        s.lost,
        [11],
        "expire: a stuck keyframe stream kept the request quiet"
    );
    assert!(
        b.should_request_keyframe(T0 + 2_100 * MS),
        "expire: a stuck keyframe stream kept the request quiet"
    );
}

/// C++ `test_remembered_abort`: an aborted frame ahead of the chain fails
/// as soon as the chain reaches it.
#[test]
fn remembered_abort() {
    let mut b = Buffer::default();
    let mut s = Sink::default();
    feed(&mut b, &mut s, 10, true, T0);
    b.on_frame_aborted(13, T0 + 5 * MS, &mut s);
    assert!(
        s.lost.is_empty(),
        "remembered: reported before the chain got there"
    );
    feed(&mut b, &mut s, 11, false, T0 + 10 * MS);
    feed(&mut b, &mut s, 12, false, T0 + 20 * MS);
    assert_eq!(s.delivered, [10, 11, 12], "remembered: delivery");
    assert_eq!(
        s.lost,
        [13],
        "remembered: reaching the aborted frame did not request a keyframe"
    );
    assert!(
        b.needs_keyframe(),
        "remembered: reaching the aborted frame did not request a keyframe"
    );
    feed(&mut b, &mut s, 14, false, T0 + 30 * MS);
    assert_eq!(
        s.delivered,
        [10, 11, 12],
        "remembered: a broken delta was delivered"
    );
}

/// The defaults of `VideoFrameReorderConfig` in `video_frame_reorder.h`, and
/// what the constructor does to a configuration that makes no sense.
#[test]
fn config_defaults_and_normalisation() {
    let cfg = VideoFrameReorderConfig::default();
    assert_eq!(cfg.min_hold_ms, 150);
    assert_eq!(cfg.max_hold_ms, 1500);
    assert_eq!(cfg.rtt_hold_factor, 3);
    assert_eq!(cfg.hold_extra_ms, 100);
    assert_eq!(cfg.max_held_frames, 240);
    assert_eq!(cfg.max_bytes, 8 * 1024 * 1024);

    // No room for a frame becomes room for one; a cap below the floor
    // becomes the floor.
    let mut b = Buffer::new(VideoFrameReorderConfig {
        max_held_frames: 0,
        min_hold_ms: 400,
        max_hold_ms: 100,
        ..cfg
    });
    assert_eq!(b.hold_us(), 400 * MS);
    b.set_rtt(10_000_000);
    assert_eq!(b.hold_us(), 400 * MS);
    let mut s = Sink::default();
    feed(&mut b, &mut s, 10, true, T0);
    feed(&mut b, &mut s, 12, false, T0 + MS);
    assert_eq!(b.held_frames(), 1);
    feed(&mut b, &mut s, 13, false, T0 + 2 * MS);
    assert_eq!(b.held_frames(), 1);
    assert_eq!(s.lost, [11]);
}

// ---------------------------------------------------------------------------
// Not in the C++ file: paths its tests leave uncovered. The expectations
// were checked against the C++ with the differential driver (see
// `differential.rs`).
// ---------------------------------------------------------------------------

/// The keyframe that kept a gap quiet is the missing frame itself, and it
/// is aborted: the gap is reported at once, not at the next poll
/// (`VideoFrameReorderBuffer::on_frame_aborted`, the branch of the next
/// expected frame).
#[test]
fn inflight_keyframe_that_is_the_next_frame_is_aborted() {
    let mut b = Buffer::default();
    let mut s = Sink::default();
    feed(&mut b, &mut s, 10, true, T0);
    b.on_frame_started(&header(11, true), T0);
    feed(&mut b, &mut s, 12, false, T0 + 10 * MS);
    b.poll(T0 + 200 * MS, &mut s);
    assert!(s.lost.is_empty(), "a keyframe is arriving");
    assert!(b.needs_keyframe());
    assert!(!b.should_request_keyframe(T0 + 200 * MS));
    b.on_frame_aborted(11, T0 + 210 * MS, &mut s);
    assert_eq!(s.lost, [11]);
    assert!(b.should_request_keyframe(T0 + 210 * MS));
    b.poll(T0 + 220 * MS, &mut s);
    assert_eq!(s.lost, [11], "reported once");
    assert_eq!(b.held_frames(), 1);
}

/// 64 aborted frames ahead of the chain are remembered; one more pushes
/// the oldest out, and the chain then waits for that frame like for any
/// other (`MAX_ABORTED_TRACKED`).
#[test]
fn remembers_64_aborted_frames() {
    for (count, remembered) in [(64, true), (65, false)] {
        let mut b = Buffer::default();
        let mut s = Sink::default();
        feed(&mut b, &mut s, 10, true, T0);
        for i in 0..count {
            b.on_frame_aborted(13 + 2 * i, T0 + MS, &mut s);
        }
        feed(&mut b, &mut s, 11, false, T0 + 2 * MS);
        feed(&mut b, &mut s, 12, false, T0 + 3 * MS);
        b.poll(T0 + 400 * MS, &mut s);
        assert_eq!(s.delivered, [10, 11, 12]);
        if remembered {
            assert_eq!(s.lost, [13], "{count} aborts: 13 is known to be gone");
            assert!(b.needs_keyframe());
        } else {
            assert!(s.lost.is_empty(), "{count} aborts: 13 was forgotten");
            assert!(!b.needs_keyframe());
        }
    }
}

/// An aborted frame the chain has moved past is forgotten and makes room:
/// it does not push out one that is still ahead.
#[test]
fn forgets_aborts_the_chain_has_passed() {
    let mut b = Buffer::default();
    let mut s = Sink::default();
    feed(&mut b, &mut s, 10, true, T0);
    b.on_frame_aborted(30, T0, &mut s);
    b.on_frame_aborted(12, T0, &mut s);
    // A keyframe over the gap: 12 is behind the chain now.
    feed(&mut b, &mut s, 20, true, T0 + MS);
    // With 30, these fill the list exactly.
    for i in 0..63 {
        b.on_frame_aborted(40 + i, T0 + 2 * MS, &mut s);
    }
    for seq in 21..=29 {
        feed(&mut b, &mut s, seq, false, T0 + 3 * MS);
    }
    assert_eq!(s.delivered.last(), Some(&29));
    assert_eq!(s.lost, [30], "30 is still remembered");
}
