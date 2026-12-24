//! The little of UIKit that several modules need: the main thread, the
//! application, its windows. The wrapper of UIKit that comes with winit is for
//! an older `objc2` than ours, so UIKit is asked through the runtime of
//! Objective-C, as lurq does it.

#![allow(unsafe_code)]

use std::ffi::CStr;

use dispatch2::DispatchQueue;
use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::{MainThreadMarker, class, msg_send};
use objc2_foundation::{NSArray, NSSet};

/// The class of winit's view controllers: the one of the window the user sees.
pub(super) const CONTROLLER: &CStr = c"WinitUIViewController";

/// Runs `work` on the main thread: at once when this is it, and otherwise with
/// the next turn of its loop. Never waits.
pub(super) fn on_main(work: impl FnOnce(MainThreadMarker) + Send + 'static) {
    if let Some(main) = MainThreadMarker::new() {
        work(main);
    } else {
        DispatchQueue::main().exec_async(move || {
            if let Some(main) = MainThreadMarker::new() {
                work(main);
            }
        });
    }
}

/// The application; none before UIKit made it.
pub(super) fn application(_main: MainThreadMarker) -> Option<Retained<AnyObject>> {
    // SAFETY: the marker says that this is the main thread, where UIKit wants
    // to be asked. The answer is an object or nil.
    unsafe { msg_send![class!(UIApplication), sharedApplication] }
}

/// The windows of the application, on the screen or behind it. One of them is
/// lurq's own, without a picture, which reads the safe area.
pub(super) fn windows(main: MainThreadMarker) -> Vec<Retained<AnyObject>> {
    let Some(application) = application(main) else {
        return Vec::new();
    };
    // SAFETY: the main thread, as the marker says. By `UIApplication.h` this is
    // a set of scenes, which are objects.
    let scenes: Retained<NSSet<AnyObject>> = unsafe { msg_send![&application, connectedScenes] };
    let mut windows = Vec::new();
    for scene in scenes.allObjects() {
        // SAFETY: every object answers this.
        let has_windows: bool = unsafe { msg_send![&scene, isKindOfClass: class!(UIWindowScene)] };
        if has_windows {
            // SAFETY: the scene is a `UIWindowScene`, whose `windows` are by
            // its header an array of windows; the main thread, as above.
            let of_scene: Retained<NSArray<AnyObject>> = unsafe { msg_send![&scene, windows] };
            windows.extend(of_scene);
        }
    }
    windows
}
