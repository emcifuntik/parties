//! Bitstream helpers: the parts of the C++ backends that look at encoded
//! bytes and need no device.
//!
//! | Module | What it holds |
//! |---|---|
//! | [`annexb`] | H.264 and H.265: start codes, NAL units, filler removal, parameter sets, Annex B to and from length-prefixed units |
//! | [`obu`] | AV1: finding an OBU, the profile of a sequence header, the `av1C` record |
//!
//! In C++ these are file-local functions of the Media Foundation encoder
//! and of the two Apple files, without tests of their own; the tests here
//! (`tests/bitstream_annexb.rs`, `tests/bitstream_obu.rs`) are written
//! from their behaviour.

pub mod annexb;
pub mod obu;
