//! A measurement of the budget "allocations per video frame in steady
//! state: zero" (`docs/rust-rewrite/08-client-design.md` section 9): a
//! counting allocator around a running send and receive pair. In a binary
//! of its own, because the allocator counts the whole process.
//!
//! It is a measurement, not the budget: the count includes the in-memory
//! link and the software codecs, and the pipelines do allocate per frame
//! today (see the numbers it prints with `--nocapture`). The assertion
//! only catches a regression to many allocations per frame.

mod support;

use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use parties_proto::ids::TrackId;
use support::{LinkConfig, Session, collecting_receive, h264_send, software_codecs};

struct Counting;

static ALLOCATIONS: AtomicU64 = AtomicU64::new(0);
static BYTES: AtomicU64 = AtomicU64::new(0);

// SAFETY: every call is forwarded to the system allocator unchanged; the
// counters are atomics and allocate nothing.
#[allow(unsafe_code)]
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        ALLOCATIONS.fetch_add(1, Ordering::Relaxed);
        BYTES.fetch_add(layout.size() as u64, Ordering::Relaxed);
        // SAFETY: the caller's contract, passed on.
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        // SAFETY: the caller's contract, passed on.
        unsafe { System.dealloc(ptr, layout) }
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        ALLOCATIONS.fetch_add(1, Ordering::Relaxed);
        BYTES.fetch_add(new_size as u64, Ordering::Relaxed);
        // SAFETY: the caller's contract, passed on.
        unsafe { System.realloc(ptr, layout, new_size) }
    }
}

#[global_allocator]
static GLOBAL: Counting = Counting;

#[test]
fn allocations_per_frame_in_steady_state() {
    let track = TrackId(1);
    // No picture queue: the display reads the latest slot.
    let mut receive = collecting_receive(track);
    receive.picture_queue = 0;
    let mut session = Session::start(
        h264_send(track, 30, 1_000_000),
        software_codecs(),
        receive,
        software_codecs(),
        LinkConfig::clean(5, 10_000),
        (320, 180),
        30,
    );
    session.run_for(Duration::from_secs(1));
    let frames_before = session.send.stats().frames_sent;
    let allocations_before = ALLOCATIONS.load(Ordering::Relaxed);
    let bytes_before = BYTES.load(Ordering::Relaxed);
    session.run_for(Duration::from_secs(3));
    let frames = session.send.stats().frames_sent - frames_before;
    let allocations = ALLOCATIONS.load(Ordering::Relaxed) - allocations_before;
    let bytes = BYTES.load(Ordering::Relaxed) - bytes_before;
    let _ = session.stop();

    let per_frame = allocations as f64 / frames.max(1) as f64;
    println!(
        "{frames} frames: {allocations} allocations ({per_frame:.1} per frame), \
         {} bytes per frame, sender, link and receiver together",
        bytes / frames.max(1)
    );
    assert!(frames > 30);
    assert!(per_frame < 200.0, "{per_frame:.1} allocations per frame");
}
