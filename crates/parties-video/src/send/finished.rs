//! The way of an access unit from the encoder to the transport, and the
//! units the encoder finished besides the one a call gave: after a hitch
//! of the graphics card there are several at once.
//!
//! They are taken before and after every encode and on every turn of the
//! encode thread, so a unit that is done waits for no later frame. While
//! the source gives none, the encoder is asked for what it still has
//! ([`VideoEncoder::ask_finished`](parties_encdec::VideoEncoder::ask_finished))
//! after each [`ENCODE_TICK`](crate::limits::ENCODE_TICK), on which the
//! thread wakes anyway.

use parties_encdec::{EncodedFrame, EncoderInfo};

use super::{SendCore, SendShared};
use crate::clock::now_us;
use crate::stats::SendDrop;
use crate::sync::lock;

impl SendCore {
    /// The source gave no frame: the encoder is asked for the frames it
    /// has inside.
    pub(super) fn ask_encoder(&mut self) {
        let asked = self
            .encoder
            .as_mut()
            .map_or(Ok(()), |active| active.encoder.ask_finished());
        if let Err(error) = asked {
            self.on_encode_error(&error);
        }
    }

    /// Hands over every unit that is done, the oldest first.
    pub(super) fn send_finished(&mut self, shared: &SendShared) {
        while let Some(active) = &mut self.encoder
            && let Some(unit) = active.encoder.take_finished()
        {
            let info = active.info;
            // One call that gave nothing was counted for it.
            self.drops.take_back(SendDrop::EncoderSkipped);
            if unit.keyframe
                && self
                    .keyframe_awaited
                    .is_some_and(|asked| unit.timestamp >= asked)
            {
                self.keyframe_awaited = None;
            }
            self.hand_over(shared, unit, info, now_us());
        }
    }

    /// One unit of the encoder goes to the transport.
    pub(super) fn hand_over(
        &mut self,
        shared: &SendShared,
        unit: EncodedFrame,
        info: EncoderInfo,
        now: i64,
    ) {
        self.frames_encoded = self.frames_encoded.saturating_add(1);
        if self.refusal.holding() {
            // A late unit of a frame from before the hold: the server would
            // refuse it too. It keeps its number, as one that cannot be sent.
            self.frame_seq = self.frame_seq.wrapping_add(1);
            self.drops.add(SendDrop::LimitHold);
            return;
        }
        if let Some(keyframe_seq) = self.send(unit, info, now)
            && self.refusal.on_keyframe_sent(keyframe_seq, now)
        {
            // The keyframe of a hold answers the viewers' requests of this
            // second as well.
            lock(&shared.keyframe_gate).note_forced(now);
        }
    }
}
