//! NVIDIA: NVENC encoding and NVDEC decoding, on top of `parties-nvcodec`.
//! Port of `encdec/src/nvidia/nvenc_encoder.{h,cpp}` and
//! `encdec/src/nvidia/nvdec_decoder.{h,cpp}`.
//!
//! This module holds what needs no GPU: the parameters an
//! [`EncoderConfig`] becomes ([`nvenc_parameters`]), the timestamp
//! conversions, what the factories report from the adapter list, and the
//! choice of the decoder's output path. They are plain values, compiled and
//! tested on every platform (`tests/nvidia.rs`). The encoder and decoder
//! themselves are in the Windows-only submodules `encoder` and `decoder`.
//!
//! # The encoder ([`NvencEncoder`], Windows)
//!
//! - **Session** on the caller's Direct3D 11 device
//!   ([`EncoderConfig::device`]), as in C++. The codec is the selection's
//!   candidate; `create` checks that the driver lists it and takes ARGB
//!   input for it (the C++ `try_codec`), and that the size is within the
//!   driver's limits.
//! - **Parameters** ([`nvenc_parameters`]): preset P4, ultra-low-latency
//!   tuning with low latency as the fallback, constant bitrate from
//!   [`crate::rate_control`] (average = maximum, VBV size, VBV initial
//!   delay), two passes at quarter resolution, a GOP and IDR period of the
//!   keyframe safety interval, no B-frames, parameter sets repeated on every
//!   keyframe, profile and level left to the driver.
//! - **Input stays on the GPU.** A [`Surface::D3d11`](crate::frame::Surface::D3d11)
//!   texture is registered with the session the first time it is seen and
//!   read in place afterwards, up to
//!   [`MAX_REGISTERED_INPUTS`](super::vendor::MAX_REGISTERED_INPUTS)
//!   textures (the C++ `register_input`); a texture seen after that is
//!   copied on the GPU (`CopyResource`) into a texture the encoder owns and
//!   registered once (the C++ `encode()` path). A
//!   [`Surface::I420`](crate::frame::Surface::I420) picture is written into
//!   an NV12 input buffer: one copy, on the CPU.
//! - **Encoding is synchronous**: the access unit of a frame is the return
//!   value of the same call. Forced keyframes are IDR pictures with the
//!   parameter sets; a keyframe is an IDR or an I picture, as in C++.
//! - **Bitrate changes** reconfigure the session; when the driver refuses,
//!   the old rate stays (the wrapper keeps it, as the C++ rolls back).
//! - **A lost device** is [`EncodeError::DeviceLost`](crate::error::EncodeError::DeviceLost),
//!   and every later call returns it too.
//!
//! # The decoder ([`NvdecDecoder`], Windows)
//!
//! [`nvdec_output`] picks the path, and the C++ order is kept: Direct3D 12
//! interop when the configuration has a render device, the system-memory
//! path otherwise or when the interop cannot be made.
//!
//! | Path | Output | Copies of a decoded picture |
//! |---|---|---|
//! | Direct3D 12 | [`Surface::D3d12`](crate::frame::Surface::D3d12): the textures of a [`D3d12Payload`](super::d3d12::D3d12Payload), with the fence value to wait for | One, on the GPU, from the decoder's surface into a texture Direct3D 12 can sample (`DecodeStats::gpu_copies`; the exception R-04 of `docs/rust-rewrite/02-target-architecture.md` section 10). None to host memory |
//! | System memory | [`Surface::Nv12`](crate::frame::Surface::Nv12) | One from the GPU into pinned host memory (`DecodeStats::host_copies`), then one on the CPU into a buffer of the decoder's [`Nv12Pool`](crate::frame::Nv12Pool) (no allocation per picture; a picture is dropped and counted when every buffer is out) |
//!
//! **Memory.** The system-memory path decodes in one CUDA context per
//! adapter, shared by every decoder of the process and destroyed with the
//! last of them (`Cuda::shared_context`), made without the stack the driver
//! reserves for every GPU thread (`ContextOptions::DECODER`), and the
//! session has the parser's minimum of decode surfaces and one output
//! surface (`HostOptions`). A watched 1080p AV1 stream held 517 MB of
//! graphics memory before and 227 MB after (180 MB of it the context), a
//! second one 45 MB more; `tests/decoder_memory.rs` measures each part and
//! keeps the bound.
//!
//! [`NVDEC_PRESENTATION_SURFACES`] textures exist on the Direct3D 12 path;
//! a frame holds one until the renderer drops it. When the renderer holds
//! all of them the decoder decodes and does not deliver (the frame is
//! counted as skipped), as the C++ does.
//!
//! # What differs from the C++, on purpose
//!
//! - **A parse failure is not a lost device.** The C++ treats every failed
//!   `cuvidParseVideoData` as a lost context; the wrapper reports
//!   `CUDA_ERROR_UNKNOWN` for bytes that are no bitstream, and its tests
//!   show the same decoder decoding a real stream after 32 packets of
//!   noise. Here only the codes the wrapper calls a lost device are
//!   [`DecodeError::DeviceLost`](crate::error::DecodeError::DeviceLost);
//!   the rest is [`DecodeError::Corrupt`](crate::error::DecodeError::Corrupt)
//!   and the decoder is kept.
//! - **The stop token** ([`StopToken`](crate::decoder::StopToken)) cannot
//!   abort the parser from inside its callback, which the wrapper does not
//!   expose. A decode called after a stop was requested returns at once
//!   without decoding, and pictures that come out after the request are
//!   dropped.
//! - **No structured exception handler** around the parser
//!   (`docs/rust-rewrite/08-client-design.md` section 5.4): a driver that
//!   faults after a device reset is not caught.
//! - **Bitrate refusals can ask for a new encoder**: when the driver
//!   refuses a reconfiguration and the bitrate has moved more than half
//!   again away from the one the VBV was sized for, the encoder reports
//!   [`VideoEncoder::needs_reinit`](crate::encoder::VideoEncoder::needs_reinit)
//!   ([`needs_reinit_after_refusal`](super::vendor::needs_reinit_after_refusal)).
//!   The C++ keeps the old rate silently.
//! - **The per-packet timing diagnostics** of the C++ are not ported; the
//!   wrapper's counters (`NvdecDecoder::stats`) take their place.
//!
//! # What is elsewhere
//!
//! `parties-nvcodec` holds the bindings, the run-time loader, the session
//! types, the parser callbacks with the sequence policy of
//! `nvdec_sequence_policy.h`, the Direct3D 12 interop with its conversion
//! kernel (`nv12_to_rgba.cu`), and the pinned-memory path.
//! `nvdec_surface_wait.h` is not ported anywhere: the C++ decoder no longer
//! calls it.

#[cfg(windows)]
mod decoder;
#[cfg(windows)]
mod encoder;

#[cfg(windows)]
pub use decoder::{NvdecDecoder, NvdecDecoderFactory};
#[cfg(windows)]
pub use encoder::{NvencEncoder, NvencEncoderFactory, classify, nvenc_config, picture_is_keyframe};

use crate::codec::{Codec, CodecSet};
use crate::config::{EncoderConfig, keyframe_interval_frames};
use crate::probe::{Adapter, GpuVendor, has_vendor};
use crate::rate_control::make_stream_cbr_rate_control;

use super::vendor::{Failure, ProfileLevel};

/// How many textures the Direct3D 12 path of the decoder renders into, which
/// is how many decoded frames the renderer can hold at once (the
/// `presentation_surfaces` of the C++ decoder).
pub const NVDEC_PRESENTATION_SURFACES: u32 = 4;

/// The NVENC preset.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum NvencPreset {
    /// `NV_ENC_PRESET_P4_GUID`: the middle of the speed and quality range.
    P4,
}

/// The NVENC tuning.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum NvencTuning {
    /// `NV_ENC_TUNING_INFO_ULTRA_LOW_LATENCY`.
    UltraLowLatency,
    /// `NV_ENC_TUNING_INFO_LOW_LATENCY`.
    LowLatency,
}

/// The first pass of the rate control.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum NvencMultiPass {
    /// `NV_ENC_MULTI_PASS_DISABLED`: one pass. The C++ ran a first pass at
    /// quarter resolution; what it cost is measured in
    /// `parties_nvcodec::nvenc::EncoderConfig::low_latency`.
    Disabled,
}

/// Everything the NVENC encoder sets, as values (the C++ encoder's, but
/// for the first pass and the adaptive quantisation): what
/// [`nvenc_parameters`] makes of an [`EncoderConfig`], and what the Windows
/// encoder hands to `parties-nvcodec` (`nvenc_config`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct NvencParameters {
    /// The codec.
    pub codec: Codec,
    /// The width of the encoded picture.
    pub width: u32,
    /// The height of the encoded picture.
    pub height: u32,
    /// Frames per second (`frameRateNum`, with `frameRateDen` 1).
    pub fps: u32,
    /// The preset.
    pub preset: NvencPreset,
    /// The tuning.
    pub tuning: NvencTuning,
    /// The tuning when the driver refuses [`tuning`](Self::tuning).
    pub fallback_tuning: NvencTuning,
    /// `rcParams.averageBitRate`.
    pub average_bitrate: u32,
    /// `rcParams.maxBitRate`: equal to the average (constant bitrate).
    pub max_bitrate: u32,
    /// `rcParams.vbvBufferSize`.
    pub vbv_buffer_size: u32,
    /// `rcParams.vbvInitialDelay`.
    pub vbv_initial_delay: u32,
    /// `rcParams.multiPass`.
    pub multi_pass: NvencMultiPass,
    /// `rcParams.enableAQ`: spatial adaptive quantisation, on, at the
    /// driver's strength. The C++ left it off.
    pub spatial_aq: bool,
    /// `gopLength`: the keyframe safety interval in frames.
    pub gop_length: u32,
    /// `idrPeriod`: the same as the GOP.
    pub idr_period: u32,
    /// `frameIntervalP`: 1, no B-frames.
    pub frame_interval_p: u32,
    /// `repeatSPSPPS` (H.264, H.265) and `repeatSeqHdr` (AV1).
    pub repeat_headers: bool,
    /// `enableMinQP`, `enableMaxQP`: both off.
    pub qp_limits: bool,
    /// Filler data (`enableFillerDataInsertion`): off, the rate is a ceiling.
    pub filler_data: bool,
    /// Profile and level.
    pub profile_level: ProfileLevel,
}

/// What the C++ NVENC encoder sets for `config` and `codec`. `config` is
/// normalized ([`EncoderConfig::normalized`]); a frame rate of 0 is still
/// read as 30.
#[must_use]
pub const fn nvenc_parameters(config: &EncoderConfig, codec: Codec) -> NvencParameters {
    let fps = if config.fps == 0 {
        crate::config::DEFAULT_FPS
    } else {
        config.fps
    };
    let rate = make_stream_cbr_rate_control(config.bitrate, fps);
    let gop = keyframe_interval_frames(fps);
    NvencParameters {
        codec,
        width: config.width,
        height: config.height,
        fps,
        preset: NvencPreset::P4,
        tuning: NvencTuning::UltraLowLatency,
        fallback_tuning: NvencTuning::LowLatency,
        average_bitrate: rate.average_bitrate,
        max_bitrate: rate.peak_bitrate,
        vbv_buffer_size: rate.vbv_buffer_size,
        vbv_initial_delay: rate.vbv_initial_delay,
        multi_pass: NvencMultiPass::Disabled,
        spatial_aq: true,
        gop_length: gop,
        idr_period: gop,
        frame_interval_p: 1,
        repeat_headers: true,
        qp_limits: false,
        filler_data: false,
        profile_level: ProfileLevel::DriverChooses,
    }
}

/// The rate control of a bitrate change, as the C++ `set_bitrate`
/// computes it: the stream policy at the encoder's frame rate. Returns
/// `(average and maximum, VBV size, VBV initial delay)`.
#[must_use]
pub const fn nvenc_rate(bitrate: u32, fps: u32) -> (u32, u32, u32) {
    let rate = make_stream_cbr_rate_control(bitrate, fps);
    (
        rate.average_bitrate,
        rate.vbv_buffer_size,
        rate.vbv_initial_delay,
    )
}

/// The timestamp NVENC carries for a frame (`inputTimeStamp`, unsigned):
/// the bits of [`GpuFrame::timestamp`](crate::frame::GpuFrame::timestamp)
/// unchanged, so that [`frame_timestamp`] gives back the same value, a
/// negative one included.
#[must_use]
pub const fn nvenc_timestamp(timestamp: i64) -> u64 {
    timestamp.cast_unsigned()
}

/// The frame timestamp of an NVENC output timestamp: the inverse of
/// [`nvenc_timestamp`].
#[must_use]
pub const fn frame_timestamp(timestamp: u64) -> i64 {
    timestamp.cast_signed()
}

/// What the NVENC factory reports for a machine with these adapters: every
/// codec when one of them is NVIDIA hardware, nothing otherwise. Which
/// codecs the GPU really encodes is asked of the driver by `create`.
#[must_use]
pub fn encoder_codecs(adapters: &[Adapter]) -> Option<CodecSet> {
    has_vendor(adapters, GpuVendor::Nvidia).then_some(CodecSet::ALL)
}

/// What the NVDEC factory reports: the same rule as [`encoder_codecs`].
#[must_use]
pub fn decoder_codecs(adapters: &[Adapter]) -> Option<CodecSet> {
    has_vendor(adapters, GpuVendor::Nvidia).then_some(CodecSet::ALL)
}

/// Where the NVDEC decoder puts its pictures.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum NvdecOutput {
    /// Into Direct3D 12 textures of the render device: no copy to host
    /// memory.
    D3d12,
    /// Into system memory, as NV12.
    Host,
}

/// The path the decoder tries first: Direct3D 12 when the configuration
/// has a render device, as in C++.
#[must_use]
pub const fn nvdec_output(has_render_device: bool) -> NvdecOutput {
    if has_render_device {
        NvdecOutput::D3d12
    } else {
        NvdecOutput::Host
    }
}

/// Whether the decoder falls back to system memory after the Direct3D 12
/// path could not be made: for any reason but a lost device (the C++
/// pinned-host fallback). A lost device fails the creation, so that the
/// selection moves on.
#[must_use]
pub const fn falls_back_to_host(failure: Failure) -> bool {
    !matches!(failure, Failure::DeviceLost)
}
