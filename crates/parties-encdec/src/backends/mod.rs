//! The backends: one module per implementation of
//! [`VideoEncoder`](crate::encoder::VideoEncoder) or
//! [`VideoDecoder`](crate::decoder::VideoDecoder).
//!
//! The second pass brought software H.264 and Media Foundation; the third
//! brought the vendor backends, NVENC and NVDEC on `parties-nvcodec` and AMF
//! on `parties-amf`. A backend that is not implemented is not registered
//! ([`Registry::with_builtin`](crate::registry::Registry::with_builtin)), so
//! selection never returns something that cannot work.
//!
//! | Module | Backend | State |
//! |---|---|---|
//! | `software_av1` | Software AV1 decoding | Complete (feature `software-av1`) |
//! | `openh264` | OpenH264: software H.264 encoding and decoding | Complete (feature `software-h264`), tested |
//! | [`media_foundation`] | Media Foundation: hardware encoding of AV1, H.265, H.264; decoding of H.264, H.265 | Written (Windows); its policies tested everywhere, the transforms only by ignored GPU tests. Of those, the H.264 decoder ran at 2160 lines (`tests/decode_4k.rs`, 2026-11-15); the encoders never ran. The decoder hands out NV12 in memory |
//! | [`nvidia`] | NVENC encoding and NVDEC decoding of AV1, H.265, H.264 | Written (Windows), registered when an NVIDIA adapter is present; its policies tested everywhere, the sessions only by ignored GPU tests. NVENC encoded the first real share (`docs/rust-rewrite/08-client-design.md` section 5.2.1); NVDEC decoded for a viewer the same day, and its 2160-line tests pass (`tests/decode_4k.rs`). NVDEC delivers Direct3D 12 textures with a render device, NV12 in memory without |
//! | [`amf`] | AMD AMF encoding and decoding of AV1, H.265, H.264 | Written (Windows), registered when an AMD adapter is present; its policies tested everywhere, the sessions only by ignored GPU tests. Of those, the H.264 decoder ran at 2160 lines on an integrated Radeon (`tests/decode_4k.rs`, 2026-11-15); the encoders and the other codecs never ran. The decoder copies every picture to system memory, as NV12: the Direct3D 12 interop of the C++ is not ported |
//! | [`video_toolbox`] | VideoToolbox | Policy only: the data-rate windows (not registered) |
//! | [`vendor`] | | What NVENC, NVDEC and AMF share: input registration, the owed keyframe, error classification, the decoder state machine |
//! | `d3d11` | | Windows: what a [`NativeHandle`](crate::frame::NativeHandle) holds for the encoders, the textures the encoders copy into, the staging texture of OpenH264's texture input |
//! | `d3d12` | | Windows: what a [`NativeHandle`](crate::frame::NativeHandle) holds for a decoded Direct3D 12 frame and for the render device |
//! | [`hresult`] | | The `HRESULT`s that mean a lost device |
//!
//! There is no software H.265 decoder: the C++ used libhevc, and no crate
//! decodes H.265 under a permissive licence with cargo alone (`libde265`
//! bindings are LGPL and need the system library; FFmpeg bindings are
//! LGPL or GPL and need the system library; libhevc has no crate; no
//! pure-Rust H.265 decoder is complete). Selection reflects it: in the
//! software registry an H.265 stream has no decoder.
//!
//! The policy modules compile on every platform: they are plain arithmetic
//! and are tested where the hardware is not.
pub mod amf;
#[cfg(windows)]
pub mod d3d11;
#[cfg(windows)]
pub mod d3d12;
pub mod hresult;
pub mod media_foundation;
pub mod nvidia;
#[cfg(feature = "software-h264")]
pub mod openh264;
#[cfg(feature = "software-av1")]
pub mod software_av1;
pub mod vendor;
pub mod video_toolbox;
