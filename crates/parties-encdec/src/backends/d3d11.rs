//! What travels in the [`NativeHandle`]s of the Windows encoders, and the
//! one Direct3D 11 operation that the software encoder needs: reading a
//! texture back to system memory.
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

use windows::Win32::Graphics::Direct3D11::{
    D3D11_CPU_ACCESS_READ, D3D11_MAP_READ, D3D11_MAPPED_SUBRESOURCE, D3D11_TEXTURE2D_DESC,
    D3D11_USAGE_STAGING, ID3D11DeviceContext,
};
pub use windows::Win32::Graphics::Direct3D11::{ID3D11Device, ID3D11Texture2D};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC};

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
