//! What lies over a secret while the application is not in front
//! ([`Cover`]): a view of one colour over each window.
//!
//! UIKit tells that the application leaves on the main thread, and takes its
//! picture after that was answered, so the views are there in time. The
//! keyboard is a window of the system and is not covered; it suggests nothing
//! for the words of a phrase and shows none.

#![allow(unsafe_code)]

use std::cell::RefCell;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use objc2::rc::{Allocated, Retained};
use objc2::runtime::AnyObject;
use objc2::{MainThreadMarker, class, msg_send};
use objc2_core_foundation::CGRect;
use parties_phone::secrets::{Secrecy, SecretDisplay};

use super::notifications::{Notice, on_notice};
use super::uikit::{on_main, windows};
use crate::cover::{Cover, ground};

/// `UIViewAutoresizingFlexibleWidth` and `UIViewAutoresizingFlexibleHeight`: a
/// view that stays as large as its window when the phone is turned.
const AS_LARGE_AS_THE_WINDOW: usize = 1 << 1 | 1 << 4;

thread_local! {
    /// The views that lie over the windows now. The main thread's: no other
    /// has a [`MainThreadMarker`] to come here with.
    static VIEWS: RefCell<Vec<Retained<AnyObject>>> = const { RefCell::new(Vec::new()) };
}

/// Whether they do. One for the process, as the application is.
static COVER: Mutex<Cover> = Mutex::new(Cover::new());

fn cover() -> MutexGuard<'static, Cover> {
    COVER.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The curtain of this application.
pub(super) struct Curtain;

impl Curtain {
    /// The curtain, which listens to the system from now on. Made once.
    pub(super) fn hung() -> Arc<Self> {
        on_notice(Notice::Leaves, |main| {
            cover().leaves();
            draw(main);
        });
        on_notice(Notice::Active, |main| {
            cover().returns();
            draw(main);
        });
        Arc::new(Self)
    }
}

impl SecretDisplay for Curtain {
    fn keep(&self, secrecy: Secrecy) {
        cover().keep(secrecy);
        // It may have come while the application is away.
        on_main(draw);
    }
}

/// Puts the views there, or takes them away, as it holds now.
fn draw(main: MainThreadMarker) {
    let covers = cover().covers();
    VIEWS.with_borrow_mut(|views| {
        if covers && views.is_empty() {
            *views = windows(main)
                .iter()
                .map(|window| over(window, main))
                .collect();
            if views.is_empty() {
                tracing::error!("there is no window to cover, and it has a secret");
            }
        } else if !covers {
            for view in views.drain(..) {
                // SAFETY: a view that `over` made; the main thread, as the
                // marker says.
                let () = unsafe { msg_send![&view, removeFromSuperview] };
            }
        }
    });
}

/// An opaque view over everything in `window`.
fn over(window: &AnyObject, _main: MainThreadMarker) -> Retained<AnyObject> {
    let [red, green, blue] = ground().map(|part| f64::from(part) / 255.0);
    // SAFETY: the main thread, as the marker says. `window` is a `UIWindow`,
    // and so a view with bounds; the other messages go to what they are
    // declared for in `UIView.h` and `UIColor.h`, with values of those types.
    unsafe {
        let bounds: CGRect = msg_send![window, bounds];
        let view: Allocated<AnyObject> = msg_send![class!(UIView), alloc];
        let view: Retained<AnyObject> = msg_send![view, initWithFrame: bounds];
        let color: Retained<AnyObject> = msg_send![
            class!(UIColor),
            colorWithRed: red,
            green: green,
            blue: blue,
            alpha: 1.0_f64,
        ];
        let () = msg_send![&view, setBackgroundColor: &*color];
        let () = msg_send![&view, setAutoresizingMask: AS_LARGE_AS_THE_WINDOW];
        let () = msg_send![window, addSubview: &*view];
        view
    }
}
