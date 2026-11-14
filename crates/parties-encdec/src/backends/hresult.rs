//! How the Windows backends read an `HRESULT`: which codes mean the device
//! is gone. Plain integers, so that the classification is tested on every
//! platform.
//!
//! The C++ backends test for these codes at each call site (after a `Map`,
//! a `ProcessInput`, a `GetDeviceRemovedReason`); here they are one list.

/// `DXGI_ERROR_DEVICE_REMOVED`: the GPU was physically removed, the driver
/// was updated, or the device was removed for another reason.
pub const DXGI_ERROR_DEVICE_REMOVED: i32 = 0x887A_0005_u32 as i32;

/// `DXGI_ERROR_DEVICE_HUNG`: the device stopped responding to commands.
pub const DXGI_ERROR_DEVICE_HUNG: i32 = 0x887A_0006_u32 as i32;

/// `DXGI_ERROR_DEVICE_RESET`: the device was reset (a timeout detection
/// and recovery of the driver).
pub const DXGI_ERROR_DEVICE_RESET: i32 = 0x887A_0007_u32 as i32;

/// `DXGI_ERROR_DRIVER_INTERNAL_ERROR`: the driver failed in a way that
/// leaves the device unusable.
pub const DXGI_ERROR_DRIVER_INTERNAL_ERROR: i32 = 0x887A_0020_u32 as i32;

/// Whether `code` means the device is lost, so that the encoder or decoder
/// is unusable and must be made anew (on another device, or without
/// hardware).
#[must_use]
pub const fn is_device_lost(code: i32) -> bool {
    matches!(
        code,
        DXGI_ERROR_DEVICE_REMOVED
            | DXGI_ERROR_DEVICE_HUNG
            | DXGI_ERROR_DEVICE_RESET
            | DXGI_ERROR_DRIVER_INTERNAL_ERROR
    )
}
