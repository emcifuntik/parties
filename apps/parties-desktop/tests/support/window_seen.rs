//! What the system says of a window and of the monitors, on Windows.

#![expect(unsafe_code, reason = "the place of a window is asked of the system")]

use core::ptr;

use windows_sys::Win32::Foundation::{HWND, LPARAM, POINT, RECT};
use windows_sys::Win32::Graphics::Gdi::{
    ClientToScreen, EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, MONITORINFO,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    GWL_STYLE, GetClientRect, GetWindowLongPtrW, GetWindowPlacement, GetWindowRect, IsIconic,
    IsWindowVisible, IsZoomed, WINDOWPLACEMENT, WS_CAPTION,
};

/// Left, top, right and bottom on the virtual screen.
pub type Sides = [i32; 4];

const NOWHERE: RECT = RECT {
    left: 0,
    top: 0,
    right: 0,
    bottom: 0,
};

fn sides(rect: RECT) -> Sides {
    [rect.left, rect.top, rect.right, rect.bottom]
}

#[derive(Clone, Copy, Debug)]
pub struct Monitor {
    pub whole: Sides,
    pub work: Sides,
}

/// What the system says of the window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Seen {
    /// winit takes the styles of a frame off in full screen only.
    pub framed: bool,
    pub maximised: bool,
    pub minimised: bool,
    /// Not hidden: a window in the tray is.
    pub shown: bool,
    pub outer: Sides,
    /// Where the window draws.
    pub client: Sides,
    /// Where "restore down" leads, as `WINDOWPLACEMENT` says it.
    pub normal: Sides,
}

pub fn look(window: HWND) -> Seen {
    let mut outer = NOWHERE;
    let mut client = NOWHERE;
    let mut corner = POINT { x: 0, y: 0 };
    let mut placement = WINDOWPLACEMENT {
        length: size_of::<WINDOWPLACEMENT>() as u32,
        flags: 0,
        showCmd: 0,
        ptMinPosition: corner,
        ptMaxPosition: corner,
        rcNormalPosition: NOWHERE,
    };
    // SAFETY: each pointer is a valid place for what its call writes,
    // and the placement says its size; a handle that is no window makes
    // the calls fail, which is checked.
    let (known, style, maximised, minimised, shown) = unsafe {
        (
            GetWindowRect(window, &raw mut outer) != 0
                && GetClientRect(window, &raw mut client) != 0
                && ClientToScreen(window, &raw mut corner) != 0
                && GetWindowPlacement(window, &raw mut placement) != 0,
            GetWindowLongPtrW(window, GWL_STYLE) as u32,
            IsZoomed(window) != 0,
            IsIconic(window) != 0,
            IsWindowVisible(window) != 0,
        )
    };
    assert!(known, "the window is there");
    Seen {
        framed: style & WS_CAPTION != 0,
        maximised,
        minimised,
        shown,
        outer: sides(outer),
        client: [
            corner.x,
            corner.y,
            corner.x + client.right,
            corner.y + client.bottom,
        ],
        normal: sides(placement.rcNormalPosition),
    }
}

unsafe extern "system" fn note_monitor(
    monitor: HMONITOR,
    _context: HDC,
    _place: *mut RECT,
    found: LPARAM,
) -> i32 {
    let mut info = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        rcMonitor: NOWHERE,
        rcWork: NOWHERE,
        dwFlags: 0,
    };
    // SAFETY: `info` is a valid place for one `MONITORINFO` and says its
    // size; `found` is the list `monitors` passed, which nothing else
    // touches during the enumeration.
    unsafe {
        if GetMonitorInfoW(monitor, &raw mut info) != 0 {
            (*(found as *mut Vec<Monitor>)).push(Monitor {
                whole: sides(info.rcMonitor),
                work: sides(info.rcWork),
            });
        }
    }
    1
}

pub fn monitors() -> Vec<Monitor> {
    let mut found: Vec<Monitor> = Vec::new();
    // SAFETY: the procedure is called during this call only, with the
    // list that lives as long.
    unsafe {
        EnumDisplayMonitors(
            ptr::null_mut(),
            ptr::null(),
            Some(note_monitor),
            (&raw mut found) as LPARAM,
        );
    }
    found
}
