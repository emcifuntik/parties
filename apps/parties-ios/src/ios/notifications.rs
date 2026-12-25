//! What iOS says to everybody in the process, through its notification centre.
//!
//! The states of the application come from lurq too, a turn of the loop later.
//! That is too late for what has to be done before iOS goes on: covering a
//! secret, and stopping the client.

#![allow(unsafe_code)]

use core::ptr::NonNull;

use block2::RcBlock;
use objc2::MainThreadMarker;
use objc2::rc::autoreleasepool;
use objc2_foundation::{
    NSNotification, NSNotificationCenter, NSNotificationName, NSSystemTimeZoneDidChangeNotification,
};

use super::uikit::on_main;

#[link(name = "UIKit", kind = "framework")]
unsafe extern "C" {
    static UIApplicationDidBecomeActiveNotification: &'static NSNotificationName;
    static UIApplicationWillResignActiveNotification: &'static NSNotificationName;
    static UIApplicationWillTerminateNotification: &'static NSNotificationName;
}

/// What this client listens to.
#[derive(Clone, Copy, Debug)]
pub(super) enum Notice {
    /// The application takes input.
    Active,
    /// It is about to take none any more: something lies over it, or it
    /// leaves the screen.
    Leaves,
    /// iOS ends it when everybody who listens is done.
    WillTerminate,
    /// The phone has another time zone.
    TimeZoneChanged,
}

impl Notice {
    fn name(self) -> &'static NSNotificationName {
        // SAFETY: constants of UIKit and Foundation, both of which the program
        // is linked with: the loader has set them before `main`.
        unsafe {
            match self {
                Self::Active => UIApplicationDidBecomeActiveNotification,
                Self::Leaves => UIApplicationWillResignActiveNotification,
                Self::WillTerminate => UIApplicationWillTerminateNotification,
                Self::TimeZoneChanged => NSSystemTimeZoneDidChangeNotification,
            }
        }
    }
}

/// Calls `heard` each time iOS says `notice`, for as long as the process
/// lives. UIKit says its own on the main thread, and goes on when `heard`
/// returns.
pub(super) fn on_notice(
    notice: Notice,
    heard: impl Fn(MainThreadMarker) + Clone + Send + Sync + 'static,
) {
    let block = RcBlock::new(move |_: NonNull<NSNotification>| {
        on_main(heard.clone());
    });
    autoreleasepool(|_| {
        // SAFETY: the name is one of the system's, and nobody in particular has
        // to send it. Without a queue the block runs on the thread that posts:
        // it holds `heard` alone, which is `Send` and `Sync`. The centre keeps
        // the block, and the observer it returns is never taken away.
        unsafe {
            NSNotificationCenter::defaultCenter().addObserverForName_object_queue_usingBlock(
                Some(notice.name()),
                None,
                None,
                &block,
            )
        };
    });
}
