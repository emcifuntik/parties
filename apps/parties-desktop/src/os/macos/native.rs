//! The calls into macOS that have no safe wrapper: the only `unsafe` of
//! this crate on this system.
//!
//! - **The screens in use** (`CGGetActiveDisplayList`), which writes into
//!   memory of the caller ([`active_displays`]).
//! - **The return of the application**
//!   (`NSApplicationDidBecomeActiveNotification`): the user clicked the
//!   client in the Dock or went to it with the keyboard
//!   ([`on_became_active`]).
//! - **The resizing of a window** (`NSWindowDidResizeNotification`, and the
//!   ends of a drag of an edge), where the window of a popped-out stream is
//!   told its proportions again ([`on_resizing`]).
//! - **Staying awake** during a call (`NSProcessInfo`'s activities), which
//!   also keeps the system from slowing a client down that has no window
//!   on the screen ([`StayAwake`]).
//! - **The memory of the process** as the Activity Monitor counts it
//!   (`proc_pid_rusage`), which the diagnostics overlay shows
//!   ([`memory_footprint`]).
//! - **The buffer of a decoded picture** as the toolkit takes it: by a raw
//!   reference it retains ([`drawn_buffer`]).
//! - **Whether the keys of other programs may be read** (IOKit), which
//!   tells a user who refused from one who was never asked ([`key_access`]).
//!
//! Every function here is safe to call.

#![allow(unsafe_code)]

use core::mem::MaybeUninit;
use core::ptr::NonNull;

use block2::RcBlock;
use objc2::rc::Retained;
use objc2::runtime::{NSObjectProtocol, ProtocolObject};
use objc2_app_kit::{
    NSApplicationDidBecomeActiveNotification, NSWindow, NSWindowDidEndLiveResizeNotification,
    NSWindowDidResizeNotification, NSWindowWillStartLiveResizeNotification,
};
use objc2_core_graphics::{CGDirectDisplayID, CGError, CGGetActiveDisplayList};
use objc2_foundation::{
    NSActivityOptions, NSNotification, NSNotificationCenter, NSNotificationName, NSProcessInfo,
    NSString,
};

use parties_core::video::{CoreVideoBuffer, PixelBuffer};
use parties_ui::live::video::DrawnBuffer;

use crate::services::ServiceError;

/// The most screens that are asked for.
const MAX_DISPLAYS: u32 = 16;

/// The screens in use; none when the system does not say.
#[must_use]
pub fn active_displays() -> Vec<CGDirectDisplayID> {
    let mut displays = [0; MAX_DISPLAYS as usize];
    let mut count = 0_u32;
    // SAFETY: the array has room for the `MAX_DISPLAYS` numbers the call
    // may write, and both pointers are to live variables of this function.
    let result =
        unsafe { CGGetActiveDisplayList(MAX_DISPLAYS, displays.as_mut_ptr(), &raw mut count) };
    if result != CGError::Success {
        return Vec::new();
    }
    displays[..count.min(MAX_DISPLAYS) as usize].to_vec()
}

/// The buffer a decoded picture is in, for the toolkit to draw where it is
/// ([`LiveOptions::card`](parties_ui::live::LiveOptions::card)). The toolkit
/// holds the buffer for itself: the decoder does not write it again before
/// the toolkit has let go. `None` for a picture no decoder of the system
/// made.
#[must_use]
pub fn drawn_buffer(picture: &PixelBuffer) -> Option<DrawnBuffer> {
    let buffer = picture.buffer.downcast_ref::<CoreVideoBuffer>()?;
    // SAFETY: `buffer` is a live `CVPixelBuffer`, which `picture` keeps so
    // for the length of the call; the toolkit retains it.
    Some(unsafe { DrawnBuffer::retain(buffer.as_ptr().cast()) })
}

/// Calls `then` with each notification called `name`, on the thread that
/// posts it, until the observer that is returned is taken back.
fn observe(
    name: &NSNotificationName,
    then: impl Fn(&NSNotification) + Send + Sync + 'static,
) -> Retained<ProtocolObject<dyn NSObjectProtocol>> {
    let block = RcBlock::new(move |notification: NonNull<NSNotification>| {
        // SAFETY: the center gives the block a notification that lives for
        // the length of the call, and nothing keeps the reference.
        then(unsafe { notification.as_ref() });
    });
    // SAFETY: no object and no queue are given, so nothing can be of a
    // wrong type; the block may be sent to another thread, because what it
    // holds may (`Send + Sync`); and it is copied by the center.
    unsafe {
        NSNotificationCenter::defaultCenter().addObserverForName_object_queue_usingBlock(
            Some(name),
            None,
            None,
            &block,
        )
    }
}

/// Calls `then` each time the client becomes the application in front, on
/// the main thread, where AppKit posts this, for as long as the process
/// lives.
pub fn on_became_active(then: impl Fn() + Send + Sync + 'static) {
    // SAFETY: a constant of AppKit, set before the program starts and never
    // changed.
    let name = unsafe { NSApplicationDidBecomeActiveNotification };
    // Never taken back: the center keeps the observer.
    drop(observe(name, move |_| then()));
}

/// Something that is called with notifications for as long as this lives.
pub struct Observer(Retained<ProtocolObject<dyn NSObjectProtocol>>);

impl Drop for Observer {
    fn drop(&mut self) {
        // SAFETY: the object is the one the center returned for its
        // observer, and it is taken back here and nowhere else.
        unsafe { NSNotificationCenter::defaultCenter().removeObserver((*self.0).as_ref()) };
    }
}

/// Calls `then` with a window of the client as the user takes hold of one
/// of its edges, each time its size has changed, and as they let go. AppKit
/// posts all of it on the main thread. It tells its observers in the order
/// they came: those of a window that is there already, its delegate among
/// them, before this one.
#[must_use = "the windows are watched for as long as the observers live"]
pub fn on_resizing(then: fn(&NSWindow)) -> [Observer; 3] {
    // SAFETY: three constants of AppKit, set before the program starts and
    // never changed.
    let names = unsafe {
        [
            NSWindowWillStartLiveResizeNotification,
            NSWindowDidResizeNotification,
            NSWindowDidEndLiveResizeNotification,
        ]
    };
    names.map(|name| {
        Observer(observe(name, move |notification| {
            let window = notification.object();
            if let Some(window) = window.as_deref().and_then(|it| it.downcast_ref()) {
                then(window);
            }
        }))
    })
}

/// The computer stays awake for as long as this lives.
#[derive(Debug)]
pub struct StayAwake(Retained<ProtocolObject<dyn NSObjectProtocol>>);

// SAFETY: the object is a token that nothing but `endActivity:` is asked
// with, and `NSProcessInfo` may be used from any thread.
unsafe impl Send for StayAwake {}

impl StayAwake {
    /// Asks for it; with `screen`, the screen stays on as well.
    ///
    /// # Errors
    ///
    /// None on this system.
    pub fn ask(screen: bool) -> Result<Self, ServiceError> {
        // A call is work the user waits for, and sound is late at once: the
        // system then neither sleeps, nor puts the client to rest, nor
        // gathers its timers.
        let mut options = NSActivityOptions::UserInitiated | NSActivityOptions::LatencyCritical;
        if screen {
            options |= NSActivityOptions::IdleDisplaySleepDisabled;
        }
        let reason = NSString::from_str("In a voice room");
        let token = NSProcessInfo::processInfo().beginActivityWithOptions_reason(options, &reason);
        Ok(Self(token))
    }
}

impl Drop for StayAwake {
    fn drop(&mut self) {
        // SAFETY: the token is the one `beginActivityWithOptions:reason:`
        // returned, and it is ended here and nowhere else.
        unsafe { NSProcessInfo::processInfo().endActivity(&self.0) };
    }
}

/// What the user said to the client reading the keys while another program
/// has the focus.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeyAccess {
    Given,
    Refused,
    NotAsked,
}

/// Reading what the keyboard and the mouse send
/// (`kIOHIDRequestTypeListenEvent`).
const LISTEN: u32 = 1;

#[link(name = "IOKit", kind = "framework")]
unsafe extern "C" {
    safe fn IOHIDCheckAccess(request: u32) -> u32;
    safe fn IOHIDRequestAccess(request: u32) -> bool;
}

/// What the user said, without asking them.
#[must_use]
pub fn key_access() -> KeyAccess {
    match IOHIDCheckAccess(LISTEN) {
        0 => KeyAccess::Given,
        1 => KeyAccess::Refused,
        _ => KeyAccess::NotAsked,
    }
}

/// Makes the system ask the user. It does so once and does not wait for the
/// answer.
pub fn ask_for_keys() {
    let _ = IOHIDRequestAccess(LISTEN);
}

/// The memory the process holds, in bytes: its physical footprint, which is
/// what the Activity Monitor shows. `None` when the system does not say.
#[must_use]
pub fn memory_footprint() -> Option<u64> {
    let mut usage = MaybeUninit::<libc::rusage_info_v2>::zeroed();
    let own = libc::c_int::try_from(std::process::id()).ok()?;
    // SAFETY: the flavour says that the memory is a `rusage_info_v2`, which
    // is what it is; the call writes no more than that.
    let result = unsafe {
        libc::proc_pid_rusage(
            own,
            libc::RUSAGE_INFO_V2,
            usage.as_mut_ptr().cast::<libc::rusage_info_t>(),
        )
    };
    // SAFETY: all of it was zero, which is a value of each of its numbers,
    // whether the call wrote it or not.
    let usage = unsafe { usage.assume_init() };
    (result == 0).then_some(usage.ri_phys_footprint)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_process_holds_a_likely_amount_of_memory() {
        let bytes = memory_footprint().expect("macOS says");
        assert!((1 << 20..1 << 40).contains(&bytes), "{bytes} bytes");
    }

    #[test]
    fn the_screens_can_be_asked_for() {
        // A machine without a screen, as in CI, has none.
        assert!(active_displays().len() <= MAX_DISPLAYS as usize);
    }
}
