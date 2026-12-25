//! The send controller and the frames an encoder held back and gives all at
//! once: they do not keep out the frames after them, unless the link turns
//! out to be too slow.

use parties_media::{SEND_BURST_MS, SEND_DEFAULT_RTT_US, VideoSendController};

const MS: i64 = 1_000;

/// The bytes of a millisecond at the default bitrate, 2 Mbit/s.
const BYTES_PER_MS: usize = 250;

/// What may be outstanding without a burst: the round trip that is assumed
/// at first, and the budget of 120 ms.
const ALLOWED: usize = 170 * BYTES_PER_MS;

const FRAME: usize = 40 * BYTES_PER_MS;

/// The encoder gives the frame it owes and `late` more at once, at 0.
fn after_a_burst(late: usize) -> VideoSendController {
    let mut controller = VideoSendController::default();
    controller.tick(0);
    controller.on_enqueued(FRAME);
    for _ in 0..late {
        controller.on_burst_enqueued(FRAME);
    }
    controller.tick(0);
    controller
}

#[test]
fn the_frame_after_a_burst_is_admitted_before_anything_is_acknowledged() {
    let mut controller = after_a_burst(6);
    let outstanding = 7 * FRAME;
    assert!(outstanding > ALLOWED);
    // They are outstanding, and nothing hides it.
    assert_eq!(controller.outstanding_bytes(), outstanding as i64);
    assert!(controller.admit_frame());

    // The same bytes given one for each frame that was admitted are a queue.
    let mut controller = VideoSendController::default();
    controller.on_enqueued(outstanding);
    controller.tick(0);
    assert!(!controller.admit_frame());
}

#[test]
fn a_burst_that_stays_under_way_is_a_queue_like_any_other() {
    let mut controller = after_a_burst(6);
    let rtt_us = i64::from(SEND_DEFAULT_RTT_US);
    // 280 ms are outstanding, 170 are allowed and 240 are left out; after a
    // round trip half a millisecond less in each.
    let refused_us = rtt_us + 2 * (170 + 240 - 280) * MS;
    let mut now_us = 0;
    while now_us < refused_us {
        assert!(controller.admit_frame(), "at {now_us}");
        now_us += 10 * MS;
        controller.tick(now_us);
    }
    controller.tick(refused_us + MS);
    assert!(!controller.admit_frame());
    // Later only what is allowed without a burst.
    controller.tick(rtt_us + 1_000 * MS);
    controller.on_completed(7 * FRAME - ALLOWED - 1);
    assert!(!controller.admit_frame());
    controller.on_completed(1);
    assert!(controller.admit_frame());
}

#[test]
fn no_burst_opens_the_queue_further_than_its_bound() {
    let mut controller = VideoSendController::default();
    let most = ALLOWED + SEND_BURST_MS as usize * BYTES_PER_MS;
    controller.on_burst_enqueued(most);
    assert!(controller.admit_frame());
    controller.on_enqueued(1);
    assert!(!controller.admit_frame());
    // Neither do several.
    controller.on_burst_enqueued(FRAME);
    controller.on_completed(FRAME);
    assert!(!controller.admit_frame());
}

#[test]
fn what_was_acknowledged_of_a_burst_leaves_no_room_behind() {
    for cleared in [false, true] {
        let mut controller = after_a_burst(6);
        if cleared {
            controller.clear_outstanding();
        } else {
            controller.on_completed(7 * FRAME);
        }
        controller.on_enqueued(ALLOWED + 1);
        assert!(!controller.admit_frame(), "{cleared}");
    }
}

#[test]
fn burst_after_burst_is_bounded_and_drains() {
    // An encoder that gives two for every other frame, over a link that
    // takes nothing.
    let mut controller = VideoSendController::default();
    let most = (ALLOWED + SEND_BURST_MS as usize * BYTES_PER_MS) as i64;
    let mut admitted = 0;
    for turn in 0..200 {
        controller.tick(turn * 33 * MS);
        if controller.admit_frame() {
            assert!(controller.outstanding_bytes() <= most);
            admitted += 1;
            controller.on_enqueued(FRAME);
            controller.on_burst_enqueued(FRAME);
        }
    }
    assert!(admitted > 0);
    assert!(controller.outstanding_bytes() <= most + 2 * FRAME as i64);
    assert!(!controller.admit_frame());
}
