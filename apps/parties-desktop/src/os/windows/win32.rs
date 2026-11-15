//! The Win32 calls of the shell: the only `unsafe` of this crate.
//!
//! Three things have no safe wrapper in the crates the shell builds on:
//!
//! - **The state of a key** while another program has the focus
//!   (`GetAsyncKeyState`), which is what push to talk reads.
//! - **The client's own window**: lurq opens it and does not hand out its
//!   handle, and it has no command to hide a window or to bring it to the
//!   front. So the window is found by its title among the top-level
//!   windows of this process, and shown, hidden or asked about with the
//!   plain calls.
//! - **Who serves a named pipe**: the process at the other end of the
//!   single-instance pipe and the user it runs as, which decides whether
//!   a join link may be written into it.
//!
//! Every function here is safe to call: it takes plain values, checks what
//! it gets back, and keeps no handle. A window handle is used in the same
//! function that found it; if the window is destroyed in between, the
//! calls fail and say so, which Win32 defines for a handle that is no
//! longer a window.

#![allow(unsafe_code)]

use core::ptr;
use std::os::windows::io::AsRawHandle;

use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, HWND, POINT};
use windows_sys::Win32::Graphics::Gdi::{MONITOR_DEFAULTTONULL, MonitorFromPoint};
use windows_sys::Win32::Security::{
    EqualSid, GetTokenInformation, TOKEN_QUERY, TOKEN_USER, TokenUser,
};
use windows_sys::Win32::System::Pipes::GetNamedPipeServerProcessId;
use windows_sys::Win32::System::Threading::{
    GetCurrentProcess, GetCurrentProcessId, OpenProcess, OpenProcessToken,
    PROCESS_QUERY_LIMITED_INFORMATION,
};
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

/// Whether the client's window is on the screen: visible and not
/// minimised, whichever window is in front.
#[must_use]
pub fn own_window_visible(title: &str) -> bool {
    let Some(window) = own_window(title) else {
        return false;
    };
    // SAFETY: both calls take a handle `own_window` just returned and fail
    // cleanly (they answer "no") when it is no longer a window.
    unsafe { IsWindowVisible(window) != 0 && IsIconic(window) == 0 }
}

/// Whether a point of the virtual screen is on a monitor.
#[must_use]
pub fn point_on_monitor(x: i32, y: i32) -> bool {
    // SAFETY: the call takes a point by value and a documented flag
    // ("null when no monitor contains the point").
    let monitor = unsafe { MonitorFromPoint(POINT { x, y }, MONITOR_DEFAULTTONULL) };
    !monitor.is_null()
}

/// The bytes of a [`UserBuffer`].
const USER_BUFFER_LEN: usize = 256;

/// Room for a `TOKEN_USER`: the structure and the identifier of the user it
/// points to, which the system writes behind it (68 bytes at most), aligned
/// as the structure needs.
#[repr(C, align(8))]
struct UserBuffer([u8; USER_BUFFER_LEN]);

/// A handle this module opened, closed when dropped.
struct Opened(HANDLE);

impl Drop for Opened {
    fn drop(&mut self) {
        // SAFETY: the handle came from the call that opened it, is owned by
        // this value alone and is closed here once.
        unsafe { CloseHandle(self.0) };
    }
}

/// Reads the user a process runs as into `buffer`. `false` when the system
/// does not say.
///
/// `process` must be a process handle that is open for the length of the
/// call: this module passes the pseudo handle of the current process, or
/// one it opened and still holds.
fn user_of(process: HANDLE, buffer: &mut UserBuffer) -> bool {
    let mut token: HANDLE = ptr::null_mut();
    // SAFETY: `process` is an open process handle (see above), and `token`
    // is a valid place for one handle for the length of the call.
    if unsafe { OpenProcessToken(process, TOKEN_QUERY, &raw mut token) } == 0 {
        return false;
    }
    let token = Opened(token);
    let mut written = 0_u32;
    // SAFETY: `token.0` is the open token; the buffer is writable for
    // `USER_BUFFER_LEN` bytes, which is the length given; `written` is a
    // valid place for one `u32`. A buffer that is too small makes the call
    // fail without writing past it.
    let read = unsafe {
        GetTokenInformation(
            token.0,
            TokenUser,
            buffer.0.as_mut_ptr().cast(),
            USER_BUFFER_LEN as u32,
            &raw mut written,
        )
    };
    read != 0 && written as usize >= size_of::<TOKEN_USER>()
}

/// Whether the process that serves the pipe `pipe` is connected to runs as
/// the same user as this one. `false` whenever the system does not say so:
/// the process ended, or it is another account's and may not be asked.
#[must_use]
pub fn pipe_server_is_this_user(pipe: &impl AsRawHandle) -> bool {
    let mut server = 0_u32;
    // SAFETY: the handle is borrowed from an open pipe, so it is valid for
    // the length of the call; `server` is a valid place for one `u32`. A
    // handle that is not the client end of a pipe makes the call fail.
    if unsafe { GetNamedPipeServerProcessId(pipe.as_raw_handle(), &raw mut server) } == 0 {
        return false;
    }
    // SAFETY: no precondition: a number that names no process, or one this
    // user may not ask about, gives a null handle.
    let process = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, server) };
    if process.is_null() {
        return false;
    }
    let process = Opened(process);
    let mut theirs = UserBuffer([0; USER_BUFFER_LEN]);
    let mut ours = UserBuffer([0; USER_BUFFER_LEN]);
    // SAFETY: no precondition; the pseudo handle it returns is never closed.
    let this_process = unsafe { GetCurrentProcess() };
    if !user_of(process.0, &mut theirs) || !user_of(this_process, &mut ours) {
        return false;
    }
    // SAFETY: `user_of` returned `true` for both buffers, so the system
    // wrote a whole `TOKEN_USER` at the start of each, whose `Sid` points
    // into the same buffer; the buffers are aligned for the structure and
    // live to the end of this function. `EqualSid` only reads the two
    // identifiers.
    unsafe {
        let theirs = (*theirs.0.as_ptr().cast::<TOKEN_USER>()).User.Sid;
        let ours = (*ours.0.as_ptr().cast::<TOKEN_USER>()).User.Sid;
        EqualSid(theirs, ours) != 0
    }
}

#[cfg(test)]
mod tests {
    use super::pipe_server_is_this_user;

    /// The other answer, a pipe this process serves itself, is what the
    /// tests of `crate::instance` rest on: a handover between two ends of
    /// one process only arrives when the check says "this user".
    #[test]
    fn what_is_not_a_pipe_is_not_served_by_this_user() {
        let file = tempfile::tempfile().expect("a file");
        assert!(!pipe_server_is_this_user(&file));
    }
}
