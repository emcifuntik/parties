//! Capture on Windows: Windows Graphics Capture for screens and windows
//! ([`screen`]), Media Foundation for cameras ([`camera`]), the lists
//! of what can be shared ([`enumerate`]), the scaler of captured
//! textures ([`scaler`]), the reader of the user's own preview of
//! them ([`preview`]), and the small pictures of the share picker
//! ([`thumbnail`], taken with GDI).
//!
//! **Written without the screen, a camera or a GPU at hand**: the tests that
//! would run them are `#[ignore]`d (`tests/capture.rs`). The capture of a
//! monitor and the picker's lists ran once in the desktop client
//! (2026-11-15, `docs/architecture/08-client-design.md` section 5.2.1);
//! the capture of a window and the camera never ran.
//!
//! Every `unsafe` block here calls into the operating system and states,
//! in its `SAFETY:` comment, why its arguments are valid.

pub mod camera;
pub mod enumerate;
pub mod preview;
pub mod scaler;
pub mod screen;
pub mod thumbnail;

use parties_encdec::NativeHandle;
use windows::Win32::Foundation::HMODULE;
use windows::Win32::Graphics::Direct3D::D3D_DRIVER_TYPE_HARDWARE;
use windows::Win32::Graphics::Direct3D11::{
    D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_SDK_VERSION, D3D11CreateDevice, ID3D11Device,
};
use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx};

use super::SourceError;

/// A failed call as a [`SourceError`].
pub(crate) fn platform_error(operation: &'static str, error: &windows::core::Error) -> SourceError {
    let code = error.code();
    // DXGI_ERROR_DEVICE_REMOVED, DXGI_ERROR_DEVICE_RESET.
    if code.0 as u32 == 0x887A_0005 || code.0 as u32 == 0x887A_0007 {
        return SourceError::DeviceLost;
    }
    SourceError::Platform {
        operation,
        code: i64::from(code.0),
    }
}

/// Joins this thread to the multithreaded COM apartment, once per thread.
/// A thread already in an apartment keeps it.
pub(crate) fn ensure_com() {
    thread_local! {
        static JOINED: core::cell::Cell<bool> = const { core::cell::Cell::new(false) };
    }
    JOINED.with(|joined| {
        if !joined.get() {
            // SAFETY: no reserved argument is passed; the call only sets the
            // apartment of this thread. Its result is ignored: S_FALSE (already
            // joined) and RPC_E_CHANGED_MODE (a single-threaded apartment)
            // both leave a usable apartment, and the thread never leaves it.
            #[allow(unsafe_code)]
            let _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
            joined.set(true);
        }
    });
}

/// A hardware Direct3D 11 device on the default adapter, with the BGRA
/// support capture needs.
///
/// # Errors
///
/// [`SourceError::Platform`] when no device can be made.
pub fn create_d3d11_device() -> Result<ID3D11Device, SourceError> {
    let mut device = None;
    // SAFETY: no adapter and no software module are passed, which the API
    // allows with a hardware driver type; `device` is valid to write the new
    // device to; the feature level and context outputs are not asked for.
    #[allow(unsafe_code)]
    unsafe {
        D3D11CreateDevice(
            None,
            D3D_DRIVER_TYPE_HARDWARE,
            HMODULE::default(),
            D3D11_CREATE_DEVICE_BGRA_SUPPORT,
            None,
            D3D11_SDK_VERSION,
            Some(&mut device),
            None,
            None,
        )
    }
    .map_err(|error| platform_error("D3D11CreateDevice", &error))?;
    device.ok_or(SourceError::Unavailable("no Direct3D 11 device"))
}

/// A device like the one a capture of a screen or a window makes for
/// itself ([`create_d3d11_device`]), as the encoders take it: what a probe
/// of the encoders is given, so that it is answered as such a share is
/// ([`crate::encoder_probe`]). Nothing is captured with it.
///
/// # Errors
///
/// [`SourceError::Platform`] when no device can be made.
pub fn capture_device_handle() -> Result<NativeHandle, SourceError> {
    create_d3d11_device().map(NativeHandle::new)
}
