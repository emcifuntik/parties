//! The rules for a decoder that falls behind its stream. Port of
//! `client/include/client/video_decode_backlog.h`.
//!
//! A decoder slower than its stream builds a queue. Three rules keep the
//! picture current, and one keeps them from making things worse:
//!
//! - **Trim** ([`trim_to_latest_keyframe`]): a queue longer than
//!   [`DECODE_BACKLOG_WARNING_FRAMES`] keeps only the newest independently
//!   decodable chain.
//! - **Hard limit** ([`should_resync_decode_backlog`]): a delta chain
//!   longer than [`DECODE_BACKLOG_HARD_LIMIT_FRAMES`] with no keyframe to
//!   jump to is flushed, and a keyframe is requested.
//! - **Age** ([`should_resync_stale_decode_backlog`]): so is a queue whose
//!   oldest frame waited [`DECODE_BACKLOG_MAX_AGE_US`].
//! - **Anti-flap** ([`StaleFlushTracker`]): a decoder that is persistently
//!   too slow would turn every flush into a keyframe request (flush,
//!   keyframe, backlog, flush, at about 1 Hz, spiking the publisher's
//!   bitrate for every viewer). Only the first
//!   [`STALE_FLUSH_KEYFRAME_LIMIT`] flushes in a row request one; after that
//!   the stream asks at most every [`STALE_FLUSH_SLOW_REQUEST_US`], until
//!   the decoder demonstrably keeps up again.
//!
//! A decoder that has not produced a picture since it was made is cold,
//! not behind: the rules leave its backlog alone.

use std::collections::VecDeque;

pub use crate::limits::{
    DECODE_BACKLOG_HARD_LIMIT_FRAMES, DECODE_BACKLOG_MAX_AGE_US, DECODE_BACKLOG_WARNING_FRAMES,
};

/// Flushes in a row that may still request a keyframe
/// (`kVideoDecodeStaleFlushPliLimit`).
pub const STALE_FLUSH_KEYFRAME_LIMIT: u32 = 2;

/// The keyframe cadence of a stream whose decoder is too slow, in
/// microseconds: 5 s (`kVideoDecodeStaleFlushSlowPliUs`).
pub const STALE_FLUSH_SLOW_REQUEST_US: i64 = 5_000_000;

/// A run of flushes ends once a frame is decoded in sequence this long
/// after decoding resumed, in microseconds: 4 s
/// (`kVideoDecodeStaleFlushRecoveryUs`). It must not exceed the safety
/// keyframe interval of the encoders (checked below).
pub const STALE_FLUSH_RECOVERY_US: i64 = 4_000_000;

const _: () = assert!(
    STALE_FLUSH_RECOVERY_US <= parties_media::VIDEO_KEYFRAME_INTERVAL_MS as i64 * 1000,
    "the recovery window must fit in the keyframe safety interval"
);

/// What [`trim_to_latest_keyframe`] did.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct BacklogTrim {
    /// Whether the queue holds a keyframe.
    pub found_keyframe: bool,
    /// How many frames before the newest keyframe were dropped.
    pub dropped: usize,
}

/// Keeps the newest independently decodable chain: everything from the
/// newest keyframe on. A queue without a keyframe is left intact, because
/// every delta frame in it is still needed.
pub fn trim_to_latest_keyframe<T>(
    frames: &mut VecDeque<T>,
    is_keyframe: impl Fn(&T) -> bool,
) -> BacklogTrim {
    match frames.iter().rposition(is_keyframe) {
        Some(newest) => {
            frames.drain(..newest);
            BacklogTrim {
                found_keyframe: true,
                dropped: newest,
            }
        }
        None => BacklogTrim::default(),
    }
}

/// Whether a trimmed queue of `retained_frames` is a sustained overload to
/// flush: the decoder is warm, there is no keyframe to jump to, and the
/// delta chain is longer than [`DECODE_BACKLOG_HARD_LIMIT_FRAMES`].
#[must_use]
pub const fn should_resync_decode_backlog(
    retained_frames: usize,
    found_keyframe: bool,
    decoder_ready: bool,
) -> bool {
    decoder_ready && !found_keyframe && retained_frames > DECODE_BACKLOG_HARD_LIMIT_FRAMES
}

/// Whether a queue whose oldest frame arrived at `oldest_arrival_us` is too
/// old at `now_us`: the decoder is warm, there is no keyframe to jump to,
/// and it waited [`DECODE_BACKLOG_MAX_AGE_US`].
#[must_use]
pub const fn should_resync_stale_decode_backlog(
    oldest_arrival_us: i64,
    now_us: i64,
    found_keyframe: bool,
    decoder_ready: bool,
) -> bool {
    decoder_ready
        && !found_keyframe
        && now_us.saturating_sub(oldest_arrival_us) >= DECODE_BACKLOG_MAX_AGE_US
}

/// Whether the `consecutive_flushes`-th flush in a row may still request a
/// keyframe.
#[must_use]
pub const fn should_request_keyframe_after_stale_flush(consecutive_flushes: u32) -> bool {
    consecutive_flushes <= STALE_FLUSH_KEYFRAME_LIMIT
}

/// The anti-flap state of one stream (`VideoDecodeStaleFlushTracker`).
/// Pure; the owner serialises the calls.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct StaleFlushTracker {
    /// Flushes since the decoder last kept up.
    pub stale_flushes_in_a_row: u32,
    /// When decoding resumed after the last flush. `None`: not yet.
    resumed_us: Option<i64>,
    /// The last keyframe request of this run.
    requested_us: Option<i64>,
}

impl StaleFlushTracker {
    /// Records a whole-queue flush at `now_us`. `true` when this flush may
    /// request a keyframe.
    pub const fn on_stale_flush(&mut self, now_us: i64) -> bool {
        self.stale_flushes_in_a_row = self.stale_flushes_in_a_row.saturating_add(1);
        self.resumed_us = None;
        let request = should_request_keyframe_after_stale_flush(self.stale_flushes_in_a_row);
        if request {
            self.requested_us = Some(now_us);
        }
        request
    }

    /// While suppressed: `true` (and recorded) when the slow cadence
    /// allows the next request.
    pub fn take_slow_request(&mut self, now_us: i64) -> bool {
        if self
            .requested_us
            .is_some_and(|last| now_us.saturating_sub(last) < STALE_FLUSH_SLOW_REQUEST_US)
        {
            return false;
        }
        self.requested_us = Some(now_us);
        true
    }

    /// A frame was decoded at `now_us`. `recovery`: it is the keyframe the
    /// gate waited for, which resumes decoding but proves nothing about the
    /// decoder's speed. A frame decoded [`STALE_FLUSH_RECOVERY_US`] after
    /// decoding resumed ends the run.
    pub fn on_frame_decoded(&mut self, now_us: i64, recovery: bool) {
        if self.stale_flushes_in_a_row == 0 {
            return;
        }
        let resumed = match self.resumed_us {
            Some(resumed) if !recovery => resumed,
            _ => {
                self.resumed_us = Some(now_us);
                return;
            }
        };
        if now_us.saturating_sub(resumed) >= STALE_FLUSH_RECOVERY_US {
            self.stale_flushes_in_a_row = 0;
            self.resumed_us = None;
        }
    }

    /// Whether keyframe requests are suppressed: the stream asks only at
    /// the slow cadence.
    #[must_use]
    pub const fn suppressed(&self) -> bool {
        !should_request_keyframe_after_stale_flush(self.stale_flushes_in_a_row)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn trimming_keeps_the_newest_chain() {
        let mut queue: VecDeque<(u32, bool)> =
            (0..20).map(|seq| (seq, seq == 4 || seq == 12)).collect();
        let trim = trim_to_latest_keyframe(&mut queue, |f| f.1);
        assert_eq!(
            trim,
            BacklogTrim {
                found_keyframe: true,
                dropped: 12
            }
        );
        assert_eq!(queue.front(), Some(&(12, true)));
        assert_eq!(queue.len(), 8);

        let mut deltas: VecDeque<(u32, bool)> = (0..20).map(|seq| (seq, false)).collect();
        assert_eq!(
            trim_to_latest_keyframe(&mut deltas, |f| f.1),
            BacklogTrim::default()
        );
        assert_eq!(deltas.len(), 20);
    }

    #[test]
    fn the_hard_limit_and_the_age() {
        let limit = DECODE_BACKLOG_HARD_LIMIT_FRAMES;
        assert!(!should_resync_decode_backlog(limit, false, true));
        assert!(should_resync_decode_backlog(limit + 1, false, true));
        assert!(!should_resync_decode_backlog(limit + 1, true, true));
        assert!(
            !should_resync_decode_backlog(limit + 1, false, false),
            "cold"
        );

        let age = DECODE_BACKLOG_MAX_AGE_US;
        assert!(!should_resync_stale_decode_backlog(0, age - 1, false, true));
        assert!(should_resync_stale_decode_backlog(0, age, false, true));
        assert!(!should_resync_stale_decode_backlog(0, age, true, true));
        assert!(!should_resync_stale_decode_backlog(0, age, false, false));
    }

    #[test]
    fn flushes_in_a_row_stop_requesting_then_ask_slowly() {
        let mut tracker = StaleFlushTracker::default();
        assert!(!tracker.suppressed());
        assert!(tracker.on_stale_flush(0));
        assert!(tracker.on_stale_flush(1_000_000));
        assert!(!tracker.on_stale_flush(2_000_000), "the third is held back");
        assert!(tracker.suppressed());
        assert!(!tracker.take_slow_request(3_000_000));
        assert!(tracker.take_slow_request(1_000_000 + STALE_FLUSH_SLOW_REQUEST_US));
        assert!(!tracker.take_slow_request(2_000_000 + STALE_FLUSH_SLOW_REQUEST_US));
    }

    #[test]
    fn keeping_up_ends_the_run() {
        let mut tracker = StaleFlushTracker::default();
        tracker.on_stale_flush(0);
        tracker.on_stale_flush(0);
        tracker.on_stale_flush(0);
        assert!(tracker.suppressed());
        // The recovery keyframe resumes decoding; it proves nothing.
        tracker.on_frame_decoded(10_000_000, true);
        tracker.on_frame_decoded(10_000_000 + STALE_FLUSH_RECOVERY_US - 1, false);
        assert!(tracker.suppressed());
        tracker.on_frame_decoded(10_000_000 + STALE_FLUSH_RECOVERY_US, false);
        assert!(!tracker.suppressed());
        assert_eq!(tracker.stale_flushes_in_a_row, 0);
        // A flush during the recovery window starts over.
        tracker.on_stale_flush(20_000_000);
        tracker.on_frame_decoded(20_100_000, true);
        tracker.on_stale_flush(21_000_000);
        tracker.on_frame_decoded(21_000_000 + STALE_FLUSH_RECOVERY_US, false);
        assert_eq!(tracker.stale_flushes_in_a_row, 2, "resumed only now");
    }
}
