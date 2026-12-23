//! The window of a popped-out stream keeps its proportions while an edge is
//! dragged, on macOS: `os::macos::stream_window` against windows of the
//! system. On Windows the tests are beside the code (`os/windows/win32.rs`).
//!
//! AppKit gives windows to the main thread only, and the test harness runs
//! no test there, so this program has a `main` of its own. It takes the
//! names, `--exact`, `--skip` and `--list` of the harness and says what it
//! did in the harness's words.
//!
//! **Nothing is seen and nobody is disturbed.** The windows are wholly
//! transparent and let every click through, and the program never comes to
//! the front. The drags are AppKit's own (`NSWindow` runs its loop for a
//! live resize), but the mouse in them is made of events this program sends
//! to itself: the pointer of the user does not move.
//!
//! That is why these checks are not ignored as others that need a screen
//! are. GitHub has to run them: nothing else notices when AppKit no longer
//! tells its observers in the order the shell relies on.

#[cfg(not(target_os = "macos"))]
fn main() {
    println!("test result: ok. 0 passed; 0 failed; 1 ignored (AppKit is on macOS only)");
}

#[cfg(target_os = "macos")]
fn main() -> std::process::ExitCode {
    on_a_mac::run()
}

#[cfg(target_os = "macos")]
#[expect(
    unsafe_code,
    reason = "a window and its delegate cannot be made without it"
)]
mod on_a_mac {
    use std::cell::Cell;
    use std::panic::{AssertUnwindSafe, catch_unwind};
    use std::process::ExitCode;
    use std::sync::{Mutex, PoisonError};
    use std::time::Duration;

    use objc2::rc::{Retained, autoreleasepool};
    use objc2::runtime::{NSObject, NSObjectProtocol, ProtocolObject};
    use objc2::{DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send};
    use objc2_app_kit::{
        NSApplication, NSApplicationActivationPolicy, NSBackingStoreType, NSEvent, NSEventMask,
        NSEventModifierFlags, NSEventType, NSScreen, NSWindow, NSWindowDelegate, NSWindowStyleMask,
    };
    use objc2_foundation::{
        NSDate, NSDefaultRunLoopMode, NSNotification, NSPoint, NSProcessInfo, NSRect, NSSize,
    };
    use parties_desktop::os;
    use parties_desktop::os::macos::stream_window::hold_shape;
    use parties_ui::model::{PopOutPlace, Proportions};
    use parties_ui::window::NativeWindow;

    /// What a check starts with, and what the windows open with, in points.
    const START: NSSize = NSSize {
        width: 480.0,
        height: 270.0,
    };
    const PLACE: NSPoint = NSPoint { x: 500.0, y: 400.0 };
    /// How far AppKit rounds a size: it makes whole points of it.
    const ROUNDING: f64 = 1.0;

    /// The style the toolkit gives a window without a frame, and one with
    /// a title bar.
    const BARE: NSWindowStyleMask =
        NSWindowStyleMask::Resizable.union(NSWindowStyleMask::Miniaturizable);
    const TITLED: NSWindowStyleMask = BARE.union(NSWindowStyleMask::Titled);

    /// What [`LikeTheToolkit`] keeps.
    #[derive(Default)]
    struct Seen {
        /// How often a drag began or ended.
        ends_of_drags: Cell<usize>,
        /// It is asking whether the window is maximised right now, which
        /// changes the window and is told to it as well.
        asking: Cell<bool>,
    }

    define_class!(
        // SAFETY: `NSObject` asks nothing of its subclasses, and this one
        // has no `Drop`.
        #[unsafe(super(NSObject))]
        #[thread_kind = MainThreadOnly]
        #[ivars = Seen]
        /// Does at both ends of a drag, which it counts, at each change of
        /// the size and at a close what the toolkit's window does (winit
        /// 0.30, `window_delegate.rs`): both ways it has of making AppKit
        /// forget the proportions of a window.
        struct LikeTheToolkit;

        // SAFETY: the protocol asks for nothing.
        unsafe impl NSObjectProtocol for LikeTheToolkit {}

        // SAFETY: the methods have the signature AppKit calls them with.
        unsafe impl NSWindowDelegate for LikeTheToolkit {
            #[unsafe(method(windowWillStartLiveResize:))]
            fn starts(&self, notification: &NSNotification) {
                self.set_steps(notification);
            }

            #[unsafe(method(windowDidResize:))]
            fn resized(&self, notification: &NSNotification) {
                if !self.ivars().asking.replace(true) {
                    ask_if_maximised(&window_of(notification));
                    self.ivars().asking.set(false);
                }
            }

            #[unsafe(method(windowDidEndLiveResize:))]
            fn ends(&self, notification: &NSNotification) {
                self.set_steps(notification);
            }

            #[unsafe(method(windowWillClose:))]
            fn closes(&self, notification: &NSNotification) {
                window_of(notification).setDelegate(None);
            }
        }
    );

    impl LikeTheToolkit {
        fn new(main: MainThreadMarker) -> Retained<Self> {
            let this = Self::alloc(main).set_ivars(Default::default());
            // SAFETY: the initialiser of `NSObject`, which takes nothing.
            unsafe { msg_send![super(this), init] }
        }

        fn set_steps(&self, notification: &NSNotification) {
            window_of(notification).setContentResizeIncrements(NSSize::new(1.0, 1.0));
            let count = &self.ivars().ends_of_drags;
            count.set(count.get() + 1);
        }
    }

    /// As winit does it (`is_zoomed`): a window without a title bar gets one
    /// for as long as the question takes.
    fn ask_if_maximised(window: &NSWindow) {
        let style = window.styleMask();
        let needed = NSWindowStyleMask::Titled | NSWindowStyleMask::Resizable;
        if !style.contains(needed) {
            window.setStyleMask(needed);
            window.isZoomed();
            window.setStyleMask(style);
        }
    }

    fn window_of(notification: &NSNotification) -> Retained<NSWindow> {
        let window = notification.object().expect("the window");
        window.downcast().expect("a window")
    }

    /// Lets the application do what is waiting for it, for a moment.
    fn settle(main: MainThreadMarker) {
        let app = NSApplication::sharedApplication(main);
        // SAFETY: a constant of Foundation, set before the program starts
        // and never changed.
        let mode = unsafe { NSDefaultRunLoopMode };
        while let Some(event) = app.nextEventMatchingMask_untilDate_inMode_dequeue(
            NSEventMask::Any,
            Some(&NSDate::dateWithTimeIntervalSinceNow(0.05)),
            mode,
            true,
        ) {
            app.sendEvent(&event);
        }
    }

    /// A window nobody sees, with a delegate like the toolkit's.
    struct Unseen {
        window: Retained<NSWindow>,
        delegate: Retained<LikeTheToolkit>,
    }

    impl Unseen {
        fn new(style: NSWindowStyleMask, main: MainThreadMarker) -> Self {
            // SAFETY: the arguments are plain values of the right types. The
            // window is not released by closing it, so that `window` stays
            // the owner of what it owns.
            let window = unsafe {
                let window = NSWindow::initWithContentRect_styleMask_backing_defer(
                    NSWindow::alloc(main),
                    NSRect::new(PLACE, START),
                    style,
                    NSBackingStoreType::Buffered,
                    false,
                );
                window.setReleasedWhenClosed(false);
                window
            };
            let delegate = LikeTheToolkit::new(main);
            window.setDelegate(Some(ProtocolObject::from_ref(&*delegate)));
            window.setAlphaValue(0.0);
            window.setIgnoresMouseEvents(true);
            // AppKit drags only what is on the screen.
            window.orderFrontRegardless();
            Self { window, delegate }
        }

        /// The number the shell is given for the window.
        fn number(&self) -> NativeWindow {
            let view = self.window.contentView().expect("a window has a view");
            Retained::as_ptr(&view) as NativeWindow
        }

        /// The size of what the window draws, in points.
        fn picture(&self) -> NSSize {
            self.window
                .contentRectForFrameRect(self.window.frame())
                .size
        }

        /// A window of [`START`] again, dragged at `from` (0 to 1 from its
        /// bottom left corner) by `by` points: the size of the picture then.
        fn dragged(&self, from: Way, by: Way) -> NSSize {
            self.window.setContentSize(START);
            self.window.setFrameOrigin(PLACE);
            // AppKit takes no hold of an edge that was moved just now.
            settle(self.window.mtm());
            let ends_of_drags = &self.delegate.ivars().ends_of_drags;
            let before = ends_of_drags.get();
            let app = NSApplication::sharedApplication(self.window.mtm());
            let frame = self.window.frame().size;
            // A point inside of the edge, where AppKit takes hold of it.
            let at = |share: f64, length: f64| 1.0 + share * (length - 2.0);
            let start = NSPoint::new(at(from.0, frame.width), at(from.1, frame.height));
            let moved = |part: f64| NSPoint::new(start.x + by.0 * part, start.y + by.1 * part);
            for step in 1..=10_i32 {
                let to = moved(f64::from(step) / 10.0);
                app.postEvent_atStart(&self.mouse(NSEventType::LeftMouseDragged, to), false);
            }
            app.postEvent_atStart(&self.mouse(NSEventType::LeftMouseUp, moved(1.0)), false);
            // AppKit runs the drag to its end in here.
            self.window
                .sendEvent(&self.mouse(NSEventType::LeftMouseDown, start));
            // What is left of the events is not for the next drag.
            settle(self.window.mtm());
            assert_eq!(
                ends_of_drags.get(),
                before + 2,
                "a drag that began and ended"
            );
            self.picture()
        }

        fn mouse(&self, kind: NSEventType, at: NSPoint) -> Retained<NSEvent> {
            NSEvent::mouseEventWithType_location_modifierFlags_timestamp_windowNumber_context_eventNumber_clickCount_pressure(
                kind,
                at,
                NSEventModifierFlags::empty(),
                NSProcessInfo::processInfo().systemUptime(),
                self.window.windowNumber(),
                None,
                0,
                1,
                1.0,
            )
            .expect("an event of the mouse")
        }
    }

    impl Drop for Unseen {
        fn drop(&mut self) {
            self.window.close();
        }
    }

    /// Holds `window` the way the client does.
    fn hold(window: &Unseen, proportions: Proportions) {
        let hold = os::hold_shape().expect("macOS has it");
        assert!(hold(Some(window.number()), proportions));
    }

    fn assert_fits(size: NSSize, (wide, high): (f64, f64), of: &str) {
        let wanted = size.width * high / wide;
        // Whole points: the width may be off by half of one as well.
        let off = ROUNDING.max(ROUNDING * high / wide);
        assert!((size.height - wanted).abs() <= off, "{of}: {size:?}");
    }

    /// To the right and up: a share of a window, or points.
    type Way = (f64, f64);

    /// Where a drag takes hold, and a pull of it outwards, which is in no
    /// proportions a picture here has.
    const EDGES: [(&str, Way, Way); 8] = [
        ("right", (1.0, 0.5), (160.0, 0.0)),
        ("left", (0.0, 0.5), (-160.0, 0.0)),
        ("top", (0.5, 1.0), (0.0, 90.0)),
        ("bottom", (0.5, 0.0), (0.0, -90.0)),
        ("top left", (0.0, 1.0), (-160.0, 40.0)),
        ("top right", (1.0, 1.0), (160.0, 40.0)),
        ("bottom left", (0.0, 0.0), (-160.0, -40.0)),
        ("bottom right", (1.0, 0.0), (160.0, -40.0)),
    ];

    fn every_edge_keeps_the_proportions_until_they_change(main: MainThreadMarker) {
        let window = Unseen::new(BARE, main);
        let free = window.dragged((1.0, 0.5), (160.0, 0.0));
        assert!(free.width > START.width, "{free:?}");
        assert_eq!(free.height, START.height, "nothing holds it yet");

        for (proportions, shape) in [
            (Proportions::WIDE, (16.0, 9.0)),
            (Proportions::of(640, 480), (4.0, 3.0)),
            (Proportions::of(1080, 1920), (9.0, 16.0)),
        ] {
            hold(&window, proportions);
            for (edge, from, by) in EDGES {
                let size = window.dragged(from, by);
                assert_ne!(size, START, "the {edge} edge does something");
                assert_fits(size, shape, edge);
                let told = window.window.contentAspectRatio();
                assert!(told.width > 0.0, "held after the {edge} edge as well");
            }
        }
    }

    fn the_bounds_are_pixels_of_the_screen(main: MainThreadMarker) {
        let window = Unseen::new(BARE, main);
        hold(&window, Proportions::WIDE);
        let scale = window.window.backingScaleFactor();
        println!("  a screen of {scale} pixels to a point");
        let pixels = |width: u32| f64::from(width) / scale;
        let narrow = window.dragged((1.0, 0.5), (-2000.0, 0.0));
        assert!(
            (narrow.width - pixels(PopOutPlace::MIN_WIDTH)).abs() <= ROUNDING,
            "{narrow:?}"
        );
        assert_fits(narrow, (16.0, 9.0), "the narrowest");
        // The widest is wider than most screens: what AppKit was told.
        let widest = window.window.contentMaxSize();
        assert_eq!(widest.width, pixels(PopOutPlace::MAX_WIDTH));
        // A drag begins on another screen, as far as the window is told.
        window.window.setContentMinSize(NSSize::new(400.0, 225.0));
        let again = window.dragged((1.0, 0.5), (-2000.0, 0.0));
        assert_eq!(again, narrow, "the bounds are worked out at each drag");
    }

    fn a_title_bar_is_no_part_of_the_picture(main: MainThreadMarker) {
        let window = Unseen::new(TITLED, main);
        let bar = window.window.frame().size.height - window.picture().height;
        assert!(bar > 0.0, "a window with a title bar");
        hold(&window, Proportions::WIDE);
        let size = window.dragged((1.0, 0.0), (160.0, -40.0));
        assert_ne!(size, START);
        assert_fits(size, (16.0, 9.0), "the picture");
        assert_eq!(window.window.frame().size.height - size.height, bar);
    }

    fn no_other_window_is_held(main: MainThreadMarker) {
        let other = Unseen::new(BARE, main);
        let first = Unseen::new(BARE, main);
        hold(&first, Proportions::WIDE);
        let size = other.dragged((1.0, 0.5), (160.0, 0.0));
        assert_eq!(size.height, START.height, "a window nobody named");

        // The next stream: its window was made after the first was held.
        let second = Unseen::new(BARE, main);
        hold(&second, Proportions::of(640, 480));
        let size = second.dragged((1.0, 0.0), (160.0, -40.0));
        assert_fits(size, (4.0, 3.0), "the second window");
    }

    fn a_window_that_is_gone_is_not_held(main: MainThreadMarker) {
        let hold = |number| hold_shape(number, Proportions::WIDE, 240, 3840);
        assert!(!hold(0), "no window");
        assert!(!hold(1) && !hold(-1), "nonsense");
        let gone = autoreleasepool(|_| {
            let window = Unseen::new(BARE, main);
            assert!(hold(window.number()));
            window.number()
        });
        assert!(!hold(gone), "closed and gone");
    }

    /// How long all the checks together may take. A drag that AppKit never
    /// ends would hold the program for ever.
    const TIME_LIMIT: Duration = Duration::from_secs(60);

    /// The check that is running.
    static RUNNING: Mutex<&str> = Mutex::new("");

    /// Ends the program with a failure when [`TIME_LIMIT`] is over.
    fn limit_the_time() {
        std::thread::spawn(|| {
            std::thread::sleep(TIME_LIMIT);
            let name = *RUNNING.lock().unwrap_or_else(PoisonError::into_inner);
            println!("test {name} ... FAILED");
            println!("  it was running when the limit of {TIME_LIMIT:?} for all checks was over");
            std::process::exit(1);
        });
    }

    /// The options of the harness that are followed by a value.
    const WITH_A_VALUE: [&str; 5] = ["--test-threads", "--color", "--format", "--logfile", "-Z"];

    /// What the arguments of the program ask for, as the harness reads them.
    #[derive(Default)]
    struct Asked {
        list: bool,
        exact: bool,
        names: Vec<String>,
        skipped: Vec<String>,
    }

    impl Asked {
        fn of(mut arguments: impl Iterator<Item = String>) -> Self {
            let mut asked = Self::default();
            while let Some(argument) = arguments.next() {
                match argument.as_str() {
                    "--list" => asked.list = true,
                    "--exact" => asked.exact = true,
                    "--skip" => asked.skipped.extend(arguments.next()),
                    option if WITH_A_VALUE.contains(&option) => drop(arguments.next()),
                    option if option.starts_with('-') => {}
                    name => asked.names.push(name.to_owned()),
                }
            }
            asked
        }

        fn wants(&self, name: &str) -> bool {
            let fits = |part: &String| {
                if self.exact {
                    name == part
                } else {
                    name.contains(part.as_str())
                }
            };
            (self.names.is_empty() || self.names.iter().any(fits)) && !self.skipped.iter().any(fits)
        }
    }

    type Check = fn(MainThreadMarker);

    pub fn run() -> ExitCode {
        let all: [(&str, Check); 5] = [
            (
                "every_edge_keeps_the_proportions_until_they_change",
                every_edge_keeps_the_proportions_until_they_change,
            ),
            (
                "the_bounds_are_pixels_of_the_screen",
                the_bounds_are_pixels_of_the_screen,
            ),
            (
                "a_title_bar_is_no_part_of_the_picture",
                a_title_bar_is_no_part_of_the_picture,
            ),
            ("no_other_window_is_held", no_other_window_is_held),
            (
                "a_window_that_is_gone_is_not_held",
                a_window_that_is_gone_is_not_held,
            ),
        ];
        let asked = Asked::of(std::env::args().skip(1));
        let mut checks = all.to_vec();
        checks.retain(|(name, _)| asked.wants(name));
        let count = checks.len();
        if asked.list {
            for (name, _) in checks {
                println!("{name}: test");
            }
            println!("\n{count} tests, 0 benchmarks");
            return ExitCode::SUCCESS;
        }
        let others = all.len() - count;
        if checks.is_empty() {
            println!("test result: ok. 0 passed; 0 failed; 0 ignored; {others} filtered out");
            return ExitCode::SUCCESS;
        }
        let main = MainThreadMarker::new().expect("the main thread");
        let app = NSApplication::sharedApplication(main);
        // In no Dock and never in front.
        app.setActivationPolicy(NSApplicationActivationPolicy::Prohibited);
        if NSScreen::screens(main).is_empty() {
            println!("test result: ok. 0 passed; 0 failed; {count} ignored (no screen)");
            return ExitCode::SUCCESS;
        }
        limit_the_time();
        let mut failed = 0;
        for (name, check) in checks {
            *RUNNING.lock().unwrap_or_else(PoisonError::into_inner) = name;
            let kept = catch_unwind(AssertUnwindSafe(|| autoreleasepool(|_| check(main)))).is_ok();
            failed += usize::from(!kept);
            println!("test {name} ... {}", if kept { "ok" } else { "FAILED" });
        }
        let word = if failed == 0 { "ok" } else { "FAILED" };
        let passed = count - failed;
        println!(
            "test result: {word}. {passed} passed; {failed} failed; 0 ignored; {others} filtered out"
        );
        ExitCode::from(u8::from(failed > 0))
    }
}
