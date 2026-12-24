//! A share whose computer does not keep up with it: its watch is asked
//! ([`LagWatch`](crate::video::falling_behind::LagWatch)), and what
//! changed is in the row of the share and in the log.

use parties_video::SendDrop;
use parties_video::clock::now_us;

use super::super::task::SessionTask;
use super::log::{Millis, Rate, share_name};
use crate::video::ShareKind;
use crate::video::falling_behind::Turn;

impl SessionTask {
    /// Shows the watch of a share that runs the statistics of its
    /// pipeline.
    pub(super) fn video_keeps_up(&mut self, kind: ShareKind) {
        let slot = &mut self.video.slots[kind.index()];
        let Some(running) = &slot.running else {
            return;
        };
        let stats = running.pipeline.stats();
        let Some(turn) = slot.lag.observe(now_us(), kind, &stats) else {
            return;
        };
        self.video.stale = true;
        tracing::info!(
            session = self.id.get(),
            share = share_name(kind),
            fps_paced = %Rate(stats.fps_captured),
            fps_sent = %Rate(stats.fps_sent),
            superseded = stats.drops.get(SendDrop::Superseded),
            handover_ms = %Millis(stats.handover.mean_us),
            handover_ms_max = %Millis(stats.handover.max_us),
            handover_stalls = stats.handover.stalls,
            encode_ms = %Millis(stats.encode_mean_us),
            encode_ms_max = %Millis(stats.encode_max_us),
            notices = slot.lag.state().notices,
            "{}",
            match turn {
                Turn::Began => "a share falls behind: the computer is too busy for it",
                Turn::Ended => "a share keeps up again",
            }
        );
    }
}
