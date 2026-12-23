//! How large the taskbar draws the icons of its tray.

use core::ptr;

use windows_sys::Win32::UI::HiDpi::{GetDpiForSystem, GetDpiForWindow, GetSystemMetricsForDpi};
use windows_sys::Win32::UI::WindowsAndMessaging::{FindWindowW, SM_CXSMICON};
use windows_sys::core::w;

/// The side of an icon in the tray, in pixels: 16 at 100 %, 24 at 150 %.
///
/// It goes by the scaling of the monitor the taskbar is on. The tray is
/// made before the window, when the toolkit may not have said yet that this
/// process knows about scaling, and until then `GetSystemMetrics` answers as
/// if there were none. `None` when the system does not say.
#[must_use]
pub fn icon_side() -> Option<u32> {
    // SAFETY: the name of the class is zero-terminated and static, and no
    // title is asked for. The call only looks the window up.
    let taskbar = unsafe { FindWindowW(w!("Shell_TrayWnd"), ptr::null()) };
    // SAFETY: the call takes any handle, and answers 0 for one that is null
    // or no longer a window.
    let scaling = match unsafe { GetDpiForWindow(taskbar) } {
        // SAFETY: the call has no precondition.
        0 => unsafe { GetDpiForSystem() },
        scaling => scaling,
    };
    // SAFETY: the call takes two numbers and returns one, 0 when it fails.
    let side = unsafe { GetSystemMetricsForDpi(SM_CXSMICON, scaling) };
    u32::try_from(side).ok().filter(|side| *side > 0)
}
