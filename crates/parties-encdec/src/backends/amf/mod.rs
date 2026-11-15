//! AMD AMF: encoding and decoding, on top of `parties-amf`. Port of
//! `encdec/src/amd/amf_encoder.{h,cpp}` and `encdec/src/amd/amf_decoder.{h,cpp}`.
//!
//! This module holds what needs no GPU: the parameters an [`EncoderConfig`]
//! becomes ([`amf_parameters`]), the re-create rule of a bitrate change
//! ([`amf_needs_reinit`], with the C++ functions
//! [`hevc_vbv_outside_reinit_ratio`] and [`query_timeout_ms_for_fps`]), and
//! what the factories report from the adapter list. They are plain values,
//! compiled and tested on every platform (`tests/amd.rs`,
//! `tests/backend_policies.rs`). The encoder and decoder themselves are in
//! the Windows-only submodules `encoder` and `decoder`.
//!
//! # The encoder ([`AmfEncoder`], Windows)
//!
//! - **Context** on the caller's Direct3D 11 device
//!   ([`EncoderConfig::device`]), as in C++; a device of another vendor
//!   fails the creation and the selection moves on.
//! - **Parameters** ([`amf_parameters`]): low-latency usage, speed preset,
//!   no B-pictures, constant bitrate from [`crate::rate_control`] (target =
//!   peak, VBV size, per-frame cap), the keyframe safety interval, the
//!   query wait of [`query_timeout_ms_for_fps`], profile and level left to
//!   the driver. `parties-amf` sets the codec's properties as the C++ does.
//! - **Input stays on the GPU.** A [`Surface::D3d11`](crate::frame::Surface::D3d11)
//!   texture is wrapped in an AMF surface without a copy, for the first
//!   [`MAX_REGISTERED_INPUTS`](super::vendor::MAX_REGISTERED_INPUTS)
//!   textures seen (the C++ registered inputs); a texture seen after that
//!   is copied on the GPU into a shared texture the encoder owns, then
//!   wrapped (the C++ `encode()` path). The encoder reads a texture after
//!   `encode` returns; the capture must not write it again until its frame
//!   has come out, which a pool of a few textures gives. A
//!   [`Surface::I420`](crate::frame::Surface::I420) picture is written into
//!   an NV12 surface in system memory: one copy, on the CPU.
//! - **Output** comes through the submit-and-query loop of `parties-amf`
//!   (at most `parties_amf::MAX_SUBMIT_RETRIES` submits on a full input,
//!   then the newest frame is dropped, as in C++) into a queue of at most
//!   [`MAX_QUEUED_OUTPUTS`](super::media_foundation::MAX_QUEUED_OUTPUTS)
//!   access units. A keyframe is an IDR picture or an AV1 key frame, as in
//!   C++.
//! - **Bitrate changes** set the rate properties in place;
//!   [`amf_needs_reinit`] says when the encoder should be made anew.
//! - **A lost device** (`GetDeviceRemovedReason` after a failure) is
//!   [`EncodeError::DeviceLost`](crate::error::EncodeError::DeviceLost).
//!
//! # The decoder ([`AmfDecoder`], Windows)
//!
//! A Direct3D 11 device of its own on the AMD adapter (the one of the
//! render device when the configuration has one, as in C++), an AMF context
//! on it, the decoder component of the codec in low-latency mode, and the
//! device-health check before every access unit.
//!
//! | Path | Output | Copies of a decoded picture |
//! |---|---|---|
//! | Always | [`Surface::Nv12`](crate::frame::Surface::Nv12) | One from the GPU into system memory (`AMFData::Convert`, counted in `AmfDecoder::host_copies`), then one on the CPU into a buffer of the decoder's [`Nv12Pool`](crate::frame::Nv12Pool) (no allocation per picture; a picture is dropped and counted when every buffer is out) |
//!
//! # What differs from the C++, on purpose
//!
//! - **No Direct3D 12 interop yet.** The C++ decoder converts each picture
//!   with the Direct3D 11 video processor into one of four RGBA textures
//!   shared with the renderer's Direct3D 12 device (keyed mutex, shared
//!   fence), and falls back to system memory when that cannot be set up.
//!   This port has only the fallback: every frame is copied to system
//!   memory, which does not meet the "no copy from decoder to screen" rule
//!   of `docs/rust-rewrite/02-target-architecture.md` section 10. The
//!   counter is there for the test that will hold the interop to it.
//! - **A changed resolution reopens the decoder** on the same context and
//!   feeds it the packet again, as the wrapper documents. The C++ marks the
//!   context lost, which makes the pipeline drop the hardware decoder.
//! - **A failed submit or query is not a lost device** unless the device
//!   says it was removed: the decoder object is reopened before the next
//!   access unit and the error is [`DecodeError::Corrupt`](crate::error::DecodeError::Corrupt),
//!   so that garbage costs a keyframe and not the hardware decoder.
//! - **Bitrate refusals**: for H.264 and AV1, a VBV size the runtime
//!   refuses with a bitrate more than half again away from the one it was
//!   sized for asks for a new encoder, the rule the C++ applies to H.265
//!   only (which [`amf_needs_reinit`] keeps for H.265).
//!
//! # What is elsewhere
//!
//! `encdec/src/amd/amf_decode_state.h` (how the result of a submit is
//! classified) is ported in `parties-amf`, next to the submit and query
//! loops that use it. `amf_loader.{h,cpp}` is the loader of `parties-amf`.

#[cfg(windows)]
mod decoder;
#[cfg(windows)]
mod encoder;

#[cfg(windows)]
pub use decoder::{AmfDecoder, AmfDecoderFactory};
#[cfg(windows)]
pub use encoder::{AmfEncoder, AmfEncoderFactory, amf_config, classify};

use crate::codec::{Codec, CodecSet};
use crate::config::{EncoderConfig, keyframe_interval_frames};
use crate::probe::{Adapter, GpuVendor, has_vendor};
use crate::rate_control::make_stream_cbr_rate_control;

use super::vendor::ProfileLevel;

/// The numerator of the ratio beyond which an AMF H.265 encoder is made
/// anew (`HEVC_REINIT_RATIO_NUM`): 3/2.
pub const HEVC_REINIT_RATIO_NUM: u64 = 3;

/// The denominator of that ratio (`HEVC_REINIT_RATIO_DEN`).
pub const HEVC_REINIT_RATIO_DEN: u64 = 2;

/// The shortest query timeout, in milliseconds.
pub const MIN_QUERY_TIMEOUT_MS: u32 = 8;

/// The PCI vendor id of the adapter the decoder makes its device on.
pub const AMD_VENDOR_ID: u32 = 0x1002;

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

/// Everything the C++ AMF encoder sets that depends on the configuration,
/// as values: what [`amf_parameters`] makes of an [`EncoderConfig`], and
/// what the Windows encoder hands to `parties-amf` (`amf_config`). The
/// fixed properties (usage, preset, B-pictures, rate-control method,
/// filler, HRD) are set by `parties-amf` itself.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct AmfParameters {
    /// The codec.
    pub codec: Codec,
    /// The width of the encoded picture.
    pub width: u32,
    /// The height of the encoded picture.
    pub height: u32,
    /// Frames per second (`FRAMERATE`, with denominator 1).
    pub fps: u32,
    /// `TARGET_BITRATE`.
    pub target_bitrate: u32,
    /// `PEAK_BITRATE`: equal to the target (constant bitrate).
    pub peak_bitrate: u32,
    /// `VBV_BUFFER_SIZE`.
    pub vbv_buffer_bits: u32,
    /// `MAX_AU_SIZE` (H.264, H.265) or `MAX_COMPRESSED_FRAME_SIZE` (AV1).
    pub max_frame_bits: u32,
    /// `IDR_PERIOD` (H.264), `GOP_SIZE` (H.265), `GOP_SIZE` (AV1): the
    /// keyframe safety interval in frames.
    pub keyframe_interval: u32,
    /// `QUERY_TIMEOUT`, in milliseconds.
    pub query_timeout_ms: u32,
    /// Profile and level.
    pub profile_level: ProfileLevel,
}

/// What the C++ AMF encoder sets for `config` and `codec`. `config` is
/// normalized ([`EncoderConfig::normalized`]); a frame rate of 0 is still
/// read as 30.
#[must_use]
pub const fn amf_parameters(config: &EncoderConfig, codec: Codec) -> AmfParameters {
    let fps = if config.fps == 0 {
        crate::config::DEFAULT_FPS
    } else {
        config.fps
    };
    let rate = make_stream_cbr_rate_control(config.bitrate, fps);
    AmfParameters {
        codec,
        width: config.width,
        height: config.height,
        fps,
        target_bitrate: rate.average_bitrate,
        peak_bitrate: rate.peak_bitrate,
        vbv_buffer_bits: rate.vbv_buffer_size,
        max_frame_bits: rate.max_frame_bits,
        keyframe_interval: keyframe_interval_frames(fps),
        query_timeout_ms: query_timeout_ms_for_fps(fps),
        profile_level: ProfileLevel::DriverChooses,
    }
}

/// After a bitrate change to `bitrate`: whether the encoder must be made
/// anew, and the bitrate its VBV is sized for from now on.
///
/// - H.265 (`hevc`): the C++ rule. The component sizes its VBV at `init`
///   only, so the size stays that of `sized_for`, and the encoder is made
///   anew once the bitrate is more than half again away from it
///   ([`hevc_vbv_outside_reinit_ratio`]).
/// - H.264 and AV1: the VBV follows when the runtime takes it
///   (`vbv_applied`); when it refuses, the rule of H.265 applies.
#[must_use]
pub const fn amf_needs_reinit(
    hevc: bool,
    vbv_applied: bool,
    bitrate: u32,
    sized_for: u32,
) -> (bool, u32) {
    if hevc {
        (hevc_vbv_outside_reinit_ratio(bitrate, sized_for), sized_for)
    } else if vbv_applied {
        (false, bitrate)
    } else {
        (hevc_vbv_outside_reinit_ratio(bitrate, sized_for), sized_for)
    }
}

/// What the AMF encoder factory reports for a machine with these adapters:
/// every codec when one of them is AMD hardware, nothing otherwise. Which
/// codecs the GPU encodes is found by `create`.
#[must_use]
pub fn encoder_codecs(adapters: &[Adapter]) -> Option<CodecSet> {
    has_vendor(adapters, GpuVendor::Amd).then_some(CodecSet::ALL)
}

/// What the AMF decoder factory reports: the same rule as
/// [`encoder_codecs`].
#[must_use]
pub fn decoder_codecs(adapters: &[Adapter]) -> Option<CodecSet> {
    has_vendor(adapters, GpuVendor::Amd).then_some(CodecSet::ALL)
}

/// The adapter the decoder makes its Direct3D 11 device on, among adapters
/// given as `(PCI vendor id, LUID)`: the AMD adapter whose LUID is the
/// render device's when there is one, else the first AMD adapter (the C++
/// `create_device`). `None` without an AMD adapter.
#[must_use]
pub fn decoder_adapter(adapters: &[(u32, u64)], render_luid: Option<u64>) -> Option<usize> {
    let is_amd = |index: &usize| adapters[*index].0 == AMD_VENDOR_ID;
    render_luid
        .and_then(|wanted| {
            (0..adapters.len())
                .filter(is_amd)
                .find(|&index| adapters[index].1 == wanted)
        })
        .or_else(|| (0..adapters.len()).find(is_amd))
}
