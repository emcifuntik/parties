//! AMD AMF: encoding and decoding. **The backends are not here yet**; only
//! the two pieces of encoder policy that need no GPU are.
//!
//! # What is here
//!
//! [`hevc_vbv_outside_reinit_ratio`] and [`query_timeout_ms_for_fps`], the
//! file-local policy functions of `encdec/src/amd/amf_encoder.cpp`. They
//! have no C++ tests; the tests here (`tests/backend_policies.rs`) are
//! written from their behaviour.
//!
//! # What is elsewhere
//!
//! `encdec/src/amd/amf_decode_state.h` (how the result of a submit is
//! classified) is ported in `parties-amf`, next to the submit and query
//! loops that use it. `amf_loader.{h,cpp}` is the loader of `parties-amf`.
//!
//! # What goes here in a later pass
//!
//! On top of `parties-amf` (its `Runtime::load`, `Context::init_dx11` and
//! `init_dx12`, `Encoder` and `Decoder`), under `cfg(windows)`:
//!
//! - **The AMF encoder**, port of `encdec/src/amd/amf_encoder.{h,cpp}`: an
//!   [`EncoderFactory`](crate::registry::EncoderFactory) for
//!   [`Backend::Amf`](crate::codec::Backend::Amf) taking
//!   [`Surface::D3d11`](crate::frame::Surface::D3d11) frames. Low-latency
//!   usage, speed preset, no B-pictures, HRD enforced, filler off, constant
//!   bitrate from [`crate::rate_control`] (average, VBV size, per-frame
//!   cap), the query timeout of [`query_timeout_ms_for_fps`], and
//!   [`VideoEncoder::needs_reinit`](crate::encoder::VideoEncoder::needs_reinit)
//!   driven by [`hevc_vbv_outside_reinit_ratio`]. The C++ bounds are 4
//!   registered input textures and 16 outputs outstanding between submit
//!   and query.
//! - **The AMF decoder**, port of `encdec/src/amd/amf_decoder.{h,cpp}`: a
//!   [`DecoderFactory`](crate::registry::DecoderFactory) for the same
//!   backend. The Direct3D 11 video processor that converts decoder
//!   surfaces into textures shared with the Direct3D 12 renderer (4 slots,
//!   leased to the frames it hands out), the device-health check, and a
//!   lost device reported as
//!   [`DecodeError::DeviceLost`](crate::error::DecodeError::DeviceLost).

/// The numerator of the ratio beyond which an AMF H.265 encoder is made
/// anew (`HEVC_REINIT_RATIO_NUM`): 3/2.
pub const HEVC_REINIT_RATIO_NUM: u64 = 3;

/// The denominator of that ratio (`HEVC_REINIT_RATIO_DEN`).
pub const HEVC_REINIT_RATIO_DEN: u64 = 2;

/// The shortest query timeout, in milliseconds.
pub const MIN_QUERY_TIMEOUT_MS: u32 = 8;

/// Whether `bitrate` is more than 1.5 times away, up or down, from the
/// bitrate the VBV of an AMF H.265 encoder was sized for
/// (`outside_reinit_ratio`).
///
/// The H.265 component applies the VBV size only when it is initialized.
/// Once the bitrate has moved this far, the VBV no longer matches the
/// two-frame policy (too small starves keyframes, too large brings the
/// bursts back) and the owner makes the encoder anew.
#[must_use]
pub const fn hevc_vbv_outside_reinit_ratio(bitrate: u32, sized_for: u32) -> bool {
    let bitrate = bitrate as u64;
    let sized_for = sized_for as u64;
    bitrate * HEVC_REINIT_RATIO_DEN > sized_for * HEVC_REINIT_RATIO_NUM
        || sized_for * HEVC_REINIT_RATIO_DEN > bitrate * HEVC_REINIT_RATIO_NUM
}

/// How long the encoder may block waiting for output, in milliseconds: one
/// frame interval rounded up, at least [`MIN_QUERY_TIMEOUT_MS`]
/// (`query_timeout_ms_for_fps`). A frame rate of 0 is taken as 30.
#[must_use]
pub const fn query_timeout_ms_for_fps(fps: u32) -> u32 {
    let safe_fps = if fps == 0 { 30 } else { fps };
    let interval_ms = 1000_u32.div_ceil(safe_fps);
    if interval_ms < MIN_QUERY_TIMEOUT_MS {
        MIN_QUERY_TIMEOUT_MS
    } else {
        interval_ms
    }
}
