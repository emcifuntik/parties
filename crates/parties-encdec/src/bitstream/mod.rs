//! Bitstream helpers: what looks at encoded bytes and needs no device.
//!
//! | Module | What it holds |
//! |---|---|
//! | [`annexb`] | H.264 and H.265: start codes, NAL units, filler removal, parameter sets, Annex B to and from length-prefixed units |
//! | [`obu`] | AV1: finding an OBU, the profile of a sequence header, the `av1C` record |
//!
pub mod annexb;
pub mod obu;
