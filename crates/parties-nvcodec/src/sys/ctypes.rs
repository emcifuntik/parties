//! The C types the bindings are written in, at the widths of the Windows
//! x64 ABI.
//!
//! The generated modules name every C type through this module (bindgen's
//! `--ctypes-prefix`), not through `core::ffi`. That pins their layout to the
//! one target the libraries are loaded on: `long` is 32 bits wide there, and
//! the cuvid structures are full of `unsigned long`. On another target the
//! same definitions still compile, with the same layout, and are never
//! handed to a library. A target that loads the libraries with a different
//! data model (Linux is LP64) needs bindings generated for it.

#![allow(non_camel_case_types, missing_docs)]

pub use core::ffi::c_void;

pub type c_char = i8;
pub type c_schar = i8;
pub type c_uchar = u8;
pub type c_short = i16;
pub type c_ushort = u16;
pub type c_int = i32;
pub type c_uint = u32;
pub type c_long = i32;
pub type c_ulong = u32;
pub type c_longlong = i64;
pub type c_ulonglong = u64;
