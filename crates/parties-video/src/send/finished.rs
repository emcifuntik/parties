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
//!
//! An encoder that keeps up gives one unit for each frame that was admitted.
//! What goes out beyond that before the next is asked for is a burst: the
//! send controller is told so, and does not take it for a queue of the path
//! ([`on_burst_enqueued`](parties_media::VideoSendController::on_burst_enqueued)).

use std::sync::Arc;

use bytes::Bytes;
use parties_encdec::{EncodedFrame, EncoderInfo};
use parties_proto::media::{VideoCodecId, VideoFlags, VideoFrameHeader, VideoLayer};

use super::{SendCore, SendShared};
use crate::clock::{now_us, wire_ms};
use crate::stats::SendDrop;
use crate::sync::lock;
use crate::transport::{FrameCompletion, OutgoingFrame, pack_prefix};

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

    /// Packs an encoded frame into its stream and hands it over. Returns
    /// the sequence number of a keyframe that was handed over.
    fn send(&mut self, encoded: EncodedFrame, info: EncoderInfo, now: i64) -> Option<u32> {
        let frame_seq = self.frame_seq;
        // Stamped after encode; a frame that cannot be sent keeps its
        // number, so that viewers see the gap.
        self.frame_seq = self.frame_seq.wrapping_add(1);
        // The encoder carried the capture time in units of 100 ns.
        let capture_us = encoded.timestamp.div_euclid(10);
        let header = VideoFrameHeader {
            frame_seq,
            capture_ts_ms: wire_ms(capture_us),
            flags: if encoded.keyframe {
                VideoFlags::KEYFRAME
            } else {
                VideoFlags::EMPTY
            },
            layer: VideoLayer::BASE,
            codec: VideoCodecId::from(encoded.codec),
            width: u16::try_from(info.width).unwrap_or(u16::MAX),
            height: u16::try_from(info.height).unwrap_or(u16::MAX),
        };
        let prefix = match pack_prefix(self.track, &header, encoded.data.len()) {
            Ok(prefix) => prefix,
            Err(_) => {
                self.drops.add(SendDrop::TooLarge);
                self.controller.on_encoder_drop();
                self.force_keyframe = true;
                return None;
            }
        };
        let keyframe = encoded.keyframe;
        // The encoder's buffer becomes the payload without a copy.
        let payload = Bytes::from(encoded.data);
        let len = prefix.len() + payload.len();
        if self.units_since_asked == 0 {
            self.controller.on_enqueued(len);
        } else {
            self.controller.on_burst_enqueued(len);
        }
        self.units_since_asked = self.units_since_asked.saturating_add(1);
        self.peak_outstanding = self
            .peak_outstanding
            .max(self.controller.outstanding_bytes());
        let completion = FrameCompletion::new(Arc::clone(&self.counters), len as u64, frame_seq);
        self.handover.add(now, capture_us);
        self.transport.send_frame(OutgoingFrame {
            track: self.track,
            header,
            prefix,
            payload,
            completion,
        });
        self.frames_sent = self.frames_sent.saturating_add(1);
        if keyframe {
            self.keyframes_sent = self.keyframes_sent.saturating_add(1);
        }
        self.sent.add(now, len);
        keyframe.then_some(frame_seq)
    }
}
