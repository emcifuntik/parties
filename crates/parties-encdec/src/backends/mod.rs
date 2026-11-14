//! The backends: one module per implementation of
//! [`VideoEncoder`](crate::encoder::VideoEncoder) or
//! [`VideoDecoder`](crate::decoder::VideoDecoder).
//!
//! This pass holds everything that needs no GPU. One backend is complete;
//! the others are seams: each module says what goes there, which C++ files
//! it ports, and holds the pure policy of that backend that is ported
//! already. A backend that is not implemented is not registered
//! ([`Registry::with_builtin`](crate::registry::Registry::with_builtin)),
//! so selection never returns something that cannot work.
//!
//! | Module | Backend | State |
//! |---|---|---|
//! | `software_av1` | Software AV1 decoding | Complete (feature `software-av1`) |
//! | [`nvidia`] | NVENC, NVDEC | Nothing yet |
//! | [`amf`] | AMD AMF | Encoder policies only: the H.265 re-create rule, the query timeout |
//! | [`media_foundation`] | Media Foundation | Policy only: the VBV in bytes |
//! | [`video_toolbox`] | VideoToolbox | Policy only: the data-rate windows |
//! | [`openh264`] | OpenH264 | Nothing yet |
//!
//! The policy modules compile on every platform: they are plain arithmetic
//! and are tested where the hardware is not.

pub mod amf;
pub mod media_foundation;
pub mod nvidia;
pub mod openh264;
#[cfg(feature = "software-av1")]
pub mod software_av1;
pub mod video_toolbox;
