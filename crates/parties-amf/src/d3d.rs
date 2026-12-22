//! Direct3D 11 and Direct3D 12 on Windows: giving a context its device, and
//! moving textures in and out of surfaces without a copy.
//!
//! The Direct3D objects are the interface types of the `windows` crate, so no
//! raw COM pointer crosses the boundary of this crate.

use core::ffi::c_void;
use core::marker::PhantomData;
use core::sync::atomic::Ordering;

use windows::Win32::Graphics::Direct3D11::{ID3D11Device, ID3D11Texture2D};
use windows::Win32::Graphics::Direct3D12::{ID3D12Device, ID3D12Resource};
use windows::core::{GUID, Interface as _};

use crate::context::Context;
use crate::data::Surface;
use crate::error::{Error, check};
use crate::ffi;
use crate::interface::Owned;
use crate::types::{DxVersion, MemoryType};

/// `AMFTextureArrayIndexGUID`: where AMF writes which slice of a texture
/// array a surface is.
const TEXTURE_ARRAY_INDEX: GUID = GUID::from_u128(0x28115527_e7c3_4b66_99d3_4f2ae6b47faf);

/// Clones a COM interface out of a pointer AMF returned without adding a
/// reference.
///
/// # Safety
///
/// `raw` is null or a live COM object that implements `T`.
unsafe fn clone_borrowed<T: windows::core::Interface>(raw: *mut c_void) -> Option<T> {
    // SAFETY: the caller guarantees null or a live COM object, and every COM
    // object is an `IUnknown`.
    let unknown = unsafe { windows::core::IUnknown::from_raw_borrowed(&raw) }?;
    // `QueryInterface` rather than a pointer cast: an object of another type
    // than the caller expects yields `None`, and the reference the returned
    // value owns is added by the object itself.
    unknown.cast::<T>().ok()
}

impl Context {
    /// Initializes the context for Direct3D 11 (`InitDX11`).
    ///
    /// With a device, AMF works on that device, and textures of that device
    /// can be wrapped with [`Context::surface_from_dx11_texture`]. With
    /// `None`, AMF creates a device of its own on the default AMD adapter;
    /// [`Context::dx11_device`] returns it.
    ///
    /// # Errors
    ///
    /// [`Error::Call`] with what the runtime returned: for example
    /// `AMF_ALREADY_INITIALIZED`, or a failure when the device is not on an
    /// AMD adapter.
    pub fn init_dx11(
        &self,
        device: Option<&ID3D11Device>,
        version: DxVersion,
    ) -> Result<(), Error> {
        let raw_device = device.map_or(core::ptr::null_mut(), |device| device.as_raw());
        // SAFETY: the context is live; the device is null or a live
        // `ID3D11Device`, of which the context takes its own reference.
        let raw = unsafe {
            (self.shared.vtbl().init_dx11)(
                self.shared.object.as_ptr(),
                raw_device,
                version.to_ffi(),
            )
        };
        check("AMFContext::InitDX11", raw)?;
        self.shared.initialized.store(true, Ordering::Release);
        Ok(())
    }

    /// The Direct3D 11 device of the context, if it has one.
    #[must_use]
    pub fn dx11_device(&self) -> Option<ID3D11Device> {
        // SAFETY: the context is live. `GetDX11Device` returns null or the
        // device of the context without adding a reference.
        unsafe {
            let raw =
                (self.shared.vtbl().get_dx11_device)(self.shared.object.as_ptr(), ffi::AMF_DX11_0);
            clone_borrowed(raw)
        }
    }

    /// Locks the Direct3D 11 device of the context for exclusive use
    /// (`LockDX11`), until the guard is dropped. AMF takes the same lock
    /// around its own use of the immediate context.
    ///
    /// # Errors
    ///
    /// [`Error::Call`] with what the runtime returned.
    pub fn lock_dx11(&self) -> Result<Dx11Lock<'_>, Error> {
        // SAFETY: the context is live.
        check("AMFContext::LockDX11", unsafe {
            (self.shared.vtbl().lock_dx11)(self.shared.object.as_ptr())
        })?;
        Ok(Dx11Lock {
            context: self,
            _not_send: PhantomData,
        })
    }

    /// Wraps a Direct3D 11 texture in a surface, without a copy
    /// (`CreateSurfaceFromDX11Native`): the path from a captured or rendered
    /// picture to an encoder.
    ///
    /// The texture must belong to the device of the context. The surface
    /// holds a reference to it.
    ///
    /// # Errors
    ///
    /// [`Error::Call`] with what the runtime returned.
    pub fn surface_from_dx11_texture(&self, texture: &ID3D11Texture2D) -> Result<Surface, Error> {
        let mut surface: *mut ffi::AMFSurface = core::ptr::null_mut();
        // SAFETY: the context is live; the texture is a live
        // `ID3D11Texture2D`, of which the surface takes its own reference; no
        // observer is passed; the output pointer is valid.
        let raw = unsafe {
            (self.shared.vtbl().create_surface_from_dx11_native)(
                self.shared.object.as_ptr(),
                texture.as_raw(),
                &mut surface,
                core::ptr::null_mut(),
            )
        };
        check("AMFContext::CreateSurfaceFromDX11Native", raw)?;
        // SAFETY: on success the context returns a surface with one reference
        // for the caller.
        let surface = unsafe { Owned::from_raw(surface) }.ok_or(Error::NullObject {
            call: "AMFContext::CreateSurfaceFromDX11Native",
        })?;
        Ok(Surface::from_owned(surface, self.anchor()))
    }

    /// The Direct3D 12 part of the context (`AMFContext2`).
    fn context2(&self) -> Result<Owned<ffi::AMFContext2>, Error> {
        self.shared
            .object
            .query::<ffi::AMFContext2>()
            .map_err(|result| Error::call("AMFContext::QueryInterface(AMFContext2)", result))
    }

    /// Initializes the context for Direct3D 12 (`AMFContext2::InitDX12`).
    ///
    /// With `None`, AMF creates a device of its own on the default AMD
    /// adapter.
    ///
    /// # Errors
    ///
    /// [`Error::Call`]: `AMF_NO_INTERFACE` from a runtime without Direct3D 12
    /// support, otherwise what `InitDX12` returned.
    pub fn init_dx12(&self, device: Option<&ID3D12Device>) -> Result<(), Error> {
        let context2 = self.context2()?;
        let raw_device = device.map_or(core::ptr::null_mut(), |device| device.as_raw());
        // SAFETY: `context2` is the live context seen as `AMFContext2`; the
        // device is null or a live `ID3D12Device`, of which the context takes
        // its own reference.
        let raw = unsafe {
            ((*(*context2.as_ptr()).vtbl).init_dx12)(context2.as_ptr(), raw_device, ffi::AMF_DX12)
        };
        check("AMFContext2::InitDX12", raw)?;
        self.shared.initialized.store(true, Ordering::Release);
        Ok(())
    }

    /// The Direct3D 12 device of the context, if it has one.
    #[must_use]
    pub fn dx12_device(&self) -> Option<ID3D12Device> {
        let context2 = self.context2().ok()?;
        // SAFETY: `context2` is live. `GetDX12Device` returns null or the
        // device of the context without adding a reference.
        unsafe {
            let raw =
                ((*(*context2.as_ptr()).vtbl).get_dx12_device)(context2.as_ptr(), ffi::AMF_DX12);
            clone_borrowed(raw)
        }
    }

    /// Wraps a Direct3D 12 texture in a surface, without a copy
    /// (`AMFContext2::CreateSurfaceFromDX12Native`).
    ///
    /// The resource must belong to the device of the context. AMF tracks the
    /// state of a Direct3D 12 resource through private data on it
    /// (`core/D3D12AMF.h`); a resource AMF did not allocate is taken to be in
    /// the common state.
    ///
    /// # Errors
    ///
    /// [`Error::Call`] with what the runtime returned.
    pub fn surface_from_dx12_resource(&self, resource: &ID3D12Resource) -> Result<Surface, Error> {
        let context2 = self.context2()?;
        let mut surface: *mut ffi::AMFSurface = core::ptr::null_mut();
        // SAFETY: `context2` is live; the resource is a live
        // `ID3D12Resource`, of which the surface takes its own reference; no
        // observer is passed; the output pointer is valid.
        let raw = unsafe {
            ((*(*context2.as_ptr()).vtbl).create_surface_from_dx12_native)(
                context2.as_ptr(),
                resource.as_raw(),
                &mut surface,
                core::ptr::null_mut(),
            )
        };
        check("AMFContext2::CreateSurfaceFromDX12Native", raw)?;
        // SAFETY: on success the context returns a surface with one reference
        // for the caller.
        let surface = unsafe { Owned::from_raw(surface) }.ok_or(Error::NullObject {
            call: "AMFContext2::CreateSurfaceFromDX12Native",
        })?;
        Ok(Surface::from_owned(surface, self.anchor()))
    }
}

/// Exclusive use of the Direct3D 11 device of a context, from
/// [`Context::lock_dx11`] until drop.
#[derive(Debug)]
pub struct Dx11Lock<'c> {
    context: &'c Context,
    /// The lock belongs to the thread that took it.
    _not_send: PhantomData<*const ()>,
}

impl Drop for Dx11Lock<'_> {
    fn drop(&mut self) {
        // SAFETY: the context is live and this thread holds the lock, taken
        // once in `lock_dx11` and given back once here.
        unsafe { (self.context.shared.vtbl().unlock_dx11)(self.context.shared.object.as_ptr()) };
    }
}

impl Surface {
    /// The Direct3D 11 texture behind the surface, when the surface lives in
    /// Direct3D 11 memory: the path from a decoder to the screen without a
    /// copy.
    ///
    /// The texture is the decoder's own. Keep the surface alive for as long
    /// as the texture is read: once the surface is dropped the decoder may
    /// write the next picture into it.
    ///
    /// A decoder may keep its pictures in one texture array. The second
    /// value is the slice that holds this one, which is also its subresource
    /// index: AMF leaves it in private data on the texture
    /// (`AMFTextureArrayIndexGUID` of `core/D3D11AMF.h`) and sets it anew
    /// for every surface, so both are read together.
    #[must_use]
    pub fn dx11_texture(&self) -> Option<(ID3D11Texture2D, u32)> {
        let native = self.native_object(MemoryType::Dx11)?;
        // SAFETY: the native object of a plane of a Direct3D 11 surface is
        // its `ID3D11Texture2D`, returned without an added reference.
        let texture: ID3D11Texture2D = unsafe { clone_borrowed(native.as_ptr()) }?;
        let mut slice = 0_u32;
        let mut size = size_of::<u32>() as u32;
        // SAFETY: a live texture; `size` is the length of the buffer
        // `slice`, which the call writes at most that much of. Without the
        // data the call fails and the texture holds the one picture.
        let found = unsafe {
            texture.GetPrivateData(
                &TEXTURE_ARRAY_INDEX,
                &raw mut size,
                Some((&raw mut slice).cast()),
            )
        };
        Some((texture, if found.is_ok() { slice } else { 0 }))
    }

    /// The Direct3D 12 resource behind the surface, when the surface lives
    /// in Direct3D 12 memory. See [`Surface::dx11_texture`] for the lifetime.
    #[must_use]
    pub fn dx12_resource(&self) -> Option<ID3D12Resource> {
        let native = self.native_object(MemoryType::Dx12)?;
        // SAFETY: the native object of a plane of a Direct3D 12 surface is
        // its `ID3D12Resource`, returned without an added reference.
        unsafe { clone_borrowed(native.as_ptr()) }
    }
}
