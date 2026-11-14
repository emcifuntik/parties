//! The real-time datagram backlog gate. Port of
//! `tests/datagram_backlog_test.cpp`: one test per C++ test function, with
//! the same times and the same expectations. The name of the C++ function
//! is above each test.

mod common;

use common::MS;
use parties_media::{DatagramBacklogLimits, DatagramSendBacklog};

const T0: i64 = 5_000_000;
const LIMITS: DatagramBacklogLimits = DatagramBacklogLimits {
    max_queued: 8,
    max_delay_us: 200 * MS,
    holdoff_us: 100 * MS,
};

/// C++ `test_empty_admits`: an idle connection admits everything and
/// reports nothing queued.
#[test]
fn empty_admits() {
    let mut b = DatagramSendBacklog::new(LIMITS);
    assert!(b.admit(T0), "empty: must admit");
    assert_eq!(b.queued(), 0, "empty: nothing queued");
    assert_eq!(b.head_wait_us(T0), 0, "empty: no wait");
    assert_eq!(b.dropped(), 0, "empty: no drops");
}

/// C++ `test_healthy_flow_never_drops`: each datagram leaves the queue
/// within a millisecond.
#[test]
fn healthy_flow_never_drops() {
    let mut b = DatagramSendBacklog::new(LIMITS);
    for i in 0..1000 {
        let t = T0 + i * 20 * MS;
        assert!(b.admit(t), "healthy: a fresh datagram must be admitted");
        b.on_queued(t);
        b.on_dequeued(t + MS, Some(MS));
    }
    assert_eq!(b.queued(), 0, "healthy: queue must be empty");
    assert_eq!(b.dropped(), 0, "healthy: no drops");
}

/// C++ `test_short_wait_admits`: a short wait for the congestion window (a
/// few ms behind video) is normal and must not cost voice.
#[test]
fn short_wait_admits() {
    let mut b = DatagramSendBacklog::new(LIMITS);
    b.on_queued(T0);
    b.on_queued(T0 + 5 * MS);
    // One written after 30 ms, one still queued.
    b.on_dequeued(T0 + 30 * MS, Some(30 * MS));
    assert!(b.admit(T0 + 40 * MS), "short wait: must admit");
}

/// C++ `test_stall_stops_admission`: a stalled path (outage, unvalidated
/// path) reports no SENT at all. Admission stops once the head has waited
/// `max_delay_us`, which bounds the stale burst after recovery.
#[test]
fn stall_stops_admission() {
    let mut b = DatagramSendBacklog::new(LIMITS);
    b.on_queued(T0);
    assert!(b.admit(T0 + 100 * MS), "stall: 100 ms must still admit");
    b.on_queued(T0 + 100 * MS);
    assert_eq!(
        b.head_wait_us(T0 + 199 * MS),
        199 * MS,
        "stall: head wait counts from the queue's last progress"
    );
    assert!(
        !b.admit(T0 + 200 * MS),
        "stall: 200 ms without progress must drop"
    );
    assert_eq!(b.dropped(), 1, "stall: the refusal must be counted");

    // Recovery: the backlog drains, the stream data that waited behind it
    // gets a holdoff's worth of the path, then media flows again.
    b.on_dequeued(T0 + 900 * MS, Some(900 * MS));
    assert!(
        !b.admit(T0 + 901 * MS),
        "stall: a 900 ms-old datagram still queued must keep dropping"
    );
    b.on_dequeued(T0 + 901 * MS, Some(801 * MS));
    assert_eq!(b.queued(), 0, "stall: queue must be drained");
    assert!(
        !b.admit(T0 + 902 * MS),
        "stall: the first chance after draining must start the holdoff"
    );
    assert!(
        !b.admit(T0 + 1001 * MS),
        "stall: media must hold off for holdoff_us"
    );
    assert!(
        b.admit(T0 + 1002 * MS),
        "stall: media resumes after the holdoff"
    );
    b.on_queued(T0 + 1002 * MS);
    assert!(
        b.admit(T0 + 1003 * MS),
        "stall: the previous busy period's wait must not leak into a new one"
    );
}

/// C++ `test_standing_queue_drops`: on a slow path datagrams keep leaving
/// (recent progress) but each one waited too long. Admission stops until
/// the queue drains.
#[test]
fn standing_queue_drops() {
    let mut b = DatagramSendBacklog::new(LIMITS);
    for i in 0..4 {
        b.on_queued(T0 + i * 20 * MS);
    }
    b.on_dequeued(T0 + 260 * MS, Some(260 * MS));
    assert!(
        !b.admit(T0 + 261 * MS),
        "standing: a 260 ms queueing delay must drop"
    );
    b.on_dequeued(T0 + 262 * MS, Some(242 * MS));
    b.on_dequeued(T0 + 263 * MS, Some(223 * MS));
    b.on_dequeued(T0 + 264 * MS, Some(204 * MS));
    assert!(
        !b.admit(T0 + 265 * MS),
        "standing: draining after drops must start the holdoff"
    );
    assert!(
        b.admit(T0 + 365 * MS),
        "standing: media resumes after the holdoff"
    );
}

/// C++ `test_no_holdoff`: without a holdoff a drained queue admits at once.
#[test]
fn no_holdoff() {
    let mut b = DatagramSendBacklog::new(DatagramBacklogLimits {
        max_queued: 8,
        max_delay_us: 200 * MS,
        holdoff_us: 0,
    });
    b.on_queued(T0);
    assert!(
        !b.admit(T0 + 250 * MS),
        "no holdoff: a stale queue must still drop"
    );
    b.on_dequeued(T0 + 260 * MS, Some(260 * MS));
    assert!(
        b.admit(T0 + 261 * MS),
        "no holdoff: a drained queue must admit at once"
    );
}

/// C++ `test_count_cap`: a burst that fills the queue faster than one flush
/// drains it.
#[test]
fn count_cap() {
    let mut b = DatagramSendBacklog::new(LIMITS);
    for _ in 0..LIMITS.max_queued {
        assert!(b.admit(T0), "cap: below the cap must admit");
        b.on_queued(T0);
    }
    assert!(
        !b.admit(T0),
        "cap: a full queue must drop even with no wait yet"
    );
    b.on_dequeued(T0 + MS, Some(MS));
    assert!(b.admit(T0 + MS), "cap: one slot freed must admit");
    for _ in 0..LIMITS.max_queued - 1 {
        b.on_dequeued(T0 + 2 * MS, Some(2 * MS));
    }
    assert_eq!(b.queued(), 0, "cap: queue must be drained");
    assert!(
        b.admit(T0 + 3 * MS),
        "cap: a burst the path kept up with must not trigger a holdoff"
    );
}

/// C++ `test_failed_and_canceled`: a failed send queued nothing; a cancel
/// leaves without a wait sample. The C++ passes a negative wait for a
/// cancel; here that is `None`.
#[test]
fn failed_and_canceled() {
    let mut b = DatagramSendBacklog::new(LIMITS);
    b.on_queued(T0);
    b.on_send_failed();
    assert_eq!(b.queued(), 0, "failed: must undo on_queued");
    b.on_queued(T0);
    b.on_queued(T0);
    // Canceled: progress, but no wait sample.
    b.on_dequeued(T0 + 500 * MS, None);
    assert_eq!(b.queued(), 1, "canceled: must leave the queue");
    assert_eq!(
        b.head_wait_us(T0 + 500 * MS),
        0,
        "canceled: must not report a wait it never measured"
    );
}

/// The C++ call of `test_failed_and_canceled` itself, `on_dequeued(t, -1)`:
/// a negative wait inside `Some` is ignored like `None`.
#[test]
fn negative_wait_is_no_sample() {
    let mut b = DatagramSendBacklog::new(LIMITS);
    b.on_queued(T0);
    b.on_queued(T0);
    b.on_dequeued(T0 + 500 * MS, Some(-1));
    assert_eq!(b.queued(), 1);
    assert_eq!(b.head_wait_us(T0 + 500 * MS), 0);
}

/// C++ `test_reset`: a new connection starts with an empty queue; the drop
/// count is cumulative so callers can log deltas across reconnects.
#[test]
fn reset() {
    let mut b = DatagramSendBacklog::new(LIMITS);
    b.on_queued(T0);
    b.on_queued(T0);
    let _ = b.admit(T0 + 300 * MS);
    let drops = b.dropped();
    b.reset();
    assert_eq!(b.queued(), 0, "reset: queue must be empty");
    assert_eq!(b.head_wait_us(T0 + 300 * MS), 0, "reset: no wait");
    assert_eq!(b.dropped(), drops, "reset: dropped() is cumulative");
    assert!(b.admit(T0 + 301 * MS), "reset: must admit");
}

/// The defaults of the C++ header and the limits its two users pass
/// (`client/src/net_client_msquic.cpp`, `server/include/server/session.h`).
#[test]
fn limits_are_the_cpp_ones() {
    assert_eq!(
        DatagramBacklogLimits::default(),
        DatagramBacklogLimits {
            max_queued: 32,
            max_delay_us: 200_000,
            holdoff_us: 100_000,
        }
    );
    assert_eq!(
        DatagramBacklogLimits::CLIENT,
        DatagramBacklogLimits::default()
    );
    assert_eq!(
        DatagramBacklogLimits::SERVER,
        DatagramBacklogLimits {
            max_queued: 64,
            max_delay_us: 200_000,
            holdoff_us: 100_000,
        }
    );
    assert_eq!(
        DatagramSendBacklog::default().limits(),
        &DatagramBacklogLimits::default()
    );
}
