//! A window in full screen fills its monitor, whatever it was before.
//!
//! winit's borderless full screen, which lurq asks for, takes the frame off
//! a window and gives it the size of its monitor, but leaves it maximised if
//! it was. And of a maximised window without decorations winit cuts what the
//! window draws in down to the work area, so a strip as large as the taskbar
//! stayed black. The procedure [`change`] puts in front of winit's answers
//! for a window in full screen, and for no other. It is not needed once lurq
//! is built on a winit that has
//! <https://github.com/rust-windowing/winit/pull/4918>, which fixes
//! <https://github.com/rust-windowing/winit/issues/4756>.
//!
//! A stream can also end while the window is minimised or hidden in the
//! tray. winit then shows the window as it takes it out of full screen, and
//! does not give a minimised one its frame back. So such a change waits
//! until the window is on the screen again, which the same procedure sees.
//! That pull request does not change this.

use core::cell::RefCell;
use core::ptr;

use parties_ui::window::{AskFullScreen, NativeWindow};
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MONITOR_DEFAULTTONULL, MONITORINFO, MonitorFromRect,
};
use windows_sys::Win32::UI::Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    GWL_STYLE, GetWindowLongPtrW, NCCALCSIZE_PARAMS, WM_NCCALCSIZE, WM_NCDESTROY,
    WM_WINDOWPOSCHANGED, WS_CAPTION,
};

use super::is_on_screen;

/// The number `in_full_screen` is known by among the procedures of a window.
const FULL_SCREEN_SUBCLASS: usize = 0x5041_524D;

thread_local! {
    /// The change of the main window's full screen that waits until the
    /// window is on the screen: the last one that was asked for. On the
    /// window's thread.
    static WAITS: RefCell<Option<AskFullScreen>> = const { RefCell::new(None) };
}

/// What a window with `style` draws in when it is given the place `asked`
/// on `monitor`: all of the monitor when the window is in full screen, and
/// `None`, which leaves it to winit, when it is not.
///
/// winit keeps the styles of a caption on every window, one without
/// decorations too, and takes them off for full screen. On the way in they
/// are off before the window has the size of the monitor: until then the
/// answer stays winit's, so that the window changes its size once and not
/// twice.
fn drawn_in(style: u32, asked: RECT, monitor: RECT) -> Option<RECT> {
    let framed = style & WS_CAPTION != 0;
    let covers = asked.left <= monitor.left
        && asked.top <= monitor.top
        && asked.right >= monitor.right
        && asked.bottom >= monitor.bottom;
    (!framed && covers).then_some(monitor)
}

/// The monitor a window at `place` is on, or the most of it; `None` when it
/// is on none.
fn monitor_at(place: &RECT) -> Option<RECT> {
    const EMPTY: RECT = RECT {
        left: 0,
        top: 0,
        right: 0,
        bottom: 0,
    };
    let mut info = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        rcMonitor: EMPTY,
        rcWork: EMPTY,
        dwFlags: 0,
    };
    // SAFETY: the first call reads one `RECT` through a reference and
    // answers null when no monitor is there. The second writes one
    // `MONITORINFO`, whose size it is told in the structure, and fails when
    // there is no such monitor (any more).
    let known = unsafe {
        let monitor = MonitorFromRect(ptr::from_ref(place), MONITOR_DEFAULTTONULL);
        !monitor.is_null() && GetMonitorInfoW(monitor, &raw mut info) != 0
    };
    known.then_some(info.rcMonitor)
}

/// The procedure [`change`] puts in front of the window's own: it answers
/// what a window in full screen draws in, and makes the change that waits
/// once the window is on the screen. Everything else is passed on.
unsafe extern "system" fn in_full_screen(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    _id: usize,
    _data: usize,
) -> LRESULT {
    if message == WM_NCCALCSIZE && wparam != 0 {
        // SAFETY: a `WM_NCCALCSIZE` whose first parameter is not zero
        // points with the second to `NCCALCSIZE_PARAMS` the system holds
        // for the length of the message and lets the window change; a null
        // pointer gives `None`, and nothing else reads or writes it while
        // this procedure runs.
        if let Some(params) = unsafe { (lparam as *mut NCCALCSIZE_PARAMS).as_mut() } {
            // The first rectangle is the window's new place on the way in,
            // and what it draws in on the way out.
            let asked = params.rgrc[0];
            // SAFETY: the handle the system gave this procedure. The styles
            // are the low 32 bits of what is returned.
            let style = unsafe { GetWindowLongPtrW(window, GWL_STYLE) } as u32;
            if let Some(drawn) =
                monitor_at(&asked).and_then(|monitor| drawn_in(style, asked, monitor))
            {
                params.rgrc[0] = drawn;
                return 0;
            }
        }
    }
    if message == WM_NCDESTROY {
        WAITS.take();
        // SAFETY: the last message of a window; the procedure and the
        // number are the ones `change` put on this window.
        unsafe { RemoveWindowSubclass(window, Some(in_full_screen), FULL_SCREEN_SUBCLASS) };
    }
    // SAFETY: the message is passed on to the window's own procedure with
    // the values the system gave this one.
    let answer = unsafe { DefSubclassProc(window, message, wparam, lparam) };
    // A window that is opened, or shown, gets its place.
    if message == WM_WINDOWPOSCHANGED
        && is_on_screen(window as NativeWindow)
        && let Some(ask) = WAITS.take()
        && !ask()
    {
        WAITS.set(Some(ask));
    }
    answer
}

/// Changes the full screen of the main window with `ask`, which asks the
/// toolkit for it: at once, or when the window is on the screen again if it
/// is minimised or hidden now, or about to be hidden. A change that waits is
/// replaced by the next one. In full screen the window draws on the whole of
/// its monitor. On the thread that owns the window. Returns whether it is
/// prepared for all that; if not, `ask` is called for a minimised window too,
/// and one that is hidden, or about to be, stays as it is until the next
/// change: nothing carries out what waits.
pub fn change(window: NativeWindow, ask: AskFullScreen) -> bool {
    // SAFETY: the procedure is a function of this module, which lives as
    // long as the program; a handle that is no window, or one of another
    // thread, makes the call fail, which is what is returned. Installing it
    // again changes nothing.
    let prepared = unsafe {
        SetWindowSubclass(
            window as HWND,
            Some(in_full_screen),
            FULL_SCREEN_SUBCLASS,
            0,
        ) != 0
    };
    let made = (is_on_screen(window) || !prepared) && ask();
    WAITS.set((!made).then_some(ask));
    prepared
}

#[cfg(test)]
mod tests {
    use windows_sys::Win32::Foundation::RECT;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        WS_CLIPSIBLINGS, WS_MAXIMIZE, WS_OVERLAPPEDWINDOW, WS_VISIBLE,
    };

    use super::drawn_in;

    /// A window of winit without decorations, and the same in full screen.
    const FRAMED: u32 = WS_OVERLAPPEDWINDOW | WS_CLIPSIBLINGS | WS_VISIBLE;
    const BARE: u32 = WS_CLIPSIBLINGS | WS_VISIBLE;

    type Sides = (i32, i32, i32, i32);
    /// The main monitor, and one to the left of it that is higher.
    const MAIN: Sides = (0, 0, 1920, 1080);
    const LEFT: Sides = (-2560, -360, 0, 1080);

    fn answer(style: u32, asked: Sides, monitor: Sides) -> Option<Sides> {
        let rect = |(left, top, right, bottom)| RECT {
            left,
            top,
            right,
            bottom,
        };
        drawn_in(style, rect(asked), rect(monitor))
            .map(|drawn| (drawn.left, drawn.top, drawn.right, drawn.bottom))
    }

    /// Maximised before or not, on whichever monitor, a window in full
    /// screen draws on all of it. Where the taskbar is does not come into
    /// it.
    #[test]
    fn a_window_in_full_screen_draws_on_the_whole_monitor() {
        for style in [BARE, BARE | WS_MAXIMIZE] {
            assert_eq!(answer(style, MAIN, MAIN), Some(MAIN));
            assert_eq!(answer(style, LEFT, LEFT), Some(LEFT));
            // The system may let a frame hang over the edges.
            let over = (-8, -8, 1928, 1088);
            assert_eq!(answer(style, over, MAIN), Some(MAIN));
        }
    }

    /// A maximised window is winit's to cut to the work area: also with a
    /// taskbar that hides itself, where the window is as large as the
    /// monitor and more, and with only its styles to tell it from one in
    /// full screen.
    #[test]
    fn a_maximised_window_is_left_to_the_work_area() {
        let maximised = FRAMED | WS_MAXIMIZE;
        for place in [
            // The taskbar at the bottom, at the left, and hidden.
            (-8, -8, 1928, 1048),
            (40, -8, 1928, 1088),
            (-8, -8, 1928, 1088),
            MAIN,
        ] {
            assert_eq!(answer(maximised, place, MAIN), None, "{place:?}");
        }
    }

    /// The styles go before the size changes and come back before the place
    /// does: in between nothing is drawn at a size that is neither.
    #[test]
    fn a_window_on_its_way_into_full_screen_keeps_its_size() {
        assert_eq!(answer(BARE | WS_MAXIMIZE, (-8, -8, 1928, 1048), MAIN), None);
        assert_eq!(answer(BARE, (100, 100, 1380, 820), MAIN), None);
    }
}
