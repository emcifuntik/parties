//! A target without AMF support in this crate: nothing can be loaded.

use core::ffi::c_void;

use super::EntryPoints;
use crate::error::Unavailable;

/// Always fails: there is no runtime library to look for.
pub(crate) fn load() -> Result<EntryPoints, Unavailable> {
    Err(Unavailable::UnsupportedPlatform)
}

/// Never reached: no runtime is loaded, so no variant is ever received.
///
/// # Safety
///
/// None: the function does nothing.
pub(crate) unsafe fn variant_free(_memory: *mut c_void) {}
