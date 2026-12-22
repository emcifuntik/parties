//! The rate control of a video stream. Port of
//! `encdec/include/encdec/rate_control.h`: the same values for the same
//! inputs, and its tests carried over (`tests/video_rate_control.rs`).
//!
//! # The policy: constant bitrate with a VBV of two frame intervals
//!
//! The bitrate the user or the send controller chooses is the rate the
//! link is expected to carry, so the encoder must never emit more than the
//! link drains in a couple of frame intervals. Any reservoir larger than
//! that turns into queueing delay: an earlier policy (peak-constrained
//! VBR, peak 1.5x, a VBV of up to 250 kbit and per-frame caps of six frame
//! intervals) let a keyframe take about 200 ms of link time, which viewers
//! saw as a stall followed by a catch-up burst. With
//!
//! ```text
//! average = peak    = bitrate
//! vbv_buffer_size   = max(2 frame intervals at bitrate, 50 kbit)
//! vbv_initial_delay = vbv_buffer_size
//! max_frame_bits    = vbv_buffer_size
//! ```
//!
//! a frame, keyframes included, never needs more than about two frame
//! intervals of link time. The first keyframe after a join or a keyframe
//! request is therefore coarse; the following delta frames refine it
//! within a fraction of a second, which is far less visible than a freeze.
//! For the same reason the encoders do not emit periodic keyframes (the
//! keyframe interval of the stream is a long safety net): on a static
//! screen each one would be a visible pulse. The 50 kbit floor only
//! matters at very low bitrates or high frame rates, where two frame
//! intervals would leave too little room to code a keyframe at all.
//!
//! Filler data must stay disabled: constant bitrate is used for its strict
//! VBV bound, not to pad the stream up to the target rate
//! ([`crate::bitstream::annexb::strip_filler_nal_units`] removes what an
//! encoder pads anyway).
//!
//! # Which fields each backend consumes
//!
//! | Backend | Fields |
//! |---|---|
//! | NVENC | `average_bitrate` (also the maximum bitrate), `vbv_buffer_size`, `vbv_initial_delay` |
//! | AMF | `average_bitrate` (also the peak), `vbv_buffer_size`, `max_frame_bits` |
//! | Media Foundation | `average_bitrate`, `vbv_buffer_size` in bytes ([`crate::backends::media_foundation::vbv_bytes`]) |
//! | OpenH264 | `average_bitrate` (also the maximum bitrate); it has no VBV, frame skipping bounds it |
//! | VideoToolbox | None: the bitrate as its average. Its hard limits cost half the rate and bounded nothing (`backends::video_toolbox`), a guard leaves out frames instead ([`crate::backends::video_toolbox::RateGuard`]) |

/// The rate control of one stream. All values are in bits, per second for
/// the bitrates (`StreamRateControl`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
pub struct StreamRateControl {
    /// The target bitrate.
    pub average_bitrate: u32,
    /// The peak bitrate: equal to the average (constant bitrate).
    pub peak_bitrate: u32,
    /// The size of the HRD/VBV reservoir.
    pub vbv_buffer_size: u32,
    /// The initial fullness of the reservoir (NVENC only; AMF uses a scale
    /// of 0 to 64).
    pub vbv_initial_delay: u32,
    /// The cap on one frame for the backends that have one (AMF's
    /// `MAX_AU_SIZE` and AV1 `MAX_COMPRESSED_FRAME_SIZE`); 0 means no cap.
    pub max_frame_bits: u32,
}

/// The smallest VBV, in bits: 50 kbit (`STREAM_VBV_MIN_BITS`).
pub const STREAM_VBV_MIN_BITS: u32 = 50_000;

/// How many frame intervals of the bitrate the VBV holds
/// (`STREAM_VBV_FRAMES`).
pub const STREAM_VBV_FRAMES: u32 = 2;

/// The frame rate assumed when the caller gives 0 (the `safe_fps` of the
/// C++).
const FALLBACK_FPS: u32 = 30;

/// `value` as a `u32`, or `u32::MAX` when it does not fit (`saturate_u32`).
#[must_use]
pub const fn saturate_u32(value: u64) -> u32 {
    if value > u32::MAX as u64 {
        u32::MAX
    } else {
        value as u32
    }
}

/// The rate control of a stream of `bitrate` bits per second at `fps`
/// frames per second (`make_stream_cbr_rate_control`). See the
/// [module documentation](self) for the policy.
///
/// A frame rate of 0 is taken as 30. Two frame intervals that do not fit
/// 32 bits saturate.
#[must_use]
pub const fn make_stream_cbr_rate_control(bitrate: u32, fps: u32) -> StreamRateControl {
    let safe_fps = if fps == 0 { FALLBACK_FPS } else { fps };
    let per_frame = bitrate as u64 / safe_fps as u64;
    let mut vbv = saturate_u32(per_frame * STREAM_VBV_FRAMES as u64);
    if vbv < STREAM_VBV_MIN_BITS {
        vbv = STREAM_VBV_MIN_BITS;
    }
    StreamRateControl {
        average_bitrate: bitrate,
        peak_bitrate: bitrate,
        vbv_buffer_size: vbv,
        vbv_initial_delay: vbv,
        max_frame_bits: vbv,
    }
}
