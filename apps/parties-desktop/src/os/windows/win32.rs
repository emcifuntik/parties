//! The Win32 calls of the shell: the only `unsafe` of this crate.
//!
//! Two things have no safe wrapper in the crates the shell builds on:
//!
//! - **The state of a key** while another program has the focus
//!   (`GetAsyncKeyState`), which is what push to talk reads.
//! - **The client's own window**: lurq opens it and does not hand out its
//!   handle, and it has no command to hide a window or to bring it to the
//!   front. So the window is found by its title among the top-level
//!   windows of this process, and shown, hidden or asked about with the
//!   plain calls.
//!
//! Every function here is safe to call: it takes plain values, checks what
//! it gets back, and keeps no handle. A window handle is used in the same
//! function that found it; if the window is destroyed in between, the
//! calls fail and say so, which Win32 defines for a handle that is no
//! longer a window.

#![allow(unsafe_code)]

use core::ptr;

use windows_sys::Win32::Foundation::{HWND, POINT};
use windows_sys::Win32::Graphics::Gdi::{MONITOR_DEFAULTTONULL, MonitorFromPoint};
use windows_sys::Win32::System::Threading::GetCurrentProcessId;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    FindWindowExW, GetForegroundWindow, GetWindowThreadProcessId, IsIconic, IsWindowVisible,
    SW_HIDE, SW_RESTORE, SW_SHOW, SW_SHOWNOACTIVATE, SetForegroundWindow, ShowWindow,
};

/// The most top-level windows with the client's title that are looked at
/// before the search gives up. There is one; the bound is against a chain
/// that never ends.
const MAX_WINDOWS: usize = 1024;

/// Whether the key or mouse button with this virtual-key code is down
/// right now, whichever program has the focus.
#[must_use]
pub fn key_down(virtual_key: u16) -> bool {
    // SAFETY: `GetAsyncKeyState` takes a number and returns a number; it
    // has no precondition, and a code that names no key reads as "up".
    let state = unsafe { GetAsyncKeyState(i32::from(virtual_key)) };
    // The most significant bit says "down".
    state < 0
}

/// The top-level window of this process whose title is `title`.
fn own_window(title: &str) -> Option<HWND> {
    let title: Vec<u16> = title.encode_utf16().chain([0]).collect();
    // SAFETY: no precondition.
    let process = unsafe { GetCurrentProcessId() };
    let mut after: HWND = ptr::null_mut();
    for _ in 0..MAX_WINDOWS {
        // SAFETY: `title` is a NUL-terminated UTF-16 string that outlives
        // the call; a null parent and a null class are documented values
        // ("top-level windows", "any class"); `after` is null or a handle
        // this loop got from the same function.
        let window = unsafe { FindWindowExW(ptr::null_mut(), after, ptr::null(), title.as_ptr()) };
        if window.is_null() {
            return None;
        }
        let mut owner = 0_u32;
        // SAFETY: `owner` is a valid place for one `u32` for the length of
        // the call. A handle that stopped being a window makes the call
        // fail and leaves `owner` at 0, which is no process.
        unsafe { GetWindowThreadProcessId(window, &raw mut owner) };
        if owner == process {
            return Some(window);
        }
        after = window;
    }
    None
}

/// Shows the client's window, restoring it when it is minimised; with
/// `activate` it is also brought in front and given the focus. Returns
/// whether there is such a window.
pub fn show_own_window(title: &str, activate: bool) -> bool {
    let Some(window) = own_window(title) else {
        return false;
    };
    // SAFETY: `window` is a handle `own_window` just returned; each of the
    // three calls takes it by value and fails cleanly when it is no longer
    // a window.
    unsafe {
        let command = if IsIconic(window) != 0 {
            SW_RESTORE
        } else if activate {
            SW_SHOW
        } else {
            SW_SHOWNOACTIVATE
        };
        ShowWindow(window, command);
        if activate {
            // May be refused when another program holds the foreground
            // lock; the taskbar button then flashes instead.
            SetForegroundWindow(window);
        }
    }
    true
}

/// Hides the client's window: it leaves the screen and the taskbar.
/// Returns whether there is such a window.
pub fn hide_own_window(title: &str) -> bool {
    let Some(window) = own_window(title) else {
        return false;
    };
    // SAFETY: `window` is a handle `own_window` just returned; the call
    // fails cleanly when it is no longer a window.
    unsafe { ShowWindow(window, SW_HIDE) };
    true
}

/// Whether the client's window is the one the user works in: visible, not
/// minimised, and the foreground window.
#[must_use]
pub fn own_window_in_front(title: &str) -> bool {
    let Some(window) = own_window(title) else {
        return false;
    };
    // SAFETY: `GetForegroundWindow` has no precondition; the two others
    // take a handle `own_window` just returned and fail cleanly (they
    // answer "no") when it is no longer a window.
    unsafe {
        GetForegroundWindow() == window && IsWindowVisible(window) != 0 && IsIconic(window) == 0
    }
}

/// Whether a point of the virtual screen is on a monitor.
#[must_use]
pub fn point_on_monitor(x: i32, y: i32) -> bool {
    // SAFETY: the call takes a point by value and a documented flag
    // ("null when no monitor contains the point").
    let monitor = unsafe { MonitorFromPoint(POINT { x, y }, MONITOR_DEFAULTTONULL) };
    !monitor.is_null()
}
