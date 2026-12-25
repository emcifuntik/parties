//! The statistics the encode thread publishes ([`SendStats`]).

use std::sync::atomic::Ordering;

use super::{ScalerState, SendCore, SendShared};
use crate::limits::STATS_INTERVAL_US;
use crate::source_rates::SourceCounts;
use crate::stats::{SendDrop, SendStats};
use crate::sync::lock;

impl SendCore {
    /// Publishes the statistics at `now`, not more often than every
    /// [`STATS_INTERVAL_US`] unless with `force`.
    pub(super) fn publish_stats(&mut self, shared: &SendShared, now: i64, force: bool) {
        if !force
            && self
                .last_stats_us
                .is_some_and(|last| now.saturating_sub(last) < STATS_INTERVAL_US)
        {
            return;
        }
        self.last_stats_us = Some(now);
        self.sent.roll(now);
        self.encode_time.roll(now);
        let paced = shared.frames_paced.load(Ordering::Acquire);
        let delivered = shared.frames_delivered.load(Ordering::Acquire);
        let delivery = lock(&shared.delivery).stats(now);
        self.source_rates.roll(
            now,
            SourceCounts {
                paced,
                delivered,
                still_us: delivery.still_us,
            },
        );
        let mut drops = self.drops;
        drops.add_n(
            SendDrop::Pacing,
            shared.drops_pacing.load(Ordering::Acquire),
        );
        drops.add_n(
            SendDrop::TooSmall,
            shared.drops_too_small.load(Ordering::Acquire),
        );
        drops.add_n(
            SendDrop::Superseded,
            shared.drops_superseded.load(Ordering::Acquire),
        );
        let (width, height) = self
            .encoder
            .as_ref()
            .map_or((0, 0), |active| (active.info.width, active.info.height));
        let stats = SendStats {
            at_us: now,
            width,
            height,
            target_fps: shared.fps.load(Ordering::Acquire),
            target_bitrate_bps: self.target_bps,
            fps_delivered: self.source_rates.fps_delivered,
            fps_captured: self.source_rates.fps_captured,
            fps_moving: self.source_rates.fps_moving,
            moving_share: self.source_rates.moving_share,
            delivery,
            fps_sent: self.sent.events_per_s(),
            bitrate_sent_bps: self.sent.bits_per_s(),
            encoder: self.encoder.as_ref().map(|active| active.info),
            software_fallback: self.use_software,
            encoders_created: self.encoders_created,
            frames_delivered: delivered,
            frames_paced: paced,
            frames_repeated: shared.frames_repeated.load(Ordering::Acquire),
            frames_held: shared.frames_held.load(Ordering::Acquire),
            pacer_stalls: shared.pacer_stalls.load(Ordering::Acquire),
            frames_submitted: self.frames_submitted,
            frames_encoded: self.frames_encoded,
            frames_sent: self.frames_sent,
            keyframes_sent: self.keyframes_sent,
            keyframe_requests: shared.keyframe_requests.load(Ordering::Acquire),
            keyframe_requests_coalesced: shared.keyframe_requests_coalesced.load(Ordering::Acquire),
            refusal_episodes: shared.refusal_episodes.load(Ordering::Acquire),
            holding: self.refusal.holding(),
            drops,
            encode_mean_us: self.encode_time.mean_us(),
            encode_max_us: self.encode_time.max_us(),
            handover: self.handover.stats(now),
            controller: self.controller.stats(),
            peak_outstanding_bytes: self.peak_outstanding,
            gpu_frames_scaled: self.gpu_scaled,
            scaler_memory_bytes: match &self.scaler {
                ScalerState::Ready(scaler) => scaler.memory_bytes(),
                ScalerState::Idle | ScalerState::Unavailable => 0,
            },
            scaler_given_up: self.scaler_factory.is_some()
                && matches!(self.scaler, ScalerState::Unavailable),
        };
        *lock(&shared.stats) = stats;
    }
}
