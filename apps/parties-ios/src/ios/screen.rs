//! The screen of the phone while a stream is watched: the light that stays on,
//! and the bars of the system that go away.
//!
//! The light is a property of the application. The bars are a question UIKit
//! asks the view controller of the window, which is winit's. winit answers it
//! from two settings that lurq hands on to nobody; lurq itself takes only the
//! status bar away, and only while the phone lies on its side. So the two
//! answers of that class are replaced, as lurq replaces its answer about the
//! ways a phone may be turned: the bars are away when winit says so, or when a
//! stream fills the phone.

#![allow(unsafe_code)]

use core::mem::transmute;
use std::ffi::CStr;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};

use objc2::rc::Retained;
use objc2::runtime::{AnyClass, AnyObject, Bool, Imp, Sel};
use objc2::{MainThreadMarker, ffi, msg_send, sel};
use parties_phone::screen::{Screen, ScreenDisplay};

use super::uikit::{application, on_main, windows};

/// The class of winit's view controllers.
const CONTROLLER: &CStr = c"WinitUIViewController";

/// The type of a method that takes nothing and answers yes or no.
const YES_OR_NO: &CStr = c"B@:";

type Answer = unsafe extern "C-unwind" fn(&AnyObject, Sel) -> Bool;

/// What answered before; nothing where nobody did.
type Before = OnceLock<Option<Answer>>;

/// Whether a stream fills the phone.
static BARS_ARE_AWAY: AtomicBool = AtomicBool::new(false);

/// What winit answers by itself, once its answers were replaced.
static STATUS_BAR: Before = OnceLock::new();
static HOME_INDICATOR: Before = OnceLock::new();

/// The screen of this phone.
pub(super) struct PhoneScreen;

impl ScreenDisplay for PhoneScreen {
    fn set(&self, screen: Screen) {
        on_main(move |main| {
            stay_lit(screen.stays_lit, main);
            hide_bars(screen.hides_bars, main);
        });
    }
}

fn stay_lit(lit: bool, main: MainThreadMarker) {
    if let Some(application) = application(main) {
        // SAFETY: a property of `UIApplication` that is yes or no; the main
        // thread, as the marker says.
        let () = unsafe { msg_send![&application, setIdleTimerDisabled: lit] };
    }
}

fn hide_bars(away: bool, main: MainThreadMarker) {
    let Some(class) = AnyClass::get(CONTROLLER) else {
        // The stream plays all the same, under the bars.
        tracing::warn!("the window has another controller, and the bars stay");
        return;
    };
    BARS_ARE_AWAY.store(away, Ordering::Release);
    replace(class, sel!(prefersStatusBarHidden), &STATUS_BAR, status_bar);
    replace(
        class,
        sel!(prefersHomeIndicatorAutoHidden),
        &HOME_INDICATOR,
        home_indicator,
    );
    for window in windows(main) {
        // SAFETY: `window` is a `UIWindow`; its controller is one or nil, and
        // every view controller answers the two other messages. The main
        // thread, as the marker says.
        unsafe {
            let controller: Option<Retained<AnyObject>> = msg_send![&window, rootViewController];
            if let Some(controller) = controller {
                let () = msg_send![&controller, setNeedsStatusBarAppearanceUpdate];
                let () = msg_send![&controller, setNeedsUpdateOfHomeIndicatorAutoHidden];
            }
        }
    }
}

extern "C-unwind" fn status_bar(controller: &AnyObject, asked: Sel) -> Bool {
    answer(&STATUS_BAR, controller, asked)
}

extern "C-unwind" fn home_indicator(controller: &AnyObject, asked: Sel) -> Bool {
    answer(&HOME_INDICATOR, controller, asked)
}

fn answer(before: &Before, controller: &AnyObject, asked: Sel) -> Bool {
    let of_winit = before.get().copied().flatten().is_some_and(|before| {
        // SAFETY: the method that `replace` found under this selector, called
        // as the runtime called this one.
        unsafe { before(controller, asked) }.as_bool()
    });
    Bool::new(of_winit || BARS_ARE_AWAY.load(Ordering::Acquire))
}

/// Has the controllers of `class` answer `asked` with `now`, and keeps what
/// they answered before. Done once.
fn replace(class: &'static AnyClass, asked: Sel, before: &Before, now: Answer) {
    before.get_or_init(|| {
        let found: Option<Imp> = class
            .instance_method(asked)
            .map(|method| method.implementation());
        // SAFETY: both selectors are declared in `UIViewController.h` as
        // properties that are yes or no, and every method of such a property
        // has the type `Answer`. `now` has it too, and lives as long as the
        // program; `YES_OR_NO` says the same to the runtime. The class is one
        // of winit's, which is never disposed of.
        unsafe {
            let class = core::ptr::from_ref(class).cast_mut();
            ffi::class_replaceMethod(
                class,
                asked,
                transmute::<Answer, Imp>(now),
                YES_OR_NO.as_ptr(),
            );
            found.map(|found| transmute::<Imp, Answer>(found))
        }
    });
}
