//! CUDA objects of the Direct3D 12 interop path: a stream, and Direct3D 12
//! textures imported into CUDA.
//!
//! Each type owns one or more driver handles and releases them when
//! dropped, with its context made current for the purpose. Nothing here is
//! public: the decoder of `nvdec::d3d12` is built from these.

use core::ffi::c_void;
use core::ptr;
use std::os::windows::io::{AsHandle, AsRawHandle, BorrowedHandle, FromRawHandle, OwnedHandle};

use windows::Win32::Graphics::Direct3D12::{
    D3D12_HEAP_FLAG_SHARED, D3D12_HEAP_PROPERTIES, D3D12_HEAP_TYPE_DEFAULT, D3D12_RESOURCE_DESC,
    D3D12_RESOURCE_DIMENSION_TEXTURE2D, D3D12_RESOURCE_FLAG_ALLOW_SIMULTANEOUS_ACCESS,
    D3D12_RESOURCE_STATE_COMMON, ID3D12Device, ID3D12Resource,
};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT, DXGI_SAMPLE_DESC};
use windows::core::PCWSTR;

use super::Context;
use crate::error::{Error, Result};
use crate::library::fn_table;
use crate::sys::cuda as sys;

/// `GENERIC_ALL`: the access a shared handle is opened with.
const GENERIC_ALL: u32 = 0x1000_0000;

fn_table! {
    /// The entry points of the interop path. A driver that lacks one of
    /// them has no such path; decoding to system memory still works.
    pub(crate) struct InteropFns {
        stream_create: unsafe extern "system" fn(*mut sys::CUstream, u32) -> sys::CUresult = c"cuStreamCreate",
        stream_destroy: unsafe extern "system" fn(sys::CUstream) -> sys::CUresult = c"cuStreamDestroy_v2",
        stream_synchronize: unsafe extern "system" fn(sys::CUstream) -> sys::CUresult = c"cuStreamSynchronize",
        memcpy_2d_async: unsafe extern "system" fn(*const sys::CUDA_MEMCPY2D, sys::CUstream) -> sys::CUresult = c"cuMemcpy2DAsync_v2",
        import_external_memory: unsafe extern "system" fn(*mut sys::CUexternalMemory, *const sys::CUDA_EXTERNAL_MEMORY_HANDLE_DESC) -> sys::CUresult = c"cuImportExternalMemory",
        destroy_external_memory: unsafe extern "system" fn(sys::CUexternalMemory) -> sys::CUresult = c"cuDestroyExternalMemory",
        external_memory_get_mapped_mipmapped_array: unsafe extern "system" fn(*mut sys::CUmipmappedArray, sys::CUexternalMemory, *const sys::CUDA_EXTERNAL_MEMORY_MIPMAPPED_ARRAY_DESC) -> sys::CUresult = c"cuExternalMemoryGetMappedMipmappedArray",
        mipmapped_array_get_level: unsafe extern "system" fn(*mut sys::CUarray, sys::CUmipmappedArray, u32) -> sys::CUresult = c"cuMipmappedArrayGetLevel",
        mipmapped_array_destroy: unsafe extern "system" fn(sys::CUmipmappedArray) -> sys::CUresult = c"cuMipmappedArrayDestroy",
    }
}

impl Context {
    /// The interop entry points, or why the driver has none.
    pub(crate) fn interop(&self) -> Result<&InteropFns> {
        self.lib()
            .interop
            .as_ref()
            .map_err(|reason| Error::NotAvailable(reason.clone()))
    }
}

pub(crate) fn direct3d(call: &'static str) -> impl FnOnce(windows::core::Error) -> Error {
    move |error| Error::Direct3D {
        call,
        hresult: error.code().0 as u32,
    }
}

/// A CUDA stream: the queue the copies into the textures are ordered on.
pub(crate) struct Stream {
    context: Context,
    raw: sys::CUstream,
}

// SAFETY: a stream handle may be used from any thread that has its context
// current, and the methods here make it current.
unsafe impl Send for Stream {}

impl Stream {
    pub(crate) fn new(context: &Context) -> Result<Self> {
        let fns = context.interop()?;
        let _bound = context.bind()?;
        let mut raw: sys::CUstream = ptr::null_mut();
        // SAFETY: `raw` is a valid out-pointer and the context is current.
        let code = unsafe { (fns.stream_create)(&mut raw, sys::CU_STREAM_DEFAULT) };
        context.lib().check("cuStreamCreate", code)?;
        Ok(Self {
            context: context.clone(),
            raw,
        })
    }

    /// Waits until everything queued on the stream has run.
    pub(crate) fn synchronize(&self) -> Result<()> {
        let fns = self.context.interop()?;
        let _bound = self.context.bind()?;
        // SAFETY: the stream is live and its context current.
        let code = unsafe { (fns.stream_synchronize)(self.raw) };
        self.context.lib().check("cuStreamSynchronize", code)
    }

    /// Queues a copy of `rows` rows of `row_bytes` bytes from device memory
    /// into a texture.
    ///
    /// # Safety
    ///
    /// `source` must be the address of device memory of this stream's
    /// context that holds `rows` rows of `pitch` bytes, and `destination` a
    /// texture of the same context at least that large. Both must stay
    /// alive until the copy has run ([`synchronize`](Self::synchronize)).
    pub(crate) unsafe fn copy_to_texture(
        &self,
        source: sys::CUdeviceptr,
        pitch: usize,
        destination: &ImportedTexture,
        row_bytes: usize,
        rows: usize,
    ) -> Result<()> {
        let fns = self.context.interop()?;
        let _bound = self.context.bind()?;
        let copy = sys::CUDA_MEMCPY2D {
            srcMemoryType: sys::CU_MEMORYTYPE_DEVICE,
            srcDevice: source,
            srcPitch: pitch,
            dstMemoryType: sys::CU_MEMORYTYPE_ARRAY,
            dstArray: destination.array,
            WidthInBytes: row_bytes,
            Height: rows,
            ..Default::default()
        };
        // SAFETY: source and destination are valid by the caller's
        // contract, and the context is current.
        let code = unsafe { (fns.memcpy_2d_async)(&copy, self.raw) };
        self.context.lib().check("cuMemcpy2DAsync", code)
    }
}

impl Drop for Stream {
    fn drop(&mut self) {
        let (Ok(fns), Ok(_bound)) = (self.context.interop(), self.context.bind()) else {
            return;
        };
        // SAFETY: the stream is live and its context current. Waiting first
        // lets queued work finish before the objects it uses are released.
        unsafe {
            (fns.stream_synchronize)(self.raw);
            (fns.stream_destroy)(self.raw);
        }
    }
}

/// A Direct3D 12 texture that CUDA writes: the handle it is shared by, its
/// memory imported into CUDA, and the CUDA array that maps it.
///
/// Nothing of Direct3D is kept, neither the resource nor the device it was
/// made on: the handle and the import keep the memory. A process has one
/// Direct3D 12 device per adapter, and a renderer that lost it gets a new
/// one only once every object of the old one is gone.
pub(crate) struct ImportedTexture {
    context: Context,
    handle: OwnedHandle,
    memory: sys::CUexternalMemory,
    mipmap: sys::CUmipmappedArray,
    array: sys::CUarray,
}

// SAFETY: the handles may be used from any thread with their context
// current.
unsafe impl Send for ImportedTexture {}
// SAFETY: as above; shared access only reads the handles.
unsafe impl Sync for ImportedTexture {}

impl ImportedTexture {
    /// Creates a shared 2D texture of 8-bit channels on `device` and maps
    /// it into `context`.
    pub(crate) fn new(
        context: &Context,
        device: &ID3D12Device,
        width: u32,
        height: u32,
        format: DXGI_FORMAT,
        channels: u32,
    ) -> Result<Self> {
        let fns = context.interop()?;
        let heap = D3D12_HEAP_PROPERTIES {
            Type: D3D12_HEAP_TYPE_DEFAULT,
            CreationNodeMask: 1,
            VisibleNodeMask: 1,
            ..Default::default()
        };
        let description = D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
            Width: u64::from(width),
            Height: height,
            DepthOrArraySize: 1,
            MipLevels: 1,
            Format: format,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Flags: D3D12_RESOURCE_FLAG_ALLOW_SIMULTANEOUS_ACCESS,
            ..Default::default()
        };
        // SAFETY: one valid description is passed.
        let allocation = unsafe { device.GetResourceAllocationInfo(0, &[description]) };
        let mut resource: Option<ID3D12Resource> = None;
        // SAFETY: the heap properties and the description are valid for the
        // call, and `resource` receives the new object.
        unsafe {
            device.CreateCommittedResource(
                &heap,
                D3D12_HEAP_FLAG_SHARED,
                &description,
                D3D12_RESOURCE_STATE_COMMON,
                None,
                &mut resource,
            )
        }
        .map_err(direct3d("ID3D12Device::CreateCommittedResource"))?;
        let resource = resource.ok_or(Error::Direct3D {
            call: "ID3D12Device::CreateCommittedResource",
            hresult: 0x8000_4005,
        })?;
        // SAFETY: `resource` is a live object of `device` that was created
        // shareable; no security attributes and no name are passed.
        let handle =
            unsafe { device.CreateSharedHandle(&resource, None, GENERIC_ALL, PCWSTR::null()) }
                .map_err(direct3d("ID3D12Device::CreateSharedHandle"))?;
        // SAFETY: the handle was just made and is owned by nothing else.
        let handle = unsafe { OwnedHandle::from_raw_handle(handle.0) };

        let mut memory_description = sys::CUDA_EXTERNAL_MEMORY_HANDLE_DESC {
            type_: sys::CU_EXTERNAL_MEMORY_HANDLE_TYPE_D3D12_RESOURCE,
            size: allocation.SizeInBytes,
            flags: sys::CUDA_EXTERNAL_MEMORY_DEDICATED,
            ..Default::default()
        };
        memory_description.handle.win32 = sys::CUDA_WIN32_HANDLE {
            handle: handle.as_raw_handle().cast::<c_void>(),
            name: ptr::null(),
        };
        let array_description = sys::CUDA_EXTERNAL_MEMORY_MIPMAPPED_ARRAY_DESC {
            arrayDesc: sys::CUDA_ARRAY3D_DESCRIPTOR {
                Width: width as usize,
                Height: height as usize,
                Depth: 0,
                Format: sys::CU_AD_FORMAT_UNSIGNED_INT8,
                NumChannels: channels,
                Flags: 0,
            },
            numLevels: 1,
            ..Default::default()
        };

        let _bound = context.bind()?;
        let mut memory: sys::CUexternalMemory = ptr::null_mut();
        // SAFETY: the description names a live shared handle of a committed
        // resource and its allocation size; the context is current.
        let code = unsafe { (fns.import_external_memory)(&mut memory, &memory_description) };
        context.lib().check("cuImportExternalMemory", code)?;
        // From here on the value owns what was created so far, and drops
        // it on an early return.
        let mut texture = Self {
            context: context.clone(),
            handle,
            memory,
            mipmap: ptr::null_mut(),
            array: ptr::null_mut(),
        };
        // SAFETY: `memory` is the import made above, the description
        // matches the texture, and the context is current.
        let code = unsafe {
            (fns.external_memory_get_mapped_mipmapped_array)(
                &mut texture.mipmap,
                texture.memory,
                &array_description,
            )
        };
        context
            .lib()
            .check("cuExternalMemoryGetMappedMipmappedArray", code)?;
        // SAFETY: the mipmapped array has one level; the context is current.
        let code =
            unsafe { (fns.mipmapped_array_get_level)(&mut texture.array, texture.mipmap, 0) };
        context.lib().check("cuMipmappedArrayGetLevel", code)?;
        Ok(texture)
    }

    /// The NT handle the texture is shared by.
    pub(crate) fn handle(&self) -> BorrowedHandle<'_> {
        self.handle.as_handle()
    }
}

impl Drop for ImportedTexture {
    fn drop(&mut self) {
        let (Ok(fns), Ok(_bound)) = (self.context.interop(), self.context.bind()) else {
            return;
        };
        // SAFETY: the handles are live (or null and skipped), their context
        // is current, and each is released once: the mapping before the
        // memory it maps. The level array belongs to the mapping.
        unsafe {
            if !self.mipmap.is_null() {
                (fns.mipmapped_array_destroy)(self.mipmap);
            }
            (fns.destroy_external_memory)(self.memory);
        }
    }
}
