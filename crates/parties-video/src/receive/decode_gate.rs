//! The sequence gate in front of a decoder. Port of
//! `client/include/client/video_decode_gate.h`.
//!
//! An inter-frame decoder needs every frame since the last keyframe. Any
//! gap in `frame_seq` invalidates the reference chain, so delta frames are
//! refused until a fresh keyframe arrives. A stream starts waiting for its
//! first keyframe. Pure; the owner serialises the calls.

/// What [`VideoDecodeGate::on_frame`] decided.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum VideoDecodeDecision {
    /// Decode the frame.
    Accept,
    /// The gate waits for a keyframe and this is a delta frame: drop it.
    DropUntilKeyframe,
    /// A gap: drop this frame and what is queued, ask for a keyframe. The
    /// gate now waits for one.
    Discontinuity,
}

/// The gate. See the [module documentation](self).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VideoDecodeGate {
    last_frame: u32,
    have_last_frame: bool,
    awaiting_keyframe: bool,
}

impl Default for VideoDecodeGate {
    fn default() -> Self {
        Self::new()
    }
}

impl VideoDecodeGate {
    /// A gate that waits for the first keyframe.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            last_frame: 0,
            have_last_frame: false,
            awaiting_keyframe: true,
        }
    }

    /// The frame `frame_seq` arrived from the reorder buffer.
    pub const fn on_frame(&mut self, frame_seq: u32, keyframe: bool) -> VideoDecodeDecision {
        if self.awaiting_keyframe {
            if !keyframe {
                return VideoDecodeDecision::DropUntilKeyframe;
            }
            self.awaiting_keyframe = false;
            self.have_last_frame = true;
            self.last_frame = frame_seq;
            return VideoDecodeDecision::Accept;
        }
        if keyframe {
            self.have_last_frame = true;
            self.last_frame = frame_seq;
            return VideoDecodeDecision::Accept;
        }
        if !self.have_last_frame || frame_seq != self.last_frame.wrapping_add(1) {
            self.require_keyframe();
            return VideoDecodeDecision::Discontinuity;
        }
        self.last_frame = frame_seq;
        VideoDecodeDecision::Accept
    }

    /// Waits for a keyframe from now on (after a flush or a decode error).
    pub const fn require_keyframe(&mut self) {
        self.awaiting_keyframe = true;
        self.have_last_frame = false;
    }

    /// Whether the gate waits for a keyframe.
    #[must_use]
    pub const fn awaiting_keyframe(&self) -> bool {
        self.awaiting_keyframe
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use VideoDecodeDecision::{Accept, Discontinuity, DropUntilKeyframe};

    #[test]
    fn waits_for_the_first_keyframe() {
        let mut gate = VideoDecodeGate::new();
        assert!(gate.awaiting_keyframe());
        assert_eq!(gate.on_frame(5, false), DropUntilKeyframe);
        assert_eq!(gate.on_frame(6, true), Accept);
        assert!(!gate.awaiting_keyframe());
        assert_eq!(gate.on_frame(7, false), Accept);
    }

    #[test]
    fn a_gap_is_a_discontinuity_until_the_next_keyframe() {
        let mut gate = VideoDecodeGate::new();
        assert_eq!(gate.on_frame(1, true), Accept);
        assert_eq!(gate.on_frame(3, false), Discontinuity);
        assert!(gate.awaiting_keyframe());
        assert_eq!(gate.on_frame(4, false), DropUntilKeyframe);
        assert_eq!(gate.on_frame(9, true), Accept);
        assert_eq!(gate.on_frame(10, false), Accept);
    }

    #[test]
    fn a_keyframe_resets_the_chain_and_seq_wraps() {
        let mut gate = VideoDecodeGate::new();
        assert_eq!(gate.on_frame(u32::MAX - 1, true), Accept);
        assert_eq!(gate.on_frame(u32::MAX, false), Accept);
        assert_eq!(gate.on_frame(0, false), Accept);
        assert_eq!(gate.on_frame(100, true), Accept);
        assert_eq!(gate.on_frame(101, false), Accept);
        assert_eq!(gate.on_frame(101, false), Discontinuity, "a duplicate");
        gate.require_keyframe();
        assert_eq!(gate.on_frame(102, false), DropUntilKeyframe);
    }
}
