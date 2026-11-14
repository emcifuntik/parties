//! The backends: one module per implementation of
//! [`VideoEncoder`](crate::encoder::VideoEncoder) or
//! [`VideoDecoder`](crate::decoder::VideoDecoder).
//!
//! The second pass brought software H.264 and Media Foundation; the vendor
//! backends are still seams: each of those modules says what goes there,
//! which C++ files it ports, and holds the pure policy of that backend
//! that is ported already. A backend that is not implemented is not
//! registered ([`Registry::with_builtin`](crate::registry::Registry::with_builtin)),
//! so selection never returns something that cannot work.
//!
//! | Module | Backend | State |
//! |---|---|---|
//! | `software_av1` | Software AV1 decoding | Complete (feature `software-av1`) |
//! | `openh264` | OpenH264: software H.264 encoding and decoding | Complete (feature `software-h264`), tested |
//! | [`media_foundation`] | Media Foundation: hardware encoding of AV1, H.265, H.264; decoding of H.264, H.265 | Written (Windows); its policies tested everywhere, the transforms only by ignored GPU tests, never run yet |
//! | [`nvidia`] | NVENC, NVDEC | Nothing yet (not registered) |
//! | [`amf`] | AMD AMF | Encoder policies only: the H.265 re-create rule, the query timeout (not registered) |
//! | [`video_toolbox`] | VideoToolbox | Policy only: the data-rate windows (not registered) |
//! | `d3d11` | | Windows: what a [`NativeHandle`](crate::frame::NativeHandle) holds on Windows, and the staging texture of OpenH264's texture input |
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
pub mod hresult;
pub mod media_foundation;
pub mod nvidia;
#[cfg(feature = "software-h264")]
pub mod openh264;
#[cfg(feature = "software-av1")]
pub mod software_av1;
pub mod video_toolbox;
