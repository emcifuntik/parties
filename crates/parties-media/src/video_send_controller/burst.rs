//! What of a burst is not held against the frames after it.

use super::{SEND_BURST_MS, bytes_in};

/// The frames an encoder held back and gave all at once, as far as
/// admission leaves them out of what is outstanding. See
/// [`on_burst_enqueued`](super::VideoSendController::on_burst_enqueued).
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Burst {
    bytes: i64,
    /// Up to when `bytes` was lowered. `None`: no tick saw the burst yet.
    drained_us: Option<i64>,
}

impl Burst {
    /// The bytes that are left out now.
    pub(super) const fn bytes(self) -> i64 {
        self.bytes
    }

    /// `bytes` more, at `bitrate_bps`.
    pub(super) fn add(&mut self, bytes: i64, bitrate_bps: u32) {
        if self.bytes == 0 {
            self.drained_us = None;
        }
        self.bytes = self.bytes.saturating_add(bytes);
        self.limit(bitrate_bps);
    }

    /// Leaves out no more than [`SEND_BURST_MS`] of `bitrate_bps`. For every
    /// change of the bitrate: when it falls, less is left out.
    pub(super) fn limit(&mut self, bitrate_bps: u32) {
        let most = bytes_in(bitrate_bps, i64::from(SEND_BURST_MS) * 1000);
        self.bytes = self.bytes.min(most);
    }

    /// No more is outstanding than this: what was acknowledged is not left
    /// out for longer.
    pub(super) fn keep_at_most(&mut self, outstanding: i64) {
        self.bytes = self.bytes.min(outstanding);
    }

    /// `now_us` has come. The first acknowledgement takes `in_flight_us`;
    /// from then on half of `bitrate_bps` is taken off: what a link that
    /// carries half as much again has left beside the frames that follow.
    pub(super) fn drain(&mut self, now_us: i64, bitrate_bps: u32, in_flight_us: i64) {
        if self.bytes == 0 {
            return;
        }
        let from_us = *self
            .drained_us
            .get_or_insert(now_us.saturating_add(in_flight_us));
        let gone = bytes_in(bitrate_bps / 2, now_us.saturating_sub(from_us));
        // Less than a byte: the time counts on.
        if gone > 0 {
            self.bytes = self.bytes.saturating_sub(gone).max(0);
            self.drained_us = Some(now_us);
        }
    }
}
