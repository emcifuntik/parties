//! OpenH264: software H.264, the last resort for encoding and for decoding
//! on Windows. **Nothing is here yet.**
//!
//! # What goes here in a later pass
//!
//! `docs/rust-rewrite/08-client-design.md` keeps software H.264 as the
//! last encoder (section 5.1) and as a software decoder (section 5.2), so
//! this backend stays in the selection order
//! ([`crate::selection::encoder_order`],
//! [`crate::selection::decoder_order`]). Which library provides it is not
//! decided: the C++ links Cisco's OpenH264.
//!
//! - **The encoder**, port of `encdec/src/openh264/openh264_encoder.{h,cpp}`:
//!   an [`EncoderFactory`](crate::registry::EncoderFactory) for
//!   [`Backend::OpenH264`](crate::codec::Backend::OpenH264), H.264 only.
//!   Screen-content real-time usage, bitrate mode with the maximum pinned
//!   to the target and frame skipping on (OpenH264 has no VBV; see
//!   [`crate::rate_control`]), one reference frame, and bitrate changes
//!   that raise the maximum first on the way up and lower it last on the
//!   way down. Its input is read back from the GPU and converted from BGRA
//!   to I420 (BT.601); that conversion loop comes with it.
//! - **The decoder**, port of `encdec/src/openh264/openh264_decoder.{h,cpp}`:
//!   a [`DecoderFactory`](crate::registry::DecoderFactory) for the same
//!   backend, producing [`Surface::I420`](crate::frame::Surface::I420).
