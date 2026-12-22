//! The Win32 calls of the shell: the only `unsafe` of this crate.
//!
//! These things have no safe wrapper in the crates the shell builds on:
//!
//! - **The state of a key** while another program has the focus
//!   (`GetAsyncKeyState`), which is what push to talk reads.
//! - **The client's own window** in front and on the screen: lurq shows and
//!   hides it (`parties_ui::window::Host`) and gives its handle, but has
//!   no command that gives a window the focus, and says whether one is in
//!   front or shown only to its own components. So those are asked of the
//!   system ([`bring_to_front`], [`is_in_front`], [`is_on_screen`]).
//! - **Who serves a named pipe**: the process at the other end of the
//!   single-instance pipe and the user it runs as, which decides whether
//!   a join link may be written into it.
//! - **The memory of the process** as the system counts it
//!   (`GetProcessMemoryInfo`), which the diagnostics overlay shows
//!   ([`private_working_set`]).
//! - **The proportions of a popped-out stream** while an edge of its
//!   window is dragged: lurq has no resize that keeps them. The window
//!   procedure is given a second one in front that answers the system's
//!   question about the new size ([`hold_shape`], [`shaped`], with the
//!   arithmetic of `parties_ui`).
//!
//! - **The textures of a video decoder** as the toolkit takes them: by raw
//!   handles it is to close ([`card_frames`]).
//!
//! - **Staying awake** during a call (`PowerSetRequest`), which
//!   `powercfg /requests` shows with its reason ([`StayAwake`]).
//!
//! - **The languages of the user** (`GetUserPreferredUILanguages`), which
//!   choose the one of the interface ([`preferred_languages`]).
//!
//! - **Passkeys and security keys**: `webauthn.dll`, in the module
//!   [`webauthn`] below this one, which has its own account of what it
//!   relies on.
//!
//! - **Who signed an executable**: `WinVerifyTrust`, in the module
//!   [`authenticode`] below this one, for the updater.
//!
//! Every function here is safe to call: it takes plain values, checks what
//! it gets back, and keeps no handle. The handle of a window comes from the
//! toolkit, which gives it for as long as the window is open; if the window
//! is destroyed in between, the calls fail and say so, which Win32 defines
//! for a handle that is no longer a window. The procedure the system calls
//! back (`keep_shape`) is given to it by this module alone and says at each
//! step what it relies on.

#![allow(unsafe_code)]

use core::ptr;
#[cfg(feature = "mcp")]
use core::{
    ffi::c_void,
    sync::atomic::{AtomicBool, AtomicI32, AtomicPtr, AtomicU32, Ordering},
};
use std::os::windows::io::{AsRawHandle, FromRawHandle, IntoRawHandle, OwnedHandle};
use std::sync::{Mutex, PoisonError};

use parties_core::video::{CardTexture, CardTextures};
use parties_ui::live::video::{CardFrames, CardSurface};
use parties_ui::model::{Edge, PopOutPlace, Proportions};
use parties_ui::window::NativeWindow;
use windows_sys::Win32::Foundation::{
    CloseHandle, HANDLE, HWND, INVALID_HANDLE_VALUE, LPARAM, LRESULT, POINT, RECT, WPARAM,
};
use windows_sys::Win32::Globalization::{GetUserPreferredUILanguages, MUI_LANGUAGE_NAME};
use windows_sys::Win32::Graphics::Gdi::{MONITOR_DEFAULTTONULL, MonitorFromPoint};
use windows_sys::Win32::Security::{
    EqualSid, GetTokenInformation, TOKEN_QUERY, TOKEN_USER, TokenUser,
};
use windows_sys::Win32::System::Pipes::GetNamedPipeServerProcessId;
use windows_sys::Win32::System::Power::{
    PowerCreateRequest, PowerRequestDisplayRequired, PowerRequestSystemRequired, PowerSetRequest,
};
use windows_sys::Win32::System::ProcessStatus::{
    K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS_EX2,
};
use windows_sys::Win32::System::SystemServices::POWER_REQUEST_CONTEXT_VERSION;
#[cfg(feature = "mcp")]
use windows_sys::Win32::System::Threading::GetCurrentThreadId;
use windows_sys::Win32::System::Threading::{
    GetCurrentProcess, OpenProcess, OpenProcessToken, POWER_REQUEST_CONTEXT_SIMPLE_STRING,
    PROCESS_QUERY_LIMITED_INFORMATION, REASON_CONTEXT, REASON_CONTEXT_0,
};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState;
use windows_sys::Win32::UI::Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass};
#[cfg(feature = "mcp")]
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CBT_CREATEWNDW, CW_USEDEFAULT, CallNextHookEx, EnumThreadWindows, GWL_EXSTYLE, GWL_STYLE,
    GetSystemMetrics, GetWindowLongPtrW, HCBT_ACTIVATE, HCBT_CREATEWND, HWND_MESSAGE, SM_CXSCREEN,
    SM_CYSCREEN, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER, SetWindowPos,
    SetWindowsHookExW, WH_CBT, WINDOWPOS, WM_WINDOWPOSCHANGING, WS_CHILD, WS_EX_TRANSPARENT,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    GetClientRect, GetForegroundWindow, GetWindowRect, IsIconic, IsWindowVisible,
    SetForegroundWindow, WM_NCDESTROY, WM_SIZING, WMSZ_BOTTOM, WMSZ_BOTTOMLEFT, WMSZ_BOTTOMRIGHT,
    WMSZ_LEFT, WMSZ_RIGHT, WMSZ_TOP, WMSZ_TOPLEFT, WMSZ_TOPRIGHT,
};

use crate::services::ServiceError;

pub mod authenticode;
pub mod webauthn;

/// The computer stays awake for as long as this lives: closing the handle
/// takes the request back.
#[derive(Debug)]
pub struct StayAwake(#[expect(dead_code, reason = "held, not read")] OwnedHandle);

impl StayAwake {
    /// Asks for it; with `screen`, the screen stays on as well.
    ///
    /// # Errors
    ///
    /// What the system reports.
    pub fn ask(screen: bool) -> Result<Self, ServiceError> {
        let mut reason: Vec<u16> = "In a voice room\0".encode_utf16().collect();
        let context = REASON_CONTEXT {
            Version: POWER_REQUEST_CONTEXT_VERSION,
            Flags: POWER_REQUEST_CONTEXT_SIMPLE_STRING,
            Reason: REASON_CONTEXT_0 {
                SimpleReasonString: reason.as_mut_ptr(),
            },
        };
        // SAFETY: the context says that it holds one string, which is
        // zero-terminated and lives until the call has copied it.
        let request = unsafe { PowerCreateRequest(&raw const context) };
        if request.is_null() || request == INVALID_HANDLE_VALUE {
            return Err(ServiceError::failed(std::io::Error::last_os_error()));
        }
        // SAFETY: the handle is a new one of the system, valid, and owned
        // by nobody else.
        let request = unsafe { OwnedHandle::from_raw_handle(request) };
        let kinds = [
            Some(PowerRequestSystemRequired),
            screen.then_some(PowerRequestDisplayRequired),
        ];
        for kind in kinds.into_iter().flatten() {
            // SAFETY: the handle is that of a power request, and is open.
            if unsafe { PowerSetRequest(request.as_raw_handle(), kind) } == 0 {
                return Err(ServiceError::failed(std::io::Error::last_os_error()));
            }
        }
        Ok(Self(request))
    }
}

/// The languages the user set for the interface of Windows, as tags
/// ("de-AT"), best first. None when the system does not say.
#[must_use]
pub fn preferred_languages() -> Vec<String> {
    let mut count = 0_u32;
    let mut length = 0_u32;
    // SAFETY: without a buffer the call writes the two numbers and nothing
    // else, which is how it is asked for the length.
    let asked = unsafe {
        GetUserPreferredUILanguages(MUI_LANGUAGE_NAME, &mut count, ptr::null_mut(), &mut length)
    };
    if asked == 0 {
        return Vec::new();
    }
    let mut names = vec![0_u16; length as usize];
    // SAFETY: the buffer has the length that is given with it, in
    // characters, and the call fails when the list no longer fits.
    let given = unsafe {
        GetUserPreferredUILanguages(
            MUI_LANGUAGE_NAME,
            &mut count,
            names.as_mut_ptr(),
            &mut length,
        )
    };
    if given == 0 {
        return Vec::new();
    }
    // Names that end in a zero each, and one more at the end.
    names
        .split(|unit| *unit == 0)
        .filter(|name| !name.is_empty())
        .map(String::from_utf16_lossy)
        .collect()
}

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

/// Gives the client's window the focus, in front of the others, once it is
/// on the screen. Returns whether it was: a window the toolkit has yet to
/// show or to bring back from the taskbar is left alone, and `false` says
/// to ask again.
pub fn bring_to_front(window: NativeWindow) -> bool {
    if !is_on_screen(window) {
        return false;
    }
    // SAFETY: the call takes a handle by value and fails cleanly when it is
    // no longer a window. It may be refused when another program holds the
    // foreground lock; the taskbar button then flashes instead.
    unsafe { SetForegroundWindow(window as HWND) };
    true
}

/// Whether `window` is the one the user works in: visible, not minimised,
/// and the foreground window.
#[must_use]
pub fn is_in_front(window: NativeWindow) -> bool {
    // SAFETY: no precondition.
    let front = unsafe { GetForegroundWindow() };
    front == window as HWND && is_on_screen(window)
}

/// Whether `window` is on the screen: visible and not minimised, whichever
/// window is in front.
#[must_use]
pub fn is_on_screen(window: NativeWindow) -> bool {
    let window = window as HWND;
    // SAFETY: both calls take a handle by value and answer "no" when it is
    // no longer a window.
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

/// The textures of a video decoder as the toolkit takes them, for
/// [`LiveOptions::card`](parties_ui::live::LiveOptions::card). The toolkit
/// closes the handles it is given, so it gets duplicates: the decoder's set
/// and the toolkit's frames end each in its own time, in any order.
///
/// `None` when a handle cannot be duplicated: the process has no room for
/// more, and the stream is shown from memory.
#[must_use]
pub fn card_frames(textures: &CardTextures) -> Option<CardFrames> {
    // Owned until every one is there: what was duplicated is closed when a
    // later one fails.
    let copies = textures
        .as_slice()
        .iter()
        .map(|texture| {
            Ok(match texture {
                CardTexture::Nv12(handle) => CardTexture::Nv12(handle.try_clone()?),
                CardTexture::Planes { luma, chroma } => CardTexture::Planes {
                    luma: luma.try_clone()?,
                    chroma: chroma.try_clone()?,
                },
            })
        })
        .collect::<std::io::Result<Vec<_>>>()
        .ok()?;
    let given = |handle: OwnedHandle| handle.into_raw_handle() as isize;
    let surfaces = copies
        .into_iter()
        .map(|texture| match texture {
            CardTexture::Nv12(handle) => CardSurface::Nv12(given(handle)),
            CardTexture::Planes { luma, chroma } => CardSurface::Planes {
                gray: given(luma),
                color: given(chroma),
            },
        })
        .collect();
    // SAFETY: a set of a decoder of `parties-encdec` holds NT handles of
    // shared textures of the kind each entry says, all of one kind and one
    // size (`parties_encdec::card`). The duplicates belong to nobody else,
    // and the frames close them. A handle of anything else would be refused
    // when the toolkit opens it.
    Some(unsafe { CardFrames::new(surfaces) })
}

/// The private working set of this process, in bytes: the pages that are
/// its own and in physical memory right now. It is the figure the task
/// manager shows as a program's memory, and the one the documents of the
/// rewrite count as "memory" (`docs/rust-rewrite/08-client-design.md`
/// section 9).
///
/// Not the working set, which adds the pages shared with other programs
/// (the system's libraries, the graphics driver's) and is nearly a
/// hundred megabytes for a bare window; and not the private bytes, which
/// count what was reserved and never touched, and what is paged out.
///
/// `None` when the system does not report it: it does from Windows 10
/// 22H2 on, and an older one refuses the size of the answer asked for.
#[must_use]
pub fn private_working_set() -> Option<u64> {
    let size = u32::try_from(size_of::<PROCESS_MEMORY_COUNTERS_EX2>()).ok()?;
    let mut counters = PROCESS_MEMORY_COUNTERS_EX2 {
        cb: size,
        PageFaultCount: 0,
        PeakWorkingSetSize: 0,
        WorkingSetSize: 0,
        QuotaPeakPagedPoolUsage: 0,
        QuotaPagedPoolUsage: 0,
        QuotaPeakNonPagedPoolUsage: 0,
        QuotaNonPagedPoolUsage: 0,
        PagefileUsage: 0,
        PeakPagefileUsage: 0,
        PrivateUsage: 0,
        PrivateWorkingSetSize: 0,
        SharedCommitUsage: 0,
    };
    // SAFETY: `GetCurrentProcess` has no precondition and returns the
    // pseudo-handle of this process, which is always valid, grants the
    // query and is not to be closed. `counters` is a live, writable
    // `PROCESS_MEMORY_COUNTERS_EX2` for the length of the call, and
    // `size` is its size in bytes: the call writes at most that many
    // bytes to it, and the three versions of the structure start alike,
    // so the pointer may be passed as one to the first of them, as the
    // function is declared. A system that does not know this version
    // fails the call and writes nothing.
    let known = unsafe {
        K32GetProcessMemoryInfo(GetCurrentProcess(), (&raw mut counters).cast(), size) != 0
    };
    if !known {
        return None;
    }
    u64::try_from(counters.PrivateWorkingSetSize).ok()
}

// --- The windows of a driven client ---

/// The hook of a driven client ([`never_take_focus`],
/// [`keep_off_the_main_monitor`]), once it is installed.
#[cfg(feature = "mcp")]
static DRIVEN_HOOK: AtomicPtr<c_void> = AtomicPtr::new(ptr::null_mut());

/// Whether the hook of a driven client refuses every activation.
#[cfg(feature = "mcp")]
static QUIET: AtomicBool = AtomicBool::new(false);

/// The fence of a driven client: where its windows are sent when one
/// would come onto the main monitor, and how often that was needed.
#[cfg(feature = "mcp")]
#[derive(Debug)]
struct Fence {
    up: AtomicBool,
    home_x: AtomicI32,
    home_y: AtomicI32,
    /// The windows the fence is around now, as the numbers of their
    /// handles; never more than [`MAX_FENCED`].
    windows: Mutex<Vec<usize>>,
    /// Changes of a window's place that were refused because they led
    /// onto the main monitor.
    refused: AtomicU32,
    /// Windows that were seen on the main monitor, where the person at
    /// the machine could see them too, and sent home.
    breaches: AtomicU32,
}

#[cfg(feature = "mcp")]
static FENCE: Fence = Fence {
    up: AtomicBool::new(false),
    home_x: AtomicI32::new(0),
    home_y: AtomicI32::new(0),
    windows: Mutex::new(Vec::new()),
    refused: AtomicU32::new(0),
    breaches: AtomicU32::new(0),
};

/// The most windows the fence keeps count of. A client has its main
/// window and at times the one of a stream; a window beyond the bound is
/// fenced all the same and not counted.
#[cfg(feature = "mcp")]
const MAX_FENCED: usize = 16;

/// How far onto the main monitor a window of a fenced client may reach,
/// in pixels: the frame of a window that is maximised on the monitor
/// beside it hangs over by a few.
#[cfg(feature = "mcp")]
const FENCE_REACH: i64 = 16;

/// The number `keep_off_main` is known by among the procedures of a
/// window.
#[cfg(feature = "mcp")]
const FENCE_SUBCLASS: usize = 0x5041_5246;

/// Whether a window at `x`, `y` of `width` by `height` pixels would be on
/// a main monitor of the size `main`, whose corner is the origin of the
/// virtual screen, by more than [`FENCE_REACH`]. A place or size the
/// system is still to choose (`CW_USEDEFAULT`) counts as on it: that is
/// where the system puts such a window.
#[cfg(feature = "mcp")]
fn reaches_main(x: i32, y: i32, width: i32, height: i32, main: (i32, i32)) -> bool {
    if x == CW_USEDEFAULT || width == CW_USEDEFAULT {
        return true;
    }
    let (left, top) = (i64::from(x), i64::from(y));
    let (right, bottom) = (left + i64::from(width), top + i64::from(height));
    left < i64::from(main.0) - FENCE_REACH
        && right > FENCE_REACH
        && top < i64::from(main.1) - FENCE_REACH
        && bottom > FENCE_REACH
}

/// The size of the main monitor in pixels.
#[cfg(feature = "mcp")]
fn main_monitor() -> (i32, i32) {
    // SAFETY: no precondition.
    unsafe { (GetSystemMetrics(SM_CXSCREEN), GetSystemMetrics(SM_CYSCREEN)) }
}

/// What the fence does with a change of a window's place.
#[cfg(feature = "mcp")]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Verdict {
    /// It leads nowhere near the main monitor.
    Let,
    /// It would bring the window onto the main monitor: it does not
    /// happen, and the window stays where it is.
    Refuse,
    /// The window is on the main monitor already, where staying is no
    /// answer: it goes home instead.
    SendHome,
}

/// The fence's answer to a change that leads to `asked`, for a window
/// that is at `now` (each left, top, width, height), on a main monitor
/// of the size `main`.
#[cfg(feature = "mcp")]
fn verdict(asked: (i32, i32, i32, i32), now: (i32, i32, i32, i32), main: (i32, i32)) -> Verdict {
    if !reaches_main(asked.0, asked.1, asked.2, asked.3, main) {
        Verdict::Let
    } else if reaches_main(now.0, now.1, now.2, now.3, main) {
        Verdict::SendHome
    } else {
        Verdict::Refuse
    }
}

/// The procedure a fenced window gets in front of its own: a change of
/// its place or size that would bring it onto the main monitor does not
/// happen, and a window that is there when it is about to show, as a new
/// one is whose place the system chose, shows at home instead.
#[cfg(feature = "mcp")]
unsafe extern "system" fn keep_off_main(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    _id: usize,
    _data: usize,
) -> LRESULT {
    if message == WM_WINDOWPOSCHANGING {
        // SAFETY: for `WM_WINDOWPOSCHANGING` the second parameter points
        // to a `WINDOWPOS` the system holds for the length of the message
        // and lets the window change; a null pointer gives `None`, and
        // nothing else reads or writes it while this procedure runs.
        if let Some(asked) = unsafe { (lparam as *mut WINDOWPOS).as_mut() } {
            let rect = window_rect(window);
            let now = (
                rect.left,
                rect.top,
                rect.right - rect.left,
                rect.bottom - rect.top,
            );
            let (x, y) = if asked.flags & SWP_NOMOVE == 0 {
                (asked.x, asked.y)
            } else {
                (now.0, now.1)
            };
            let (width, height) = if asked.flags & SWP_NOSIZE == 0 {
                (asked.cx, asked.cy)
            } else {
                (now.2, now.3)
            };
            match verdict((x, y, width, height), now, main_monitor()) {
                Verdict::Let => {}
                Verdict::Refuse => {
                    asked.flags |= SWP_NOMOVE | SWP_NOSIZE;
                    FENCE.refused.fetch_add(1, Ordering::Relaxed);
                }
                Verdict::SendHome => {
                    // SAFETY: the handle the system gave this procedure.
                    if unsafe { IsWindowVisible(window) } != 0 {
                        FENCE.breaches.fetch_add(1, Ordering::Relaxed);
                    }
                    asked.flags &= !SWP_NOMOVE;
                    asked.x = FENCE.home_x.load(Ordering::Relaxed);
                    asked.y = FENCE.home_y.load(Ordering::Relaxed);
                }
            }
        }
    }
    if message == WM_NCDESTROY {
        FENCE
            .windows
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .retain(|fenced| *fenced != window as usize);
        // SAFETY: the last message of a window; the procedure and the
        // number are the ones `fence_window` installed on this window.
        unsafe { RemoveWindowSubclass(window, Some(keep_off_main), FENCE_SUBCLASS) };
    }
    // SAFETY: the message is passed on to the window's own procedure with
    // the values the system gave this one.
    unsafe { DefSubclassProc(window, message, wparam, lparam) }
}

/// Where `window` is on the virtual screen; all zero when it is no
/// window.
#[cfg(feature = "mcp")]
fn window_rect(window: HWND) -> RECT {
    let mut rect = RECT {
        left: 0,
        top: 0,
        right: 0,
        bottom: 0,
    };
    // SAFETY: `rect` is a valid place for one `RECT` for the length of
    // the call; a handle that is no window makes the call fail and leaves
    // `rect` as it is.
    unsafe { GetWindowRect(window, &raw mut rect) };
    rect
}

/// Whether a window with these styles is one the fence is for: a window
/// of its own that can be seen. A part of another window moves with it,
/// and the toolkit's helper that takes no input and shows nothing stays
/// where it is.
#[cfg(feature = "mcp")]
fn fenced_kind(style: u32, extended: u32) -> bool {
    style & WS_CHILD == 0 && extended & WS_EX_TRANSPARENT == 0
}

/// Puts `window` behind the fence: its place cannot change to one on the
/// main monitor any more. On the thread that owns the window; doing it
/// again changes nothing.
#[cfg(feature = "mcp")]
fn fence_window(window: HWND) {
    // SAFETY: the procedure is a function of this module, which lives as
    // long as the program; a handle that is no window, or one of another
    // thread, makes the call fail, and then nothing was done. Installing
    // the same procedure under the same number again changes nothing.
    let fenced = unsafe { SetWindowSubclass(window, Some(keep_off_main), FENCE_SUBCLASS, 0) != 0 };
    if fenced {
        let mut windows = FENCE.windows.lock().unwrap_or_else(PoisonError::into_inner);
        let number = window as usize;
        if !windows.contains(&number) && windows.len() < MAX_FENCED {
            windows.push(number);
        }
    }
}

/// Sends `window` home when it is on the main monitor now, which counts
/// as a breach when it could be seen there.
#[cfg(feature = "mcp")]
fn send_home_from_main(window: HWND) {
    let rect = window_rect(window);
    if !reaches_main(
        rect.left,
        rect.top,
        rect.right - rect.left,
        rect.bottom - rect.top,
        main_monitor(),
    ) {
        return;
    }
    // SAFETY: a handle the system gave the hook or the enumeration; both
    // calls fail cleanly when it is no longer a window. The size, the
    // order and the focus are left as they are. The fence's own
    // procedure counts the breach when it sees this change.
    unsafe {
        SetWindowPos(
            window,
            ptr::null_mut(),
            FENCE.home_x.load(Ordering::Relaxed),
            FENCE.home_y.load(Ordering::Relaxed),
            0,
            0,
            SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
        );
    }
}

/// The styles of `window`: its own and its extended ones.
#[cfg(feature = "mcp")]
fn styles_of(window: HWND) -> (u32, u32) {
    // SAFETY: a handle that is no window makes the calls answer 0. The
    // styles are the low 32 bits of what is returned.
    unsafe {
        (
            GetWindowLongPtrW(window, GWL_STYLE) as u32,
            GetWindowLongPtrW(window, GWL_EXSTYLE) as u32,
        )
    }
}

/// Called for each window of the thread the fence goes up on: the ones
/// that exist already.
#[cfg(feature = "mcp")]
unsafe extern "system" fn fence_existing(window: HWND, _lparam: LPARAM) -> i32 {
    let (style, extended) = styles_of(window);
    if fenced_kind(style, extended) {
        fence_window(window);
        send_home_from_main(window);
    }
    1
}

/// The hook procedure of a driven client. The system calls it on the
/// hooked thread while it makes one of that thread's windows and before
/// it activates one; a non-zero answer to the second is "do not".
#[cfg(feature = "mcp")]
unsafe extern "system" fn driven_hook(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    let fenced = FENCE.up.load(Ordering::Relaxed);
    if code == HCBT_CREATEWND as i32 && fenced {
        // SAFETY: for `HCBT_CREATEWND` the second parameter points to a
        // `CBT_CREATEWNDW` the system holds for the length of the call,
        // and its `lpcs` to the parameters of the window being made;
        // null pointers give `None`. They are only read.
        let asked = unsafe {
            (lparam as *const CBT_CREATEWNDW)
                .as_ref()
                .and_then(|create| create.lpcs.as_ref())
        };
        // A window that takes messages only has no place.
        if let Some(asked) = asked
            && asked.hwndParent != HWND_MESSAGE
            && fenced_kind(asked.style as u32, asked.dwExStyle)
        {
            // For `HCBT_CREATEWND` the first parameter is the handle of
            // the new window. It exists and has its procedure, and has
            // got no message yet: the fence is around it before the
            // system chooses its place or shows it.
            fence_window(wparam as HWND);
        }
    }
    if code == HCBT_ACTIVATE as i32 {
        if fenced {
            // For `HCBT_ACTIVATE` the first parameter is the handle of
            // the window that is about to be activated.
            let window = wparam as HWND;
            let (style, extended) = styles_of(window);
            if fenced_kind(style, extended) {
                fence_window(window);
                send_home_from_main(window);
            }
        }
        if QUIET.load(Ordering::Relaxed) {
            return 1;
        }
    }
    // SAFETY: the three values are passed on as the system gave them,
    // which is what a hook procedure owes the next one; the first
    // argument is documented as ignored.
    unsafe { CallNextHookEx(ptr::null_mut(), code, wparam, lparam) }
}

/// Installs [`driven_hook`] on the calling thread, once. Returns whether
/// it is in place.
#[cfg(feature = "mcp")]
fn hook_driven_thread() -> bool {
    if !DRIVEN_HOOK.load(Ordering::Acquire).is_null() {
        return true;
    }
    // SAFETY: the procedure is a function of this module, which lives as
    // long as the program; a null module with the id of a thread of this
    // process is the documented form of a hook on that one thread;
    // `GetCurrentThreadId` has no precondition. The hook is never removed:
    // the system removes it with the thread.
    let hook = unsafe {
        SetWindowsHookExW(
            WH_CBT,
            Some(driven_hook),
            ptr::null_mut(),
            GetCurrentThreadId(),
        )
    };
    if hook.is_null() {
        return false;
    }
    DRIVEN_HOOK.store(hook, Ordering::Release);
    true
}

/// Keeps every window the calling thread has or opens from ever taking
/// the keyboard focus, for as long as the program runs: a client a test
/// drives beside a person at work (`--mcp --no-activate`). Maximising a
/// window, leaving full screen and opening a further window all activate
/// in the toolkit's hands; with this none of them does. Call it on the
/// window's thread.
///
/// Returns whether the hook is in place.
#[cfg(feature = "mcp")]
pub fn never_take_focus() -> bool {
    QUIET.store(true, Ordering::Relaxed);
    hook_driven_thread()
}

/// Keeps every window the calling thread has or opens off the main
/// monitor, for as long as the program runs: a client a test drives
/// beside a person who works on that monitor (`--mcp --position` with a
/// place that is not on it). A window that is maximised, made to fill a
/// screen or put back from either while it is on no monitor lands on the
/// main one, and so does a new window whose place the system chooses;
/// with this such a change does not happen, and a new window shows at
/// `home`. Call it on the window's thread, once its window exists.
///
/// Returns whether the fence is up: not when `home` is itself on the main
/// monitor, and not when the hook could not be installed.
#[cfg(feature = "mcp")]
pub fn keep_off_the_main_monitor(home: (i32, i32)) -> bool {
    if reaches_main(home.0, home.1, 1, 1, main_monitor()) {
        return false;
    }
    FENCE.home_x.store(home.0, Ordering::Relaxed);
    FENCE.home_y.store(home.1, Ordering::Relaxed);
    if !hook_driven_thread() {
        return false;
    }
    FENCE.up.store(true, Ordering::Relaxed);
    // SAFETY: the procedure is a function of this module and is called
    // only during this call; `GetCurrentThreadId` has no precondition.
    unsafe { EnumThreadWindows(GetCurrentThreadId(), Some(fence_existing), 0) };
    true
}

/// What the fence of [`keep_off_the_main_monitor`] is around and what it
/// had to do so far.
#[cfg(feature = "mcp")]
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FenceCounts {
    /// The windows it is around now.
    pub windows: u32,
    /// Where those of them that show are, as the system says it: left,
    /// top, width and height in pixels of the virtual screen.
    pub showing: Vec<[i32; 4]>,
    /// Changes of a window's place it refused.
    pub refused: u32,
    /// Windows that were seen on the main monitor and sent home.
    pub breaches: u32,
}

/// The counts of the fence; `None` without a fence.
#[cfg(feature = "mcp")]
#[must_use]
pub fn fence_counts() -> Option<FenceCounts> {
    if !FENCE.up.load(Ordering::Relaxed) {
        return None;
    }
    let windows = FENCE
        .windows
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .clone();
    let showing = windows
        .iter()
        .map(|number| *number as HWND)
        // SAFETY: a number the fence took from a handle of this process;
        // the call answers "no" when it is no longer a window.
        .filter(|window| unsafe { IsWindowVisible(*window) } != 0)
        .map(|window| {
            let rect = window_rect(window);
            [
                rect.left,
                rect.top,
                rect.right - rect.left,
                rect.bottom - rect.top,
            ]
        })
        .collect();
    Some(FenceCounts {
        windows: u32::try_from(windows.len()).unwrap_or(u32::MAX),
        showing,
        refused: FENCE.refused.load(Ordering::Relaxed),
        breaches: FENCE.breaches.load(Ordering::Relaxed),
    })
}

// --- The window of a popped-out stream ---

/// What a drag of an edge of the stream's window is held to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Shape {
    proportions: Proportions,
    /// The narrowest and the widest the picture gets, in pixels.
    widths: (u32, u32),
}

/// The shape the stream's window is kept in; `None` until
/// [`hold_shape`] said one.
static SHAPE: Mutex<Option<Shape>> = Mutex::new(None);

/// The number `keep_shape` is known by among the procedures of a window.
const SHAPE_SUBCLASS: usize = 0x5041_5254;

/// The edge of a window a `WM_SIZING` is about, from its first parameter.
fn edge_of(wparam: WPARAM) -> Option<Edge> {
    match u32::try_from(wparam).ok()? {
        WMSZ_LEFT => Some(Edge::Left),
        WMSZ_RIGHT => Some(Edge::Right),
        WMSZ_TOP => Some(Edge::Top),
        WMSZ_BOTTOM => Some(Edge::Bottom),
        WMSZ_TOPLEFT => Some(Edge::TopLeft),
        WMSZ_TOPRIGHT => Some(Edge::TopRight),
        WMSZ_BOTTOMLEFT => Some(Edge::BottomLeft),
        WMSZ_BOTTOMRIGHT => Some(Edge::BottomRight),
        _ => None,
    }
}

/// What a drag of `edge` may make of a window: `asked` is the rectangle of
/// the whole window the drag asks for, `frame` how much wider and higher
/// the window is than what it draws. The answer has the picture in
/// `shape`, and the edges the drag does not hold where they were.
fn shaped(asked: RECT, frame: (i32, i32), edge: Edge, shape: Shape) -> RECT {
    let inner =
        |outer: i32, frame: i32| u32::try_from(outer.saturating_sub(frame).max(1)).unwrap_or(1);
    let picture = PopOutPlace {
        x: asked.left,
        y: asked.top,
        width: inner(asked.right.saturating_sub(asked.left), frame.0),
        height: inner(asked.bottom.saturating_sub(asked.top), frame.1),
    }
    .sized(edge, shape.proportions, shape.widths.0, shape.widths.1);
    let outer = |inner: u32, frame: i32| {
        i32::try_from(inner)
            .unwrap_or(i32::MAX)
            .saturating_add(frame)
    };
    let (wide, high) = (
        outer(picture.width, frame.0),
        outer(picture.height, frame.1),
    );
    // The frame is on the far side of a corner that stays: a window whose
    // left edge is dragged keeps its right one.
    let (left, top) = (
        if edge.moves_left() {
            asked.right.saturating_sub(wide)
        } else {
            asked.left
        },
        if edge.moves_top() {
            asked.bottom.saturating_sub(high)
        } else {
            asked.top
        },
    );
    RECT {
        left,
        top,
        right: left.saturating_add(wide),
        bottom: top.saturating_add(high),
    }
}

/// How much wider and higher `window` is than what it draws: its frame,
/// where it has one. Zero for a handle that is no window.
fn frame_of(window: HWND) -> (i32, i32) {
    let empty = RECT {
        left: 0,
        top: 0,
        right: 0,
        bottom: 0,
    };
    let (mut outer, mut inner) = (empty, empty);
    // SAFETY: each pointer is a valid place for one `RECT` for the length
    // of its call; a handle that is no longer a window makes the calls
    // fail, which is checked.
    let known = unsafe {
        GetWindowRect(window, &raw mut outer) != 0 && GetClientRect(window, &raw mut inner) != 0
    };
    if !known {
        return (0, 0);
    }
    let extra = |outer: i32, inner: i32| outer.saturating_sub(inner).max(0);
    (
        extra(outer.right - outer.left, inner.right - inner.left),
        extra(outer.bottom - outer.top, inner.bottom - inner.top),
    )
}

/// The procedure [`shape_window`] puts in front of the window's own: it
/// answers `WM_SIZING`, which the system sends while the user drags an
/// edge, with a rectangle in the proportions of the picture, and passes
/// everything on.
unsafe extern "system" fn keep_shape(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    _id: usize,
    _data: usize,
) -> LRESULT {
    if message == WM_SIZING {
        let shape = *SHAPE.lock().unwrap_or_else(PoisonError::into_inner);
        let asked = lparam as *mut RECT;
        if let (Some(shape), Some(edge), false) = (shape, edge_of(wparam), asked.is_null()) {
            let frame = frame_of(window);
            // SAFETY: for `WM_SIZING` the second parameter points to a
            // `RECT` the system holds for the length of the message and
            // lets the window change; it was checked not to be null, and
            // nothing else reads or writes it while this procedure runs.
            unsafe { *asked = shaped(*asked, frame, edge, shape) };
        }
    }
    if message == WM_NCDESTROY {
        // SAFETY: the last message of a window; the procedure and the
        // number are the ones `shape_window` installed on this window.
        unsafe { RemoveWindowSubclass(window, Some(keep_shape), SHAPE_SUBCLASS) };
    }
    // SAFETY: the message is passed on to the window's own procedure with
    // the values the system gave this one.
    unsafe { DefSubclassProc(window, message, wparam, lparam) }
}

/// Makes `window` keep the shape of [`SHAPE`] while an edge is dragged.
/// On the thread that owns the window: the system installs the procedure
/// for that thread only, and refuses otherwise. Installing it again
/// changes nothing.
fn shape_window(window: HWND) -> bool {
    // SAFETY: the procedure is a function of this module, which lives as
    // long as the program; a handle that is no window, or one of another
    // thread, makes the call fail, which is what is returned.
    unsafe { SetWindowSubclass(window, Some(keep_shape), SHAPE_SUBCLASS, 0) != 0 }
}

/// Holds the window of a popped-out stream in shape: a drag of one of its
/// edges is held to `proportions` and to a picture between `narrowest` and
/// `widest` pixels wide. Call it on the window's thread, and again when the
/// proportions change. Returns whether the window is held.
pub fn hold_shape(
    window: NativeWindow,
    proportions: Proportions,
    narrowest: u32,
    widest: u32,
) -> bool {
    *SHAPE.lock().unwrap_or_else(PoisonError::into_inner) = Some(Shape {
        proportions,
        widths: (narrowest, widest),
    });
    shape_window(window as HWND)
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
    use core::ptr;
    use std::os::windows::io::AsRawHandle;

    use parties_ui::model::{Edge, PopOutPlace, Proportions};
    use windows_sys::Win32::Foundation::{HWND, RECT};
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DestroyWindow, HWND_MESSAGE, SendMessageW, WM_SIZING, WMSZ_BOTTOM,
        WMSZ_LEFT, WMSZ_RIGHT, WMSZ_TOPLEFT, WS_POPUP,
    };

    use super::{
        NativeWindow, SHAPE, Shape, bring_to_front, card_frames, edge_of, hold_shape, is_in_front,
        is_on_screen, pipe_server_is_this_user, private_working_set, shaped,
    };

    const WIDE: Shape = Shape {
        proportions: Proportions::WIDE,
        widths: (PopOutPlace::MIN_WIDTH, PopOutPlace::MAX_WIDTH),
    };

    /// The system says how much memory this process holds, and what it
    /// says is the memory of this process: it is more than a program can
    /// do with less, less than any machine has, and it follows what the
    /// process takes.
    #[test]
    fn the_private_working_set_is_this_processes_memory() {
        const MIB: u64 = 1024 * 1024;
        let before = private_working_set().expect("the system reports it");
        assert!(before > MIB, "{before} bytes is less than a process holds");
        assert!(before < 64 * 1024 * MIB, "{before} bytes is no test's");

        // 64 MiB of its own, every page written to: they are private and
        // in memory, so the figure goes up by most of them. (Other tests
        // run beside this one and take and give back memory of their own:
        // half of it is asked for.)
        let mut block = vec![0_u8; 64 * 1024 * 1024];
        for (index, byte) in block.iter_mut().enumerate().step_by(1024) {
            *byte = (index % 251) as u8 | 1;
        }
        let with_block = private_working_set().expect("the system reports it");
        assert!(
            std::hint::black_box(&block)
                .iter()
                .step_by(4096)
                .all(|byte| *byte != 0)
        );
        assert!(
            with_block >= before + 32 * MIB,
            "64 MiB were written to, and the figure went from {before} to {with_block}"
        );
    }

    fn rect(left: i32, top: i32, right: i32, bottom: i32) -> RECT {
        RECT {
            left,
            top,
            right,
            bottom,
        }
    }

    fn sides(rect: RECT) -> (i32, i32, i32, i32) {
        (rect.left, rect.top, rect.right, rect.bottom)
    }

    #[test]
    fn a_drag_of_an_edge_is_answered_in_the_shape_of_the_picture() {
        // A window without a frame, 480 by 270 at (100, 100): the right
        // edge pulled out by 160.
        let asked = rect(100, 100, 740, 370);
        assert_eq!(
            sides(shaped(asked, (0, 0), Edge::Right, WIDE)),
            (100, 100, 740, 460)
        );
        // The left edge: the right one stays.
        let asked = rect(-60, 100, 580, 370);
        assert_eq!(
            sides(shaped(asked, (0, 0), Edge::Left, WIDE)),
            (-60, 100, 580, 460)
        );
        // The top left corner: the bottom right one stays.
        let asked = rect(-60, 40, 580, 370);
        assert_eq!(
            sides(shaped(asked, (0, 0), Edge::TopLeft, WIDE)),
            (-60, 10, 580, 370)
        );
        // The bottom edge decides by the height.
        let asked = rect(100, 100, 580, 460);
        assert_eq!(
            sides(shaped(asked, (0, 0), Edge::Bottom, WIDE)),
            (100, 100, 740, 460)
        );
        // A window with a frame of 16 by 39: the picture is what keeps
        // the shape, and the frame stays around it.
        let asked = rect(0, 0, 656, 309);
        let answer = shaped(asked, (16, 39), Edge::Right, WIDE);
        assert_eq!(sides(answer), (0, 0, 656, 399));
        assert!(WIDE.proportions.fits(
            (answer.right - answer.left - 16) as u32,
            (answer.bottom - answer.top - 39) as u32
        ));
        // Never narrower than the narrowest, whatever is asked, and no
        // rectangle of nonsense makes it panic.
        let narrow = shaped(rect(100, 100, 110, 110), (0, 0), Edge::Right, WIDE);
        assert_eq!(sides(narrow), (100, 100, 340, 235));
        let turned = shaped(rect(500, 500, 100, 100), (0, 0), Edge::Left, WIDE);
        assert_eq!(turned.right - turned.left, 240);
        let far = shaped(
            rect(i32::MIN, i32::MIN, i32::MAX, i32::MAX),
            (i32::MAX, i32::MAX),
            Edge::BottomRight,
            WIDE,
        );
        assert!(far.right >= far.left && far.bottom >= far.top);
    }

    #[test]
    fn the_edge_of_a_drag_is_read_from_what_the_system_says() {
        assert_eq!(edge_of(WMSZ_LEFT as usize), Some(Edge::Left));
        assert_eq!(edge_of(WMSZ_BOTTOM as usize), Some(Edge::Bottom));
        assert_eq!(edge_of(WMSZ_TOPLEFT as usize), Some(Edge::TopLeft));
        // Every edge the model knows has its number, and no other number
        // is one: 1 to 8.
        let known: Vec<Edge> = (0..32).filter_map(edge_of).collect();
        assert_eq!(known.len(), Edge::ALL.len());
        for edge in Edge::ALL {
            assert!(known.contains(&edge), "{edge:?}");
        }
        assert_eq!(edge_of(0), None);
        assert_eq!(edge_of(9), None);
        assert_eq!(edge_of(usize::MAX), None);
    }

    /// A window that is never on the screen: a message-only one of the
    /// system's own "STATIC" class, without a frame. It has a window
    /// procedure and takes messages, and that is all; it is on no desktop.
    struct Unseen(HWND);

    impl Unseen {
        fn new() -> Self {
            let class: Vec<u16> = "STATIC".encode_utf16().chain([0]).collect();
            // SAFETY: the class name is a NUL-terminated UTF-16 string
            // that outlives the call and names a class the system
            // registers for every process; `HWND_MESSAGE` as the parent
            // makes a message-only window, which is never shown; the
            // other pointers are null, which each parameter allows.
            let window = unsafe {
                CreateWindowExW(
                    0,
                    class.as_ptr(),
                    ptr::null(),
                    WS_POPUP,
                    0,
                    0,
                    0,
                    0,
                    HWND_MESSAGE,
                    ptr::null_mut(),
                    ptr::null_mut(),
                    ptr::null(),
                )
            };
            assert!(!window.is_null(), "a message-only window");
            Self(window)
        }

        /// Asks the window what a drag of `edge` may make of `asked`, as
        /// the system does while the user drags.
        fn sizing(&self, edge: u32, mut asked: RECT) -> RECT {
            // SAFETY: the window is this test's own and of this thread;
            // the pointer is to a `RECT` on this stack that lives past
            // the call, which is what `WM_SIZING` carries. The message is
            // delivered before the call returns.
            unsafe {
                SendMessageW(self.0, WM_SIZING, edge as usize, &raw mut asked as isize);
            }
            asked
        }
    }

    impl Drop for Unseen {
        fn drop(&mut self) {
            // SAFETY: the handle is this test's own window, made on this
            // thread and destroyed once.
            unsafe { DestroyWindow(self.0) };
        }
    }

    #[test]
    fn the_second_procedure_of_a_window_answers_the_systems_question() {
        let hold = |window: NativeWindow, proportions| {
            hold_shape(window, proportions, WIDE.widths.0, WIDE.widths.1)
        };
        let window = Unseen::new();
        let handle = window.0 as NativeWindow;
        let asked = rect(100, 100, 740, 370);
        // Without the procedure the window leaves the rectangle alone.
        assert_eq!(sides(window.sizing(WMSZ_RIGHT, asked)), sides(asked));

        assert!(hold(handle, Proportions::WIDE));
        assert_eq!(
            sides(window.sizing(WMSZ_RIGHT, asked)),
            (100, 100, 740, 460)
        );
        assert_eq!(
            sides(window.sizing(WMSZ_LEFT, rect(-60, 100, 580, 370))),
            (-60, 100, 580, 460)
        );
        // A picture of 4 to 3 from here on; the procedure is there once,
        // however often it was asked for.
        assert!(hold(handle, Proportions::of(640, 480)));
        assert_eq!(
            sides(window.sizing(WMSZ_RIGHT, asked)),
            (100, 100, 740, 580)
        );
        // An edge the system never names changes nothing.
        assert_eq!(sides(window.sizing(0, asked)), sides(asked));
        // Dropped here: the window goes, and takes the procedure off
        // itself on its way.
        drop(window);
        // No window: nothing to install on.
        assert!(!hold(0, Proportions::WIDE));
        *SHAPE.lock().expect("the shape") = None;
    }

    #[test]
    fn a_window_that_does_not_show_is_neither_in_front_nor_brought_there() {
        let window = Unseen::new();
        for handle in [window.0 as NativeWindow, 0] {
            assert!(!is_on_screen(handle));
            assert!(!is_in_front(handle));
            // Asked again until the toolkit has shown it: the focus stays
            // where it is.
            assert!(!bring_to_front(handle));
        }
    }

    /// The rule of the fence of a driven client, on a main monitor of
    /// 3840 by 2160 pixels.
    #[cfg(feature = "mcp")]
    #[test]
    fn the_fence_tells_what_would_be_on_the_main_monitor() {
        use super::{CW_USEDEFAULT, Verdict, fenced_kind, reaches_main, verdict};
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            WS_CHILD, WS_EX_NOACTIVATE, WS_EX_TRANSPARENT, WS_POPUP, WS_THICKFRAME,
        };
        const MAIN: (i32, i32) = (3840, 2160);
        const HOME: (i32, i32, i32, i32) = (-30_000, 200, 2160, 1350);
        const SIDE: (i32, i32, i32, i32) = (-2400, 200, 2160, 1350);
        // What stays away from the main monitor happens.
        assert_eq!(verdict(SIDE, HOME, MAIN), Verdict::Let);
        assert_eq!(verdict((-3851, -11, 3862, 2182), SIDE, MAIN), Verdict::Let);
        // What leads onto it does not: maximised from where no monitor
        // is, and a place that reaches over by a part.
        assert_eq!(verdict((-11, -11, 3862, 2182), HOME, MAIN), Verdict::Refuse);
        assert_eq!(
            verdict((-1680, 200, 2160, 1350), HOME, MAIN),
            Verdict::Refuse
        );
        // A window that is there already, as a new one whose place the
        // system chose, goes home when it is shown or moved about there.
        assert_eq!(
            verdict((104, 104, 1200, 675), (104, 104, 1200, 675), MAIN),
            Verdict::SendHome
        );
        // And may leave by itself.
        assert_eq!(verdict(HOME, (104, 104, 1200, 675), MAIN), Verdict::Let);
        // A window of its own is fenced; a part of one and the toolkit's
        // unseen helper are not.
        assert!(fenced_kind(WS_POPUP | WS_THICKFRAME, 0));
        assert!(!fenced_kind(WS_CHILD, 0));
        assert!(!fenced_kind(WS_POPUP, WS_EX_TRANSPARENT | WS_EX_NOACTIVATE));
        // Where no monitor is, and on the monitor to the left.
        assert!(!reaches_main(-30_000, 200, 2160, 1350, MAIN));
        assert!(!reaches_main(-3840, 0, 3840, 2160, MAIN));
        // Maximised on the monitor to the left: its frame hangs over.
        assert!(!reaches_main(-3851, -11, 3862, 2182, MAIN));
        // On the monitor to the right, and above.
        assert!(!reaches_main(3840, 0, 3840, 2160, MAIN));
        assert!(!reaches_main(0, -2160, 3840, 2160, MAIN));
        // On the main monitor, wholly or with a part.
        assert!(reaches_main(0, 200, 1440, 900, MAIN));
        assert!(reaches_main(-11, -11, 3862, 2182, MAIN));
        assert!(reaches_main(-1000, 200, 2160, 1350, MAIN));
        // A place the system is to choose is one on the main monitor.
        assert!(reaches_main(CW_USEDEFAULT, CW_USEDEFAULT, 400, 300, MAIN));
        assert!(reaches_main(-30_000, 200, CW_USEDEFAULT, 0, MAIN));
        // A minimised window is far away, and nothing overflows.
        assert!(!reaches_main(-32_000, -32_000, 160, 28, MAIN));
        assert!(!reaches_main(i32::MAX, i32::MAX, i32::MAX, i32::MAX, MAIN));
    }

    /// The other answer, a pipe this process serves itself, is what the
    /// tests of `crate::instance` rest on: a handover between two ends of
    /// one process only arrives when the check says "this user".
    #[test]
    fn what_is_not_a_pipe_is_not_served_by_this_user() {
        let file = tempfile::tempfile().expect("a file");
        assert!(!pipe_server_is_this_user(&file));
    }

    /// Whether both handles are open in this process, and of one object.
    fn same_object(one: isize, other: isize) -> bool {
        // SAFETY: only compares: a value that is no open handle is refused.
        unsafe { windows_sys::Win32::Foundation::CompareObjectHandles(one as _, other as _) != 0 }
    }

    #[test]
    fn the_toolkit_gets_duplicates_of_a_decoders_handles() {
        use parties_core::video::{CardTexture, CardTextures};
        use parties_ui::live::video::CardSurface;

        // A file stands for each texture: only the handles are looked at.
        let handle = || std::fs::File::open(std::env::current_exe().unwrap()).unwrap();
        let textures = CardTextures::new(
            (0..3)
                .map(|_| CardTexture::Planes {
                    luma: handle().into(),
                    chroma: handle().into(),
                })
                .collect(),
        );
        let own: Vec<_> = textures
            .as_slice()
            .iter()
            .flat_map(|texture| match texture {
                CardTexture::Nv12(one) => vec![one.as_raw_handle() as isize],
                CardTexture::Planes { luma, chroma } => {
                    vec![
                        luma.as_raw_handle() as isize,
                        chroma.as_raw_handle() as isize,
                    ]
                }
            })
            .collect();
        let frames = card_frames(&textures).expect("the handles are duplicated");
        let given: Vec<_> = frames
            .surfaces()
            .iter()
            .flat_map(|surface| match surface {
                CardSurface::Planes { gray, color } => [*gray, *color],
                other => panic!("two planes were given: {other:?}"),
            })
            .collect();
        assert_eq!(given.len(), own.len());
        for (given, own) in given.iter().zip(&own) {
            assert_ne!(given, own);
            assert!(same_object(*given, *own));
        }
        // Either side ends first.
        drop(textures);
        assert!(given.iter().all(|given| same_object(*given, *given)));
        let again = CardTextures::new(vec![CardTexture::Nv12(handle().into())]);
        drop(card_frames(&again).expect("duplicated"));
        let CardTexture::Nv12(kept) = &again.as_slice()[0] else {
            unreachable!("one texture was made");
        };
        let kept = kept.as_raw_handle() as isize;
        assert!(same_object(kept, kept));
    }
}
