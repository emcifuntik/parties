//! The part that differs by operating system: finding the runtime library and
//! freeing memory it allocated. Everything above this module calls AMF through
//! the tables of [`ffi`](crate::ffi) and is the same everywhere.

use crate::ffi;

/// The two exports of the runtime library.
#[derive(Clone, Copy)]
pub(crate) struct EntryPoints {
    /// `AMFInit`.
    pub(crate) init: ffi::AMFInitFn,
    /// `AMFQueryVersion`.
    pub(crate) query_version: ffi::AMFQueryVersionFn,
}

#[cfg(all(windows, not(parties_amf_stub)))]
mod windows;
#[cfg(all(windows, not(parties_amf_stub)))]
pub(crate) use self::windows::{load, variant_free};

#[cfg(not(all(windows, not(parties_amf_stub))))]
mod unsupported;
#[cfg(not(all(windows, not(parties_amf_stub))))]
pub(crate) use self::unsupported::{load, variant_free};
