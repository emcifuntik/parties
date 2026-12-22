//! Apple VideoToolbox on macOS and iOS: decoding of H.264, H.265 and AV1,
//! encoding of H.264 and H.265.
//!
//! # What is here
//!
//! - `decoder` (Apple systems): `VideoToolboxDecoder` and its factory,
//!   port of `encdec/src/apple/VideoDecoderIOS.mm`. Its pictures stay in
//!   the CoreVideo buffers they were decoded into, for a renderer that
//!   draws those, or are copied into memory.
//! - `encoder` (Apple systems): `VideoToolboxEncoder` and its factory,
//!   port of `encdec/src/apple/video_encoder_macos.mm`.
//! - [`RateGuard`]: when a frame is left out, for the system does not hold
//!   the bitrate at any price.
//! - The bitstream work of the two Apple files is in [`crate::bitstream`]:
//!   parameter sets, Annex B to and from length-prefixed units, the `av1C`
//!   record.

#[cfg(target_vendor = "apple")]
mod decoder;
#[cfg(target_vendor = "apple")]
mod encoder;

#[cfg(target_vendor = "apple")]
pub use self::decoder::{
    CoreVideoBuffer, VideoToolboxDecoder, VideoToolboxDecoderFactory, hardware_decodes,
};
#[cfg(target_vendor = "apple")]
pub use self::encoder::{VideoToolboxEncoder, VideoToolboxEncoderFactory};

/// How long a stream may run ahead of its bitrate, in seconds. A keyframe
/// of a full page of text fits.
const MOST_AHEAD_SECONDS: f64 = 1.0;

/// The rate the guard counts with, as a multiple of the bitrate: an encoder
/// that is a little above its target for a while is no reason to leave out
/// frames.
const TOLERANCE: f64 = 1.25;

/// Leaves out frames when a stream has run a second ahead of its bitrate.
///
/// VideoToolbox aims at an average and keeps it on what people share, but
/// on pictures it cannot make small enough (snow, confetti) it goes on at
/// ten times the rate. This is the bound the other encoders keep by
/// themselves, and what OpenH264 does too: fewer pictures, not more bytes.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RateGuard {
    /// The bitrate in bits per second.
    bitrate: f64,
    /// The bits that were sent and that the rate has not paid for yet.
    ahead: f64,
    /// When that was counted, in microseconds.
    counted_at: i64,
}

impl RateGuard {
    /// A guard of a stream of `bitrate` bits per second that begins at 0.
    #[must_use]
    pub fn new(bitrate: u32) -> Self {
        Self {
            bitrate: f64::from(bitrate),
            ahead: 0.0,
            counted_at: 0,
        }
    }

    /// The stream goes on with another bitrate.
    pub fn set_bitrate(&mut self, bitrate: u32) {
        self.bitrate = f64::from(bitrate);
    }

    /// Whether the frame at `now`, in microseconds, is encoded.
    pub fn admits(&mut self, now: i64) -> bool {
        let passed = now.saturating_sub(self.counted_at).max(0) as f64 / 1e6;
        self.counted_at = self.counted_at.max(now);
        self.ahead = (self.ahead - passed * self.bitrate * TOLERANCE).max(0.0);
        self.ahead <= self.bitrate * MOST_AHEAD_SECONDS
    }

    /// An access unit of `bytes` came out.
    pub fn sent(&mut self, bytes: usize) {
        self.ahead += bytes as f64 * 8.0;
    }
}
