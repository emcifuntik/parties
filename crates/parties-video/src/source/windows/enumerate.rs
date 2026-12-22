//! The lists of the share picker on Windows: displays, windows, cameras.
//!
//! **Ran on a real machine once** (2026-11-15: a monitor captured and
//! shared, the picker's lists shown); its tests are `#[ignore]`d and were
//! not run (see the [parent module](super)).
//! The window filters are pure and tested
//! ([`filter_windows`](crate::source::targets::filter_windows)); this
//! module only reads what the system reports. The small pictures of
//! what it lists are taken by [`super::thumbnail`].
//!
//! The modes of a camera ([`camera_modes`], [`camera_devices`]) are
//! **written and compiled, never run**: reading them takes the camera for
//! the time of the call (its device source is made, asked for its media
//! types and shut down; no stream is started and no sample is read), and
//! that needs a camera.

use windows::Win32::Foundation::{CloseHandle, HWND, LPARAM, RECT};
use windows::Win32::Graphics::Dwm::{DWMWA_CLOAKED, DwmGetWindowAttribute};
use windows::Win32::Graphics::Gdi::{
    EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, MONITORINFO, MONITORINFOEXW,
};
use windows::Win32::Media::MediaFoundation::{
    IMFActivate, MF_DEVSOURCE_ATTRIBUTE_FRIENDLY_NAME, MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE,
    MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE_VIDCAP_GUID,
    MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE_VIDCAP_SYMBOLIC_LINK, MFCreateAttributes,
    MFEnumDeviceSources,
};
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::System::Threading::{
    GetCurrentProcessId, OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
    QueryFullProcessImageNameW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GA_ROOTOWNER, GWL_EXSTYLE, GetAncestor, GetForegroundWindow, GetWindowLongPtrW,
    GetWindowTextLengthW, GetWindowTextW, GetWindowThreadProcessId, IsWindowVisible,
    WS_EX_TOOLWINDOW,
};
use windows::core::{BOOL, GUID, PWSTR};

use super::camera::{OpenedCamera, ensure_media_foundation, open_camera, shut_down};
use super::platform_error;
use crate::limits::MAX_SHARE_TARGETS;
use crate::source::SourceError;
use crate::source::camera_format::CameraMode;
use crate::source::targets::{
    CameraDevice, CameraTarget, ScreenInfo, ScreenTarget, WindowInfo, WindowTarget,
    arrange_screens, filter_windows,
};

/// `MONITORINFOF_PRIMARY`.
const MONITOR_PRIMARY: u32 = 1;

/// The displays the picker offers, named and ordered
/// ([`arrange_screens`]): the main one first, then from left to right.
#[must_use]
pub fn screens() -> Vec<ScreenTarget> {
    extern "system" fn each(monitor: HMONITOR, _dc: HDC, _rect: *mut RECT, data: LPARAM) -> BOOL {
        // SAFETY: `data` is the address of the vector `screens` passes,
        // alive and not otherwise borrowed during the enumeration.
        #[allow(unsafe_code)]
        let list = unsafe { &mut *(data.0 as *mut Vec<ScreenInfo>) };
        // A bound on what is read; the list that is offered is shorter.
        if list.len() >= 8 * MAX_SHARE_TARGETS {
            return BOOL::from(false);
        }
        let mut info = MONITORINFOEXW::default();
        info.monitorInfo.cbSize = core::mem::size_of::<MONITORINFOEXW>() as u32;
        // SAFETY: `info` is a MONITORINFOEXW with its size set, which the
        // call accepts in place of a MONITORINFO.
        #[allow(unsafe_code)]
        let ok = unsafe { GetMonitorInfoW(monitor, (&raw mut info).cast::<MONITORINFO>()) };
        if ok.as_bool() {
            let rect = info.monitorInfo.rcMonitor;
            let name_len = info
                .szDevice
                .iter()
                .position(|&c| c == 0)
                .unwrap_or(info.szDevice.len());
            list.push(ScreenInfo {
                id: monitor.0 as usize as u64,
                device: String::from_utf16_lossy(&info.szDevice[..name_len]),
                // The display's rectangle on the virtual desktop: the
                // primary display has its corner at 0, 0.
                x: rect.left,
                y: rect.top,
                width: (rect.right - rect.left).unsigned_abs(),
                height: (rect.bottom - rect.top).unsigned_abs(),
                primary: info.monitorInfo.dwFlags & MONITOR_PRIMARY != 0,
            });
        }
        BOOL::from(true)
    }

    let mut list: Vec<ScreenInfo> = Vec::new();
    // SAFETY: the callback matches `MONITORENUMPROC` and uses `data` only
    // as the vector passed here, which outlives the synchronous call.
    #[allow(unsafe_code)]
    let _ = unsafe { EnumDisplayMonitors(None, None, Some(each), LPARAM(&raw mut list as isize)) };
    arrange_screens(list)
}

/// What the system reports of one window.
fn window_info(window: HWND) -> WindowInfo {
    // SAFETY: every call below takes any window handle and only reads; the
    // buffers are sized as the calls are told.
    #[allow(unsafe_code)]
    unsafe {
        let visible = IsWindowVisible(window).as_bool();
        let mut cloaked = 0_u32;
        let cloaked = DwmGetWindowAttribute(
            window,
            DWMWA_CLOAKED,
            (&raw mut cloaked).cast(),
            core::mem::size_of::<u32>() as u32,
        )
        .is_ok()
            && cloaked != 0;
        let length = GetWindowTextLengthW(window).max(0) as usize;
        let mut title = vec![0_u16; length.min(1024) + 1];
        let copied = GetWindowTextW(window, &mut title).max(0) as usize;
        let ex_style = GetWindowLongPtrW(window, GWL_EXSTYLE) as u32;
        let mut process_id = 0_u32;
        GetWindowThreadProcessId(window, Some(&mut process_id));
        WindowInfo {
            id: window.0 as usize as u64,
            title: String::from_utf16_lossy(&title[..copied.min(title.len())]),
            process_name: process_name(process_id),
            process_id,
            visible,
            cloaked,
            tool_window: ex_style & WS_EX_TOOLWINDOW.0 != 0,
        }
    }
}

/// The file name of a process's executable, when it can be read.
fn process_name(process_id: u32) -> Option<String> {
    // SAFETY: the process handle is opened for a limited query, used for
    // one call with a buffer of the size it is told, and closed.
    #[allow(unsafe_code)]
    unsafe {
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, process_id).ok()?;
        let mut buffer = [0_u16; 1024];
        let mut length = buffer.len() as u32;
        let result = QueryFullProcessImageNameW(
            process,
            PROCESS_NAME_WIN32,
            PWSTR(buffer.as_mut_ptr()),
            &mut length,
        );
        let _ = CloseHandle(process);
        result.ok()?;
        let path = String::from_utf16_lossy(&buffer[..(length as usize).min(buffer.len())]);
        path.rsplit(['\\', '/']).next().map(str::to_owned)
    }
}

/// The windows the picker offers, front to back, filtered
/// ([`filter_windows`]).
#[must_use]
pub fn windows() -> Vec<WindowTarget> {
    extern "system" fn each(window: HWND, data: LPARAM) -> BOOL {
        // SAFETY: `data` is the address of the vector `windows` passes,
        // alive and not otherwise borrowed during the enumeration.
        #[allow(unsafe_code)]
        let list = unsafe { &mut *(data.0 as *mut Vec<WindowInfo>) };
        list.push(window_info(window));
        // A bound on what is read; the filter keeps fewer.
        BOOL::from(list.len() < 8 * MAX_SHARE_TARGETS)
    }

    let mut all: Vec<WindowInfo> = Vec::new();
    // SAFETY: the callback matches `WNDENUMPROC` and uses `data` only as
    // the vector passed here, which outlives the synchronous call.
    #[allow(unsafe_code)]
    let _ = unsafe { EnumWindows(Some(each), LPARAM(&raw mut all as isize)) };
    // SAFETY: no arguments.
    #[allow(unsafe_code)]
    let own = unsafe { GetCurrentProcessId() };
    filter_windows(all, own)
}

/// The window the user works in, when it is one the picker would offer:
/// the window in front, or the one it belongs to where the one in front is
/// a palette or has no title. `None` for the desktop, the taskbar and a
/// window of this program.
#[must_use]
pub fn active_window() -> Option<WindowTarget> {
    // SAFETY: neither call has a precondition: the second takes the handle
    // of any window, and gives none for one that is gone.
    #[allow(unsafe_code)]
    let (front, owner, own) = unsafe {
        let front = GetForegroundWindow();
        (
            front,
            GetAncestor(front, GA_ROOTOWNER),
            GetCurrentProcessId(),
        )
    };
    let windows = [front, owner]
        .into_iter()
        .filter(|window| !window.is_invalid())
        .map(window_info);
    filter_windows(windows, own).into_iter().next()
}

/// Reads a string attribute of a device.
fn device_string(device: &IMFActivate, key: &GUID) -> Option<String> {
    let mut value = PWSTR::null();
    let mut length = 0_u32;
    // SAFETY: a live activation object; the outputs are valid to write to,
    // and the string it allocates is freed below.
    #[allow(unsafe_code)]
    unsafe {
        device
            .GetAllocatedString(key, &mut value, &mut length)
            .ok()?;
        let text = value.to_string().ok();
        CoTaskMemFree(Some(value.0.cast()));
        text
    }
}

/// The video capture devices.
///
/// # Errors
///
/// [`SourceError::Platform`] when Media Foundation cannot list them.
pub fn cameras() -> Result<Vec<CameraTarget>, SourceError> {
    ensure_media_foundation()?;
    let mut attributes = None;
    // SAFETY: `attributes` is valid to write the new store to.
    #[allow(unsafe_code)]
    unsafe { MFCreateAttributes(&mut attributes, 1) }
        .map_err(|error| platform_error("MFCreateAttributes", &error))?;
    let attributes = attributes.ok_or(SourceError::Unavailable("no attribute store"))?;
    // SAFETY: valid key and value.
    #[allow(unsafe_code)]
    unsafe {
        attributes.SetGUID(
            &MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE,
            &MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE_VIDCAP_GUID,
        )
    }
    .map_err(|error| platform_error("IMFAttributes::SetGUID", &error))?;
    let mut devices: *mut Option<IMFActivate> = core::ptr::null_mut();
    let mut count = 0_u32;
    // SAFETY: the outputs are valid to write to; the array the call
    // allocates is read and freed below.
    #[allow(unsafe_code)]
    unsafe { MFEnumDeviceSources(&attributes, &mut devices, &mut count) }
        .map_err(|error| platform_error("MFEnumDeviceSources", &error))?;
    let mut list = Vec::new();
    if devices.is_null() {
        return Ok(list);
    }
    for index in 0..count as usize {
        // SAFETY: `devices` holds `count` entries; each is taken out once,
        // which moves its reference here to be released on drop.
        #[allow(unsafe_code)]
        let device = unsafe { (*devices.add(index)).take() };
        let Some(device) = device else { continue };
        if list.len() >= MAX_SHARE_TARGETS {
            continue;
        }
        let id = device_string(
            &device,
            &MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE_VIDCAP_SYMBOLIC_LINK,
        );
        let name = device_string(&device, &MF_DEVSOURCE_ATTRIBUTE_FRIENDLY_NAME);
        if let Some(id) = id {
            list.push(CameraTarget {
                name: name.unwrap_or_else(|| id.clone()),
                id,
            });
        }
    }
    // SAFETY: the array was allocated by the call above; every entry was
    // taken out.
    #[allow(unsafe_code)]
    unsafe {
        CoTaskMemFree(Some(devices.cast()));
    }
    Ok(list)
}

/// The modes the camera `id` ([`CameraTarget::id`], its symbolic link)
/// offers, in the order of the device: at most
/// [`MAX_CAMERA_MODES`](crate::limits::MAX_CAMERA_MODES).
///
/// The device source of the camera is made, the media types of its first
/// stream are read, and the source is shut down again, which releases the
/// camera: no stream is started and no sample is read. A camera another
/// program holds exclusively answers with an error. The call waits for the
/// driver, so it belongs off any thread that must not wait.
///
/// Written and compiled, never run: it needs a camera.
///
/// # Errors
///
/// [`SourceError::Platform`] when the device cannot be made or does not
/// list its media types.
pub fn camera_modes(id: &str) -> Result<Vec<CameraMode>, SourceError> {
    let OpenedCamera { source, modes, .. } = open_camera(id)?;
    shut_down(&source);
    Ok(modes)
}

/// The video capture devices with the modes of each ([`cameras`], then
/// [`camera_modes`] one camera at a time). A camera whose modes cannot be
/// read is listed without any.
///
/// Written and compiled, never run: it needs a camera.
///
/// # Errors
///
/// [`SourceError::Platform`] when Media Foundation cannot list the devices.
pub fn camera_devices() -> Result<Vec<CameraDevice>, SourceError> {
    let devices = cameras()?
        .into_iter()
        .map(|target| {
            let modes = match camera_modes(&target.id) {
                Ok(modes) => modes,
                Err(error) => {
                    tracing::debug!(
                        camera = %target.name,
                        %error,
                        "the modes of a camera could not be read"
                    );
                    Vec::new()
                }
            };
            CameraDevice {
                modes,
                ..CameraDevice::from(target)
            }
        })
        .collect();
    Ok(devices)
}
