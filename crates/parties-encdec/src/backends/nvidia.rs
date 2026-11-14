//! NVIDIA: NVENC encoding and NVDEC decoding. **Nothing is here yet.**
//!
//! # What is elsewhere
//!
//! `parties-nvcodec` holds the bindings generated from the vendored SDK
//! headers (`nvEncodeAPI.h`, `nvcuvid.h`, `cuviddec.h`, `cuda_drvapi.h`),
//! the run-time loader (`nvidia_loader.{h,cpp}`), the safe session types,
//! and the decoder reuse rule of
//! `encdec/src/nvidia/nvdec_sequence_policy.h` (as its `nvdec::sequence`),
//! next to the parser callbacks that use it.
//!
//! `encdec/src/nvidia/nvdec_surface_wait.h` is not ported anywhere: the
//! C++ decoder no longer calls it. Only
//! `tests/nvdec_sequence_policy_test.cpp` still includes it; the decoder
//! skips the presentation of a frame when the renderer holds every shared
//! texture, instead of waiting for one.
//!
//! # What goes here in a later pass
//!
//! On top of `parties-nvcodec`, under `cfg(windows)`:
//!
//! - **The NVENC encoder**, port of `encdec/src/nvidia/nvenc_encoder.{h,cpp}`:
//!   an [`EncoderFactory`](crate::registry::EncoderFactory) for
//!   [`Backend::Nvenc`](crate::codec::Backend::Nvenc) and a
//!   [`VideoEncoder`](crate::encoder::VideoEncoder) that takes
//!   [`Surface::D3d11`](crate::frame::Surface::D3d11) frames. Constant
//!   bitrate from [`crate::rate_control`] (average, VBV size, initial
//!   delay), ultra-low-latency tuning with a fallback to low-latency,
//!   two-pass at quarter resolution, parameter sets repeated on every
//!   keyframe, bitrate changes through a reconfigure that is rolled back
//!   when the driver refuses it. Input textures are registered once and
//!   recognised by handle identity (the C++ `register_input` with its
//!   bound of 4 registered textures).
//! - **The NVDEC decoder**, port of `encdec/src/nvidia/nvdec_decoder.{h,cpp}`:
//!   a [`DecoderFactory`](crate::registry::DecoderFactory) for
//!   [`Backend::Nvdec`](crate::codec::Backend::Nvdec). The parser with its
//!   three callbacks, one access unit per call with end-of-picture set, the
//!   arithmetic of `on_sequence` (the visible size and crop from the
//!   display area; the surface counts: the minimum of the stream plus 16,
//!   cut off at NVDEC's limit of 32 registered surfaces, on the
//!   opaque-output path, and plus 4 on the mapped path), the opaque-output
//!   path that copies the decoded planes into Direct3D 12 textures shared
//!   through CUDA external memory (frames come out as
//!   [`Surface::D3d12`](crate::frame::Surface::D3d12) with a fence value),
//!   the mapped path with the NV12-to-RGBA kernel (`nv12_to_rgba.cu`,
//!   `nv12_to_rgba.ptx`) and the pinned-memory path without a render
//!   device. A failed CUDA context push or parse is
//!   [`DecodeError::DeviceLost`](crate::error::DecodeError::DeviceLost); a
//!   failed parser callback is
//!   [`DecodeError::Corrupt`](crate::error::DecodeError::Corrupt). The
//!   per-packet timing diagnostics of the C++ come with it, and so does a
//!   way to cancel a decode from the owner's side (the C++
//!   `set_stop_token`, which the decode callback still checks).
