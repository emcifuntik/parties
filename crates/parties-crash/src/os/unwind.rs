//! The stack of the running thread, from the unwinder the panics of Rust use
//! themselves. It is linked into every program with a standard library.

use std::ffi::{c_int, c_void};

use crate::trace::Trace;

/// `_URC_NO_REASON`: go on.
const GO_ON: c_int = 0;
/// `_URC_NORMAL_STOP`: enough.
const ENOUGH: c_int = 4;

type EachFrame = extern "C" fn(*mut c_void, *mut c_void) -> c_int;

#[allow(unsafe_code)]
// SAFETY: the two functions as the Itanium C++ ABI declares them, which is
// what every unwinder on these systems keeps to (`unwind.h`).
unsafe extern "C" {
    fn _Unwind_Backtrace(each: EachFrame, argument: *mut c_void) -> c_int;
    fn _Unwind_GetIP(context: *mut c_void) -> usize;
}

/// Adds the calls of this thread, innermost first.
pub(super) fn calls(trace: &mut Trace) {
    #[allow(unsafe_code)]
    // SAFETY: `each_frame` is called during this call alone, and with the
    // pointer to the trace that nothing else touches meanwhile.
    unsafe {
        _Unwind_Backtrace(each_frame, std::ptr::from_mut(trace).cast());
    }
}

extern "C" fn each_frame(context: *mut c_void, trace: *mut c_void) -> c_int {
    #[allow(unsafe_code)]
    // SAFETY: `context` is the one the unwinder passes for the time of this
    // call, `trace` is what `calls` gave it.
    let (address, trace) = unsafe { (_Unwind_GetIP(context), &mut *trace.cast::<Trace>()) };
    if address != 0 && trace.push_frame(address as u64) {
        GO_ON
    } else {
        ENOUGH
    }
}
