//! The hitches and bursts of a busy graphics card with the connection behind
//! the encoder, in made-up time: the real send controller, frames of the
//! size the bitrate makes them, and a link that carries so much a second and
//! acknowledges a round trip later. What the card does is told, what the
//! link does is not.

use std::collections::VecDeque;

use parties_encdec::rate_control::make_stream_cbr_rate_control;
use parties_media::video_send_controller::SEND_BURST_MS;
use parties_media::{
    ConnectionStatsSample, SEND_QUEUE_BUDGET_MS, VideoSendController, VideoSendControllerConfig,
    VideoSendStats,
};

use super::hitch::{Busy, Encoder, HITCH_US, Loop, share_through};
use super::*;

/// The ceiling of the shares, and their frame rate
/// ([`Shared::starts`]).
const BITRATE: u32 = 20_000_000;
const TARGET_FPS: u32 = 60;

/// The way of the frames to the server.
pub(super) struct Path {
    controller: VideoSendController,
    source_fps: i64,
    link_bps: i64,
    rtt_us: i64,
    /// When the link will have carried all it was given.
    free_us: i64,
    /// What is not acknowledged: when it will be, and its bytes.
    under_way: VecDeque<(i64, usize)>,
    units_since_asked: u32,
    /// For each frame that was admitted, when and what was outstanding.
    admitted: Vec<(i64, i64)>,
}

impl Path {
    /// A link of `link_bps` for a source of `source_fps` a second.
    fn new(source_fps: i64, link_bps: i64, rtt_us: i64) -> Self {
        Self {
            controller: VideoSendController::new(VideoSendControllerConfig {
                target_bitrate_bps: BITRATE,
                ..VideoSendControllerConfig::default()
            }),
            source_fps,
            link_bps,
            rtt_us,
            free_us: 0,
            under_way: VecDeque::new(),
            units_since_asked: 0,
            admitted: Vec::new(),
        }
    }

    /// A link that is never the reason for anything.
    pub(super) fn with_room(source_fps: i64) -> Self {
        Self::new(source_fps, 10 * i64::from(BITRATE), 20_000)
    }

    /// The bytes of a frame: its share of the bitrate, and no more than the
    /// encoders are told a frame may have.
    fn frame_bytes(&self) -> i64 {
        let bitrate = self.controller.bitrate_bps();
        let most = make_stream_cbr_rate_control(bitrate, TARGET_FPS).max_frame_bits;
        (i64::from(bitrate) / self.source_fps).min(i64::from(most)) / 8
    }

    /// The encoder gave a frame at `now_us`, and it goes out.
    pub(super) fn send(&mut self, now_us: i64) {
        let bytes = self.frame_bytes();
        self.free_us = self.free_us.max(now_us) + bytes * 8 * SECOND_US / self.link_bps;
        let bytes = usize::try_from(bytes).unwrap();
        self.under_way
            .push_back((self.free_us + self.rtt_us, bytes));
        if self.units_since_asked == 0 {
            self.controller.on_enqueued(bytes);
        } else {
            self.controller.on_burst_enqueued(bytes);
        }
        self.units_since_asked += 1;
    }

    /// What was acknowledged by `now_us`.
    pub(super) fn feedback(&mut self, now_us: i64) {
        while let Some((_, bytes)) = self.under_way.pop_front_if(|(at_us, _)| *at_us <= now_us) {
            self.controller.on_completed(bytes);
        }
        self.controller.on_connection_stats(
            now_us,
            &ConnectionStatsSample {
                rtt_us: u32::try_from(self.rtt_us).unwrap(),
                ..ConnectionStatsSample::default()
            },
        );
        self.controller.tick(now_us);
    }

    /// Whether the frame of `now_us` may be encoded.
    pub(super) fn admits(&mut self, now_us: i64) -> bool {
        self.units_since_asked = 0;
        let admitted = self.controller.admit_frame();
        if admitted {
            let outstanding = self.controller.outstanding_bytes();
            self.admitted.push((now_us, outstanding));
        }
        admitted
    }

    pub(super) fn stats(&self) -> VideoSendStats {
        self.controller.stats()
    }
}

/// What the ceiling carries in `time_us`, in bytes.
fn bytes_in(time_us: i64) -> i64 {
    i64::from(BITRATE) * time_us / 8 / SECOND_US
}

const QUEUE_BUDGET_US: i64 = SEND_QUEUE_BUDGET_MS as i64 * 1_000;
const BURST_US: i64 = SEND_BURST_MS as i64 * 1_000;

/// A link of `percent` of the ceiling.
fn link(source_fps: i64, percent: i64, rtt_us: i64) -> Path {
    Path::new(source_fps, i64::from(BITRATE) * percent / 100, rtt_us)
}

#[test]
fn a_card_busy_in_bursts_is_told_over_a_link_with_room() {
    // The loops, the rates and the part of each second for which a card is
    // held that make a share fall behind.
    let cases = [
        (Loop::Collects, 20, 400_000),
        (Loop::Collects, 30, 600_000),
        (Loop::Collects, 60, 400_000),
        (Loop::Collects, 60, 800_000),
        (Loop::TakesOne, 30, 800_000),
        (Loop::TakesOne, 60, 800_000),
    ];
    for (how, fps, for_us) in cases {
        for percent in [150, 200, 400] {
            for rtt_us in [2_000, 40_000, 150_000] {
                let what = format!("{how:?}, {fps}, {for_us}, {percent} %, {rtt_us}");
                let busy = Busy::each(SECOND_US, HITCH_US, for_us);
                let encoder = Encoder::new(how, 4_000, busy);
                let path = link(fps, percent, rtt_us);
                let (shared, _) = share_through(encoder, path, fps, 40);
                assert_eq!(shared.turned(), [Turn::Began], "{what}");
                assert_eq!(shared.watch.state().notices, 1, "{what}");
                // No picture is lost because those of the burst are still
                // under way.
                let refused = shared.stats.drops.get(SendDrop::Admission);
                assert_eq!(refused, 0, "{what}");
            }
        }
    }
}

#[test]
fn a_link_too_slow_for_the_share_is_not_told_after_a_hitch() {
    for how in [Loop::Collects, Loop::TakesOne] {
        for fps in [30, 60] {
            for percent in [20, 40, 60, 80] {
                for rtt_us in [2_000, 40_000, 150_000] {
                    let what = format!("{how:?}, {fps}, {percent} %, {rtt_us}");
                    let encoder = Encoder::new(how, 4_000, Busy::once(HITCH_US, SECOND_US));
                    let path = link(fps, percent, rtt_us);
                    let (shared, thread) = share_through(encoder, path, fps, 40);
                    assert!(shared.turns.is_empty(), "{what}: {:?}", shared.turns);
                    let refused = shared.stats.drops.get(SendDrop::Admission);
                    assert!(refused > 0, "{what}");
                    // What waits for the link stays bounded, right after the
                    // hitch by a burst more, and soon as before it.
                    let allowed = bytes_in(rtt_us + QUEUE_BUDGET_US);
                    let over_us = HITCH_US + SECOND_US;
                    let burst = over_us..over_us + rtt_us + 2 * BURST_US;
                    for (at_us, outstanding) in &thread.path.admitted {
                        let more = if burst.contains(at_us) { BURST_US } else { 0 };
                        assert!(
                            *outstanding <= allowed + bytes_in(more),
                            "{what}: {outstanding} at {at_us}"
                        );
                    }
                }
            }
        }
    }
}

#[test]
fn bursts_over_a_link_too_slow_for_the_share_are_not_told() {
    for how in [Loop::Collects, Loop::TakesOne] {
        for fps in [30, 60] {
            for for_us in [400_000, 800_000] {
                for rtt_us in [2_000, 40_000, 150_000] {
                    let what = format!("{how:?}, {fps}, {for_us}, {rtt_us}");
                    let busy = Busy::each(SECOND_US, HITCH_US, for_us);
                    let encoder = Encoder::new(how, 4_000, busy);
                    let (shared, _) = share_through(encoder, link(fps, 20, rtt_us), fps, 40);
                    assert!(shared.turns.is_empty(), "{what}: {:?}", shared.turns);
                }
            }
        }
    }
}
