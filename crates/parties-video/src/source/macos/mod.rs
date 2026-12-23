//! Screens and windows of macOS through ScreenCaptureKit, which the system
//! has had since macOS 12.3, and its cameras through AVFoundation.
//!
//! | Module | What it does |
//! |---|---|
//! | [`enumerate`] | The lists of the picker |
//! | [`screen`] | The capture of a display or a window |
//! | [`camera`] | The cameras: their list and their capture |
//! | `inbox` | Where the system leaves a picture for the capture thread |
//! | [`transfer`] | The scaler and the preview reader of its pictures |
//! | [`thumbnail`] | The small pictures and the icons of the picker |
//!
//! # The permission
//!
//! macOS shows the screen only to a program its user allowed to record it,
//! in the system's settings. [`access`] asks whether that is so, and makes
//! the system ask the user the first time. An answer given while the
//! program runs counts from its next start: the system says so itself and
//! offers to start it again.
//!
//! # Threads
//!
//! ScreenCaptureKit answers on queues of its own. Whoever asks here waits
//! for the answer, at most [`ANSWER_WITHIN`], and so must not be the main
//! thread or a task of the engine.

pub mod camera;
pub mod enumerate;
mod inbox;
pub mod screen;
pub mod thumbnail;
pub mod transfer;

use core::time::Duration;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;

use block2::RcBlock;
use objc2::AllocAnyThread;
use objc2::rc::Retained;
use objc2_core_graphics::{
    CGMainDisplayID, CGPreflightScreenCaptureAccess, CGRequestScreenCaptureAccess,
};
use objc2_foundation::{NSArray, NSError};
use objc2_screen_capture_kit::{
    SCContentFilter, SCDisplay, SCShareableContent, SCStreamErrorCode, SCWindow,
};

use super::{SourceError, SourceKind};

/// How long the system may take over an answer. It takes a tenth of a
/// second; a system that is out of breath takes longer.
pub const ANSWER_WITHIN: Duration = Duration::from_secs(10);

/// What to capture, by the numbers the lists give
/// ([`ScreenTarget::id`](super::targets::ScreenTarget::id),
/// [`WindowTarget::id`](super::targets::WindowTarget::id)).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum CaptureTarget {
    /// A display, by its `CGDirectDisplayID`.
    Display(u64),
    /// A window, by its `CGWindowID`.
    Window(u64),
}

/// Whether the user lets the program record the screen. The first call that
/// finds they do not makes the system ask them, once for as long as the
/// program runs.
pub fn access() -> bool {
    static ASKED: AtomicBool = AtomicBool::new(false);
    CGPreflightScreenCaptureAccess()
        || (!ASKED.swap(true, Ordering::Relaxed) && CGRequestScreenCaptureAccess())
}

/// Why a call of ScreenCaptureKit failed.
fn failure(operation: &'static str, error: &NSError) -> SourceError {
    match SCStreamErrorCode(error.code()) {
        SCStreamErrorCode::UserDeclined => SourceError::NotAllowed(SourceKind::Screen),
        SCStreamErrorCode::UserStopped => SourceError::Stopped,
        SCStreamErrorCode(code) => SourceError::Platform {
            operation,
            code: code as i64,
        },
    }
}

/// Something the system hands to a block of ours on a queue of its own.
struct Handed<T: ?Sized>(Retained<T>);

// SAFETY: only what the system itself hands from one thread to another goes
// through here: the lists of ScreenCaptureKit and pictures of CoreGraphics,
// which nobody changes after they were made, and errors.
#[allow(unsafe_code)]
unsafe impl<T: ?Sized> Send for Handed<T> {}

/// Calls `ask` with a block that takes a value or an error, and waits for
/// the block to be called.
fn answer<T: objc2::Message + 'static>(
    operation: &'static str,
    ask: impl FnOnce(&block2::DynBlock<dyn Fn(*mut T, *mut NSError)>),
) -> Result<Retained<T>, SourceError> {
    let (say, heard) = mpsc::sync_channel(1);
    let block = RcBlock::new(move |value: *mut T, error: *mut NSError| {
        // SAFETY: the system gives the block live objects or null; both are
        // retained before it returns.
        #[allow(unsafe_code)]
        let (value, error) = unsafe { (Retained::retain(value), Retained::retain(error)) };
        let said = match (value, error) {
            (Some(value), _) => Ok(Handed(value)),
            (None, Some(error)) => Err(failure(operation, &error)),
            (None, None) => Err(SourceError::Platform { operation, code: 0 }),
        };
        // Nobody listens any more when the answer came too late.
        let _ = say.try_send(said);
    });
    ask(&block);
    heard
        .recv_timeout(ANSWER_WITHIN)
        .map_err(|_| SourceError::Unavailable("the system did not answer"))?
        .map(|handed| handed.0)
}

/// Calls `ask` with a block that takes an error or nothing, and waits for
/// the block to be called.
fn done(
    operation: &'static str,
    ask: impl FnOnce(&block2::DynBlock<dyn Fn(*mut NSError)>),
) -> Result<(), SourceError> {
    let (say, heard) = mpsc::sync_channel(1);
    let block = RcBlock::new(move |error: *mut NSError| {
        // SAFETY: a live error or null, looked at before the block returns.
        #[allow(unsafe_code)]
        let error = unsafe { error.as_ref() };
        let _ = say.try_send(error.map_or(Ok(()), |error| Err(failure(operation, error))));
    });
    ask(&block);
    heard
        .recv_timeout(ANSWER_WITHIN)
        .map_err(|_| SourceError::Unavailable("the system did not answer"))?
}

// SAFETY: a list the system made and nobody changes; its getters may be
// called from any thread.
#[allow(unsafe_code)]
unsafe impl Send for Content {}

/// The displays and the windows there are now, those on other desktops and
/// the minimised ones included; without the wallpaper and the icons on it.
struct Content(Retained<SCShareableContent>);

impl Content {
    fn now() -> Result<Self, SourceError> {
        if !access() {
            return Err(SourceError::NotAllowed(SourceKind::Screen));
        }
        // The first call into CoreGraphics connects the program to the
        // window server, which ScreenCaptureKit takes for granted and a
        // program without a window never did.
        CGMainDisplayID();
        answer("SCShareableContent", |block| {
            // SAFETY: the block takes what the method gives it, and the
            // system keeps its own reference to it until it has called it.
            #[allow(unsafe_code)]
            unsafe {
                SCShareableContent::getShareableContentExcludingDesktopWindows_onScreenWindowsOnly_completionHandler(
                    true, false, block,
                );
            }
        })
        .map(Self)
    }

    #[allow(unsafe_code)]
    fn displays(&self) -> Vec<Retained<SCDisplay>> {
        // SAFETY: a getter without arguments.
        unsafe { self.0.displays() }.to_vec()
    }

    #[allow(unsafe_code)]
    fn windows(&self) -> Vec<Retained<SCWindow>> {
        // SAFETY: a getter without arguments.
        unsafe { self.0.windows() }.to_vec()
    }

    #[allow(unsafe_code)]
    fn display(&self, id: u64) -> Option<Retained<SCDisplay>> {
        self.displays()
            .into_iter()
            // SAFETY: a getter without arguments.
            .find(|display| u64::from(unsafe { display.displayID() }) == id)
    }

    #[allow(unsafe_code)]
    fn window(&self, id: u64) -> Option<Retained<SCWindow>> {
        self.windows()
            .into_iter()
            // SAFETY: a getter without arguments.
            .find(|window| u64::from(unsafe { window.windowID() }) == id)
    }

    /// `target` alone, as a stream or a picture shows it. None when it is
    /// gone.
    #[allow(unsafe_code)]
    fn filter(&self, target: CaptureTarget) -> Option<Retained<SCContentFilter>> {
        let filter = SCContentFilter::alloc();
        Some(match target {
            CaptureTarget::Display(id) => {
                let display = self.display(id)?;
                // SAFETY: a live display of the list, and no windows.
                unsafe {
                    SCContentFilter::initWithDisplay_excludingWindows(
                        filter,
                        &display,
                        &NSArray::new(),
                    )
                }
            }
            CaptureTarget::Window(id) => {
                let window = self.window(id)?;
                // SAFETY: a live window of the list.
                unsafe { SCContentFilter::initWithDesktopIndependentWindow(filter, &window) }
            }
        })
    }
}
