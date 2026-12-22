//! How much a parser allocates: a global allocator that counts per thread,
//! and [`bounded`], which holds a piece of work to a limit.
//!
//! A library cannot install an allocator for its users, so the program that
//! runs the harnesses does:
//!
//! ```ignore
//! #[global_allocator]
//! static ALLOCATOR: parties_fuzz::alloc::Counting = parties_fuzz::alloc::Counting;
//! ```
//!
//! Without it [`bounded`] checks nothing. `tests/seeded.rs` and the targets
//! of `fuzz/` install it.

// The only `unsafe` of the crate: the allocator trait is unsafe to
// implement. Every call goes to the system's allocator with the arguments
// it came with.
#![allow(unsafe_code)]

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;

thread_local! {
    /// Bytes allocated less bytes freed on this thread. Negative when the
    /// thread frees what another one allocated.
    static LIVE: Cell<isize> = const { Cell::new(0) };
    /// The highest value of [`LIVE`] since [`bounded`] last reset it.
    static PEAK: Cell<isize> = const { Cell::new(0) };
}

/// The system's allocator, with a count per thread.
#[derive(Clone, Copy, Debug, Default)]
pub struct Counting;

fn count(change: isize) {
    // Without a thread-local (a thread that is ending) nothing is counted.
    let _ = LIVE.try_with(|live| {
        let now = live.get().wrapping_add(change);
        live.set(now);
        let _ = PEAK.try_with(|peak| peak.set(peak.get().max(now)));
    });
}

// SAFETY: every method passes its arguments to `System` unchanged and
// returns what `System` returned; counting touches only thread-local cells
// without destructors, which never allocate.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        count(layout.size().cast_signed());
        // SAFETY: the caller's promise about `layout` is passed on.
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, block: *mut u8, layout: Layout) {
        count(-layout.size().cast_signed());
        // SAFETY: the caller's promise about `block` and `layout` is
        // passed on; `block` came from `System`.
        unsafe { System.dealloc(block, layout) }
    }

    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        count(layout.size().cast_signed());
        // SAFETY: as in `alloc`.
        unsafe { System.alloc_zeroed(layout) }
    }

    unsafe fn realloc(&self, block: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        // The old block and the new one may exist at the same time.
        count(new_size.cast_signed());
        count(-layout.size().cast_signed());
        // SAFETY: as in `dealloc`, with the caller's promise about
        // `new_size`.
        unsafe { System.realloc(block, layout, new_size) }
    }
}

/// Runs `work` and gives back its result and the most bytes this thread
/// held at once beyond what it held before; 0 when [`Counting`] is not the
/// allocator of the program.
pub fn measured<T>(work: impl FnOnce() -> T) -> (T, usize) {
    let before = LIVE.get();
    PEAK.set(before);
    let result = work();
    let peak = PEAK.get().wrapping_sub(before);
    (result, usize::try_from(peak).unwrap_or(0))
}

/// Runs `work`, which may hold at most `limit` bytes at once.
///
/// # Panics
///
/// When it held more. That is a finding: a small input that costs much.
pub fn bounded<T>(limit: usize, work: impl FnOnce() -> T) -> T {
    let (result, peak) = measured(work);
    assert!(
        peak <= limit,
        "the parser held {peak} bytes at once; {limit} are allowed for this input"
    );
    result
}
