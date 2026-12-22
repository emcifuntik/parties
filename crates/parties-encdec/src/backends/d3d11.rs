//! What travels in the [`NativeHandle`]s of the Windows encoders, the one
//! Direct3D 11 operation that the software encoder needs (reading a texture
//! back to system memory), and the few the hardware backends need (making a
//! decoder's device, making a BGRA texture, copying into it, telling
//! textures, devices and adapters apart, asking whether a device was
//! removed).
//!
//! # The contract of the handles
//!
//! | Where | The payload |
//! |---|---|
//! | [`EncoderConfig::device`](crate::config::EncoderConfig::device) | An [`ID3D11Device`] |
//! | [`D3d11Texture::texture`](crate::frame::D3d11Texture::texture) | An [`ID3D11Texture2D`] |
//!
//! Both are the interface types of the `windows` crate, version 0.62, as
//! this crate depends on it; a handle made with another version of the
//! `windows` crate holds a different type and is not recognised (the
//! encoder then reports [`EncodeError::UnsupportedSurface`]).
//!
//! # Copies
//!
//! [`Readback`] copies a texture to a staging texture on the GPU and maps
//! it: one copy to system memory, which is what the C++ OpenH264 encoder
//! does (`CopyResource` into a staging texture, then `Map`). No other
//! backend of this crate reads a texture back.
//!
//! The vendor encoders read their first textures in place and copy any
//! further one, on the GPU, into a texture of their own
//! ([`create_bgra_texture`], [`copy_texture`]): see the copies tables of
//! `backends::nvidia` and `backends::amf`.

use windows::Win32::Foundation::{HMODULE, LUID};
use windows::Win32::Graphics::Direct3D::{
    D3D_DRIVER_TYPE_UNKNOWN, D3D_FEATURE_LEVEL_10_0, D3D_FEATURE_LEVEL_10_1,
    D3D_FEATURE_LEVEL_11_0, D3D_FEATURE_LEVEL_11_1,
};
pub use windows::Win32::Graphics::Direct3D11::ID3D11DeviceContext;
use windows::Win32::Graphics::Direct3D11::{
    D3D11_CPU_ACCESS_READ, D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_CREATE_DEVICE_VIDEO_SUPPORT,
    D3D11_MAP_READ, D3D11_MAPPED_SUBRESOURCE, D3D11_SDK_VERSION, D3D11_TEXTURE2D_DESC,
    D3D11_USAGE_DEFAULT, D3D11_USAGE_STAGING, D3D11CreateDevice,
};
pub use windows::Win32::Graphics::Direct3D11::{ID3D11Device, ID3D11Texture2D};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC};
use windows::Win32::Graphics::Dxgi::{
    CreateDXGIFactory1, IDXGIAdapter1, IDXGIDevice, IDXGIFactory4,
};

use crate::frame::NativeHandle;

/// The device of a configuration's handle, if it holds one.
#[must_use]
pub fn device_of(handle: Option<&NativeHandle>) -> Option<ID3D11Device> {
    handle?.downcast_ref::<ID3D11Device>().cloned()
}

/// The texture of a frame's handle, if it holds one.
#[must_use]
pub fn texture_of(handle: &NativeHandle) -> Option<ID3D11Texture2D> {
    handle.downcast_ref::<ID3D11Texture2D>().cloned()
}

/// Makes a decoder's device on `adapter`, with video and BGRA support and
/// the feature levels of the C++, 11.1 down to 10.0.
///
/// # Errors
///
/// The `HRESULT` of the failed call.
pub fn video_device(adapter: &IDXGIAdapter1) -> windows::core::Result<ID3D11Device> {
    let levels = [
        D3D_FEATURE_LEVEL_11_1,
        D3D_FEATURE_LEVEL_11_0,
        D3D_FEATURE_LEVEL_10_1,
        D3D_FEATURE_LEVEL_10_0,
    ];
    let mut device = None;
    // SAFETY: a live adapter, a valid list of feature levels and a valid out
    // pointer; with an adapter the driver type must be UNKNOWN.
    #[allow(unsafe_code)]
    unsafe {
        D3D11CreateDevice(
            adapter,
            D3D_DRIVER_TYPE_UNKNOWN,
            HMODULE::default(),
            D3D11_CREATE_DEVICE_VIDEO_SUPPORT | D3D11_CREATE_DEVICE_BGRA_SUPPORT,
            Some(&levels),
            D3D11_SDK_VERSION,
            Some(&raw mut device),
            None,
            None,
        )
    }?;
    device.ok_or_else(windows::core::Error::empty)
}

/// [`video_device`] on the adapter with this `LUID` (the high part above
/// the low).
///
/// # Errors
///
/// The `HRESULT` of the failed call; an unknown adapter is one.
pub fn video_device_on(adapter: u64) -> windows::core::Result<ID3D11Device> {
    let luid = LUID {
        LowPart: adapter as u32,
        HighPart: ((adapter >> 32) as u32).cast_signed(),
    };
    // SAFETY: no precondition on the factory; it is live for the lookup.
    #[allow(unsafe_code)]
    let adapter: IDXGIAdapter1 =
        unsafe { CreateDXGIFactory1::<IDXGIFactory4>()?.EnumAdapterByLuid(luid) }?;
    video_device(&adapter)
}

/// The `LUID` of the adapter `device` is on, as one number: the high part
/// above the low.
///
/// # Errors
///
/// The `HRESULT` of the failed call.
pub fn adapter_of(device: &ID3D11Device) -> windows::core::Result<u64> {
    use windows::core::Interface as _;
    // SAFETY: plain getters on a live device and its adapter.
    #[allow(unsafe_code)]
    let luid = unsafe { device.cast::<IDXGIDevice>()?.GetAdapter()?.GetDesc()? }.AdapterLuid;
    Ok(luid_value(luid.LowPart, luid.HighPart))
}

/// A `LUID` as one number.
#[must_use]
pub const fn luid_value(low: u32, high: i32) -> u64 {
    crate::config::DrawingCard::new((low, high), true).adapter
}

/// Makes a BGRA texture of `width` by `height` on `device` that the GPU
/// copies into and an encoder reads: `D3D11_USAGE_DEFAULT`, no bind flags,
/// the given misc flags (`D3D11_RESOURCE_MISC_SHARED` for AMF, as its C++
/// staging texture has, none for NVENC). The copy target of the vendor
/// encoders for a texture they have not registered.
///
/// # Errors
///
/// The `HRESULT` of the failed call.
pub fn create_bgra_texture(
    device: &ID3D11Device,
    width: u32,
    height: u32,
    misc_flags: u32,
) -> windows::core::Result<ID3D11Texture2D> {
    let desc = D3D11_TEXTURE2D_DESC {
        Width: width,
        Height: height,
        MipLevels: 1,
        ArraySize: 1,
        Format: DXGI_FORMAT_B8G8R8A8_UNORM,
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        Usage: D3D11_USAGE_DEFAULT,
        BindFlags: 0,
        CPUAccessFlags: 0,
        MiscFlags: misc_flags,
    };
    let mut texture = None;
    // SAFETY: `desc` is a complete description and `texture` is valid to
    // write the new texture to; no initial data is passed.
    #[allow(unsafe_code)]
    unsafe {
        device.CreateTexture2D(&desc, None, Some(&mut texture))?;
    }
    texture.ok_or_else(windows::core::Error::empty)
}

/// Whether `texture` was made by `device`. A copy or a registration needs
/// the texture on the encoder's own device; one of another device is
/// refused before Direct3D sees it.
#[must_use]
pub fn is_on_device(texture: &ID3D11Texture2D, device: &ID3D11Device) -> bool {
    use windows::core::Interface as _;
    // SAFETY: a live texture; the call returns its device with a reference.
    #[allow(unsafe_code)]
    let owner = unsafe { texture.GetDevice() };
    owner.is_ok_and(|owner| owner.as_raw() == device.as_raw())
}

/// The identity of a texture: the address of its COM object, which the
/// vendor encoders use to recognise a texture they have registered.
#[must_use]
pub fn texture_key(texture: &ID3D11Texture2D) -> usize {
    use windows::core::Interface as _;
    texture.as_raw() as usize
}

/// The `HRESULT` that says why `device` was removed, or `None` while it
/// works (`GetDeviceRemovedReason`, the C++ `check_device_health`).
#[must_use]
pub fn removed_reason(device: &ID3D11Device) -> Option<i32> {
    // SAFETY: a live device; the call only reads its state.
    #[allow(unsafe_code)]
    let reason = unsafe { device.GetDeviceRemovedReason() };
    reason.err().map(|error| error.code().0)
}

/// Whether `device` was removed: [`removed_reason`] is one of the codes of
/// [`is_device_lost`](super::hresult::is_device_lost), or any other
/// failure, which a working device does not report.
#[must_use]
pub fn is_removed(device: &ID3D11Device) -> bool {
    removed_reason(device).is_some()
}

/// Copies `source` into `target` on the immediate context of their device
/// and submits the copy (`CopyResource`, then `Flush`, as the C++ AMF
/// encoder does before it hands the copy to the runtime).
pub fn copy_texture(
    context: &ID3D11DeviceContext,
    target: &ID3D11Texture2D,
    source: &ID3D11Texture2D,
    flush: bool,
) {
    // SAFETY: both textures are live textures of the context's device (the
    // caller checked with `is_on_device`) with the same size and format,
    // which `CopyResource` requires; a mismatch is a no-op, not memory
    // unsafety.
    #[allow(unsafe_code)]
    unsafe {
        context.CopyResource(target, source);
        if flush {
            context.Flush();
        }
    }
}

/// The immediate context of `device`.
///
/// # Errors
///
/// The `HRESULT` of the failed call.
pub fn immediate_context(device: &ID3D11Device) -> windows::core::Result<ID3D11DeviceContext> {
    // SAFETY: a live device; the call only returns its immediate context.
    #[allow(unsafe_code)]
    unsafe {
        device.GetImmediateContext()
    }
}

/// A staging texture of one size, and the device context to copy into it
/// with: the GPU-to-CPU readback of `OpenH264Encoder`.
pub struct Readback {
    context: ID3D11DeviceContext,
    staging: ID3D11Texture2D,
    width: u32,
    height: u32,
}

impl Readback {
    /// Makes the BGRA staging texture of `width` by `height` on `device`
    /// (`OpenH264Encoder::init`).
    ///
    /// # Errors
    ///
    /// The `HRESULT` of the failed call.
    pub fn new(device: &ID3D11Device, width: u32, height: u32) -> windows::core::Result<Self> {
        let desc = D3D11_TEXTURE2D_DESC {
            Width: width,
            Height: height,
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Usage: D3D11_USAGE_STAGING,
            BindFlags: 0,
            CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
            MiscFlags: 0,
        };
        let mut staging = None;
        // SAFETY: `desc` is a complete description and `staging` is valid
        // to write the new texture to; no initial data is passed.
        #[allow(unsafe_code)]
        unsafe {
            device.CreateTexture2D(&desc, None, Some(&mut staging))?;
        }
        let staging = staging.ok_or_else(windows::core::Error::empty)?;
        // SAFETY: `device` is a live device; the call only returns its
        // immediate context.
        #[allow(unsafe_code)]
        let context = unsafe { device.GetImmediateContext()? };
        Ok(Self {
            context,
            staging,
            width,
            height,
        })
    }

    /// The size of the staging texture.
    #[must_use]
    pub const fn size(&self) -> (u32, u32) {
        (self.width, self.height)
    }

    /// Copies `texture` (which must have the size and format of the
    /// staging texture) and hands the mapped rows to `read`, as a slice of
    /// `row_pitch * height` bytes and the row pitch.
    ///
    /// # Errors
    ///
    /// The `HRESULT` of a failed `Map`; a lost device shows up here.
    pub fn read<T>(
        &mut self,
        texture: &ID3D11Texture2D,
        read: impl FnOnce(&[u8], usize) -> T,
    ) -> windows::core::Result<T> {
        let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
        // SAFETY: both resources are live textures of the same device. The
        // caller checked the size and format of `texture` against the
        // staging texture, which is what `CopyResource` requires; a
        // mismatch would be a no-op, not memory unsafety. `mapped` is valid
        // to write to.
        #[allow(unsafe_code)]
        unsafe {
            self.context.CopyResource(&self.staging, texture);
            self.context
                .Map(&self.staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped))?;
        }
        let pitch = mapped.RowPitch as usize;
        let len = pitch * self.height as usize;
        // SAFETY: a successful `Map` of a staging texture of `height` rows
        // gives a pointer to at least `RowPitch * height` readable bytes,
        // valid until `Unmap`, which happens after `read` returns and the
        // slice is gone. Nothing writes to the staging texture meanwhile:
        // the context is only used through `&mut self`.
        #[allow(unsafe_code)]
        let bytes = unsafe { core::slice::from_raw_parts(mapped.pData.cast::<u8>(), len) };
        let result = read(bytes, pitch);
        // SAFETY: the subresource was mapped above, and the slice into it
        // is no longer used.
        #[allow(unsafe_code)]
        unsafe {
            self.context.Unmap(&self.staging, 0);
        }
        Ok(result)
    }
}

impl core::fmt::Debug for Readback {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("Readback")
            .field("width", &self.width)
            .field("height", &self.height)
            .finish_non_exhaustive()
    }
}
