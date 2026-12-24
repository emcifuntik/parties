//! A crash outside Rust: a driver, a codec library, a stack that overflowed.
//!
//! The handler runs in a program that is broken. It takes no memory from the
//! heap and waits for no lock of ours: it writes the record of the crash
//! ([`crate::record`]) into a file that is open already, and the next start
//! makes the report. Then the system goes on with what it does with a
//! crash, as if nobody had looked. What may hang in there has an end
//! ([`watchdog`]).

#[cfg(any(windows, target_os = "linux"))]
mod watchdog;

use std::fs::File;
use std::ptr;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicPtr, Ordering};

use crash_handler::{CrashContext, CrashEventResult, CrashHandler};

use crate::trace::Trace;
use crate::{os, record};

/// The record of this run.
static RECORD: OnceLock<File> = OnceLock::new();
/// Crash reports are switched on.
static ARMED: AtomicBool = AtomicBool::new(false);
/// The memory the first crash is looked at with; null once it is taken.
static ROOM: AtomicPtr<Room> = AtomicPtr::new(ptr::null_mut());
#[cfg(any(windows, target_os = "linux"))]
static WATCHDOG: watchdog::Watchdog = watchdog::Watchdog::new();
/// How long a crash may be looked at. It takes a few milliseconds.
#[cfg(any(windows, target_os = "linux"))]
const MAX_LOOK: std::time::Duration = std::time::Duration::from_secs(5);

#[derive(Default)]
struct Room {
    trace: Trace,
    os: os::Room,
}

/// The handler could not be put in place.
#[derive(Debug, thiserror::Error)]
#[error("crashes outside Rust are not seen: {0}")]
pub(crate) struct NotInstalled(String);

/// Puts the handler in place, once in a run and for the rest of it: taking
/// it away again is not safe on Linux while other threads run. Switched off,
/// it does nothing ([`arm`]).
pub(crate) fn install(record: File) -> Result<(), NotInstalled> {
    if RECORD.set(record).is_err() {
        return Ok(());
    }
    ROOM.store(Box::into_raw(Box::default()), Ordering::Release);
    #[cfg(any(windows, target_os = "linux"))]
    WATCHDOG
        .start(MAX_LOOK, os::end_program)
        .map_err(|error| NotInstalled(error.to_string()))?;
    #[allow(unsafe_code)]
    // SAFETY: the function keeps to what a handler of a crash may do: no
    // memory from the heap, no lock of the program, and no panic: every
    // access to an array in it is checked.
    let event = unsafe { crash_handler::make_crash_event(on_crash) };
    let handler = CrashHandler::attach(event).map_err(|error| NotInstalled(error.to_string()))?;
    std::mem::forget(handler);
    Ok(())
}

/// Switches the handler on or off, from this moment on.
pub(crate) fn arm(on: bool) {
    ARMED.store(on, Ordering::Release);
}

/// The record of this run, once the handler is in place.
pub(crate) fn record() -> Option<&'static File> {
    RECORD.get()
}

fn on_crash(context: &CrashContext) -> CrashEventResult {
    // Not handled: Windows and macOS make their own report as ever, and on
    // Linux the signal ends the program.
    let go_on = CrashEventResult::Handled(false);
    if !ARMED.load(Ordering::Acquire) || is_told_already(context) {
        return go_on;
    }
    let Some(record) = RECORD.get() else {
        return go_on;
    };
    #[allow(unsafe_code)]
    // SAFETY: the pointer is the one `install` stored, of a box that is never
    // freed. Whoever swaps it out has it alone; a second crash gets null.
    let room = unsafe { ROOM.swap(ptr::null_mut(), Ordering::AcqRel).as_mut() };
    let Some(room) = room else {
        return go_on;
    };
    #[cfg(any(windows, target_os = "linux"))]
    WATCHDOG.begin();
    // The cause first: the stack may be what is broken.
    record::write_cause(record, os::cause(context));
    os::trace_crash(context, &mut room.os, &mut room.trace);
    // The modules before the calls: what lies in none of them is no call but
    // a word of the stack, and does not even get onto the disk.
    os::find_images(&mut room.trace);
    record::write_images(record, &room.trace);
    record::write_frames(record, &room.trace);
    #[cfg(any(windows, target_os = "linux"))]
    WATCHDOG.done();
    go_on
}

/// A panic that cannot go on ends in a signal of its own on Linux: it was
/// reported as the panic it is.
#[cfg(target_os = "linux")]
fn is_told_already(context: &CrashContext) -> bool {
    os::cause(context).code == libc::SIGABRT.unsigned_abs() && std::thread::panicking()
}

#[cfg(not(target_os = "linux"))]
fn is_told_already(_context: &CrashContext) -> bool {
    false
}
