//! Windows Media Foundation: encoding and decoding through the transforms
//! the OS and the GPU drivers install. **The backends are not here yet**;
//! only the unit conversion that needs no device is.
//!
//! # What is here
//!
//! [`vbv_bytes`], from `encdec/src/mft/mft_encoder.cpp`. The filler
//! removal of the same file is in
//! [`crate::bitstream::annexb::strip_filler_nal_units`].
//!
//! # What goes here in a later pass
//!
//! With the `windows` crate, under `cfg(windows)`:
//!
//! - **The encoder**, port of `encdec/src/mft/mft_encoder.{h,cpp}`: an
//!   [`EncoderFactory`](crate::registry::EncoderFactory) for
//!   [`Backend::MediaFoundation`](crate::codec::Backend::MediaFoundation)
//!   taking [`Surface::D3d11`](crate::frame::Surface::D3d11) frames. A
//!   hardware transform found by enumeration, the DXGI device manager, the
//!   video processor that converts and scales BGRA to NV12 (the reason
//!   [`EncoderConfig::input_width`](crate::config::EncoderConfig::input_width)
//!   exists), the event loop of asynchronous transforms with its bounded
//!   input queue, constant bitrate with the VBV of [`vbv_bytes`], filler
//!   removal, and shutdown that does not depend on the driver finishing a
//!   drain.
//! - **The decoder**, port of `encdec/src/mft/mft_decoder.{h,cpp}`: a
//!   [`DecoderFactory`](crate::registry::DecoderFactory) for the same
//!   backend, H.264 and H.265 only. A synchronous transform in low-latency
//!   mode whose NV12 output is copied out as
//!   [`Surface::I420`](crate::frame::Surface::I420) (the deinterleaving
//!   loop of `collect_output` comes with it). A refused input is
//!   [`DecodeError::Corrupt`](crate::error::DecodeError::Corrupt).

use crate::rate_control::StreamRateControl;

/// The VBV size for `CODECAPI_AVEncCommonBufferSize`, which Microsoft
/// documents in bytes, unlike the bit-based [`StreamRateControl`]
/// (`vbv_bytes`).
///
/// Hardware transforms are expected to follow the documentation; this
/// could not be cross-checked against every vendor's transform.
#[must_use]
pub const fn vbv_bytes(rate_control: &StreamRateControl) -> u32 {
    rate_control.vbv_buffer_size / 8
}
