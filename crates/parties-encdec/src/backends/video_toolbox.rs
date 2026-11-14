//! Apple VideoToolbox: encoding and decoding on macOS and iOS. **The
//! backends are not here yet**; only the rate-limit arithmetic that needs
//! no device is.
//!
//! # What is here
//!
//! [`data_rate_limits`], the arithmetic of
//! `VideoEncoderMac::apply_rate_limits` in
//! `encdec/src/apple/video_encoder_macos.mm`. The bitstream work of the two
//! Apple files is in [`crate::bitstream`]: parameter sets, Annex B to and
//! from length-prefixed units, the `av1C` record.
//!
//! # What goes here in a later pass
//!
//! With the `objc2` crates, under `cfg(target_vendor = "apple")`:
//!
//! - **The encoder**, port of `encdec/src/apple/video_encoder_macos.mm` and
//!   `encdec/include/encdec/apple/video_encoder_macos.h`: an
//!   [`EncoderFactory`](crate::registry::EncoderFactory) for
//!   [`Backend::VideoToolbox`](crate::codec::Backend::VideoToolbox) taking
//!   [`Surface::PixelBuffer`](crate::frame::Surface::PixelBuffer) frames. A
//!   hardware compression session, real-time, no frame reordering,
//!   host-clock presentation times, the average bitrate with the windows
//!   of [`data_rate_limits`] (and the one-second window alone when the
//!   short one is refused), and output converted to Annex B with the
//!   parameter sets in front of keyframes.
//! - **The decoder**, port of `encdec/src/apple/VideoDecoderIOS.mm` and
//!   `encdec/include/encdec/apple/VideoDecoderIOS.h`: a
//!   [`DecoderFactory`](crate::registry::DecoderFactory) for the same
//!   backend. The session is made at the first keyframe from its parameter
//!   sets or its sequence header, and frames come out as
//!   [`Surface::PixelBuffer`](crate::frame::Surface::PixelBuffer). The C++
//!   class falls back to dav1d inside itself when VideoToolbox has no AV1
//!   decoder; here that is the ordinary selection order
//!   ([`crate::selection`]): VideoToolbox refuses, and the software AV1
//!   decoder is next.

use crate::rate_control::make_stream_cbr_rate_control;

/// The two windows of `kVTCompressionPropertyKey_DataRateLimits`, each a
/// number of bytes over a number of seconds.
///
/// Without them the average bitrate is a hint that VideoToolbox exceeds
/// freely. The windows are real-time only when the frames carry host-clock
/// presentation times.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DataRateLimits {
    /// The VBV in bytes.
    pub vbv_bytes: i32,
    /// The time the VBV takes to drain at the bitrate, in seconds: about
    /// two frame intervals. A frame, keyframes included, never needs more
    /// link time than this.
    pub vbv_seconds: f64,
    /// The bitrate in bytes per second.
    pub second_bytes: i32,
    /// The length of the second window: one second, which bounds the
    /// average.
    pub second_seconds: f64,
}

/// The data-rate windows of a stream of `bitrate` bits per second at `fps`
/// frames per second, from the stream policy of [`crate::rate_control`].
///
/// `None` for a bitrate of 0, where the C++ divides by zero. The byte
/// counts are 32-bit signed numbers because that is what VideoToolbox
/// takes; an eighth of a `u32` always fits one.
#[must_use]
pub fn data_rate_limits(bitrate: u32, fps: u32) -> Option<DataRateLimits> {
    if bitrate == 0 {
        return None;
    }
    let rate_control = make_stream_cbr_rate_control(bitrate, fps);
    Some(DataRateLimits {
        vbv_bytes: (rate_control.vbv_buffer_size / 8).cast_signed(),
        vbv_seconds: f64::from(rate_control.vbv_buffer_size) / f64::from(bitrate),
        second_bytes: (rate_control.peak_bitrate / 8).cast_signed(),
        second_seconds: 1.0,
    })
}
