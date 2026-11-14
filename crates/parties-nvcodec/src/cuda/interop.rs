//! CUDA objects of the Direct3D 12 interop path: a stream, decode surfaces,
//! Direct3D 12 textures and a fence imported into CUDA, and the conversion
//! kernel.
//!
//! Each type owns one or more driver handles and releases them when
//! dropped, with its context made current for the purpose. Nothing here is
//! public: the decoder of `nvdec::d3d12` is built from these.

use core::ffi::{CStr, c_void};
use core::ptr;

use windows::Win32::Foundation::{CloseHandle, HANDLE};
use windows::Win32::Graphics::Direct3D12::{
    D3D12_FENCE_FLAG_SHARED, D3D12_HEAP_FLAG_SHARED, D3D12_HEAP_PROPERTIES,
    D3D12_HEAP_TYPE_DEFAULT, D3D12_RESOURCE_DESC, D3D12_RESOURCE_DIMENSION_TEXTURE2D,
    D3D12_RESOURCE_FLAG_ALLOW_SIMULTANEOUS_ACCESS, D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
    D3D12_RESOURCE_STATE_COMMON, ID3D12Device, ID3D12DeviceChild, ID3D12Fence, ID3D12Resource,
};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT, DXGI_SAMPLE_DESC};
use windows::core::{Interface, PCWSTR};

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
        array_3d_create: unsafe extern "system" fn(*mut sys::CUarray, *const sys::CUDA_ARRAY3D_DESCRIPTOR) -> sys::CUresult = c"cuArray3DCreate_v2",
        array_get_plane: unsafe extern "system" fn(*mut sys::CUarray, sys::CUarray, u32) -> sys::CUresult = c"cuArrayGetPlane",
        array_destroy: unsafe extern "system" fn(sys::CUarray) -> sys::CUresult = c"cuArrayDestroy",
        surf_object_create: unsafe extern "system" fn(*mut sys::CUsurfObject, *const sys::CUDA_RESOURCE_DESC) -> sys::CUresult = c"cuSurfObjectCreate",
        surf_object_destroy: unsafe extern "system" fn(sys::CUsurfObject) -> sys::CUresult = c"cuSurfObjectDestroy",
        import_external_semaphore: unsafe extern "system" fn(*mut sys::CUexternalSemaphore, *const sys::CUDA_EXTERNAL_SEMAPHORE_HANDLE_DESC) -> sys::CUresult = c"cuImportExternalSemaphore",
        destroy_external_semaphore: unsafe extern "system" fn(sys::CUexternalSemaphore) -> sys::CUresult = c"cuDestroyExternalSemaphore",
        signal_external_semaphores_async: unsafe extern "system" fn(*const sys::CUexternalSemaphore, *const sys::CUDA_EXTERNAL_SEMAPHORE_SIGNAL_PARAMS, u32, sys::CUstream) -> sys::CUresult = c"cuSignalExternalSemaphoresAsync",
        module_load_data: unsafe extern "system" fn(*mut sys::CUmodule, *const c_void) -> sys::CUresult = c"cuModuleLoadData",
        module_unload: unsafe extern "system" fn(sys::CUmodule) -> sys::CUresult = c"cuModuleUnload",
        module_get_function: unsafe extern "system" fn(*mut sys::CUfunction, sys::CUmodule, *const core::ffi::c_char) -> sys::CUresult = c"cuModuleGetFunction",
        launch_kernel: unsafe extern "system" fn(sys::CUfunction, u32, u32, u32, u32, u32, u32, u32, sys::CUstream, *mut *mut c_void, *mut *mut c_void) -> sys::CUresult = c"cuLaunchKernel",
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

fn direct3d(call: &'static str) -> impl FnOnce(windows::core::Error) -> Error {
    move |error| Error::Direct3D {
        call,
        hresult: error.code().0 as u32,
    }
}

/// A shared NT handle that is closed when dropped.
struct SharedHandle(HANDLE);

impl SharedHandle {
    fn of(device: &ID3D12Device, object: &ID3D12DeviceChild) -> Result<Self> {
        // SAFETY: `object` is a live object of `device` that was created
        // shareable; no security attributes and no name are passed.
        let handle =
            unsafe { device.CreateSharedHandle(object, None, GENERIC_ALL, PCWSTR::null()) }
                .map_err(direct3d("ID3D12Device::CreateSharedHandle"))?;
        Ok(Self(handle))
    }
}

impl Drop for SharedHandle {
    fn drop(&mut self) {
        // SAFETY: the handle came from `CreateSharedHandle` and is closed
        // once. CUDA keeps its own reference to the object it imported.
        let _ = unsafe { CloseHandle(self.0) };
    }
}

/// A CUDA stream: the queue decodes, copies and fence signals are ordered
/// on.
pub(crate) struct Stream {
    context: Context,
    raw: sys::CUstream,
}

// SAFETY: a stream handle may be used from any thread that has its context
// current, and the methods here make it current.
unsafe impl Send for Stream {}
// SAFETY: as above; the driver serialises what is queued on a stream.
unsafe impl Sync for Stream {}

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

    pub(crate) fn raw(&self) -> sys::CUstream {
        self.raw
    }

    /// Waits until everything queued on the stream has run.
    pub(crate) fn synchronize(&self) -> Result<()> {
        let fns = self.context.interop()?;
        let _bound = self.context.bind()?;
        // SAFETY: the stream is live and its context current.
        let code = unsafe { (fns.stream_synchronize)(self.raw) };
        self.context.lib().check("cuStreamSynchronize", code)
    }

    /// Queues a copy of `rows` rows of `row_bytes` bytes from one array to
    /// another.
    ///
    /// # Safety
    ///
    /// Both arrays must be live arrays of this stream's context, at least
    /// that large, and must stay alive until the copy has run.
    pub(crate) unsafe fn copy_array(
        &self,
        source: sys::CUarray,
        destination: sys::CUarray,
        row_bytes: usize,
        rows: usize,
    ) -> Result<()> {
        let fns = self.context.interop()?;
        let _bound = self.context.bind()?;
        let copy = sys::CUDA_MEMCPY2D {
            srcMemoryType: sys::CU_MEMORYTYPE_ARRAY,
            srcArray: source,
            dstMemoryType: sys::CU_MEMORYTYPE_ARRAY,
            dstArray: destination,
            WidthInBytes: row_bytes,
            Height: rows,
            ..Default::default()
        };
        // SAFETY: the arrays are valid by the caller's contract, and the
        // context is current.
        let code = unsafe { (fns.memcpy_2d_async)(&copy, self.raw) };
        self.context.lib().check("cuMemcpy2DAsync", code)
    }

    /// Queues the signalling of `fence` with `value`: the fence reaches the
    /// value once everything queued before has run.
    pub(crate) fn signal(&self, fence: &ImportedFence, value: u64) -> Result<()> {
        let fns = self.context.interop()?;
        let _bound = self.context.bind()?;
        let mut params = sys::CUDA_EXTERNAL_SEMAPHORE_SIGNAL_PARAMS::default();
        params.params.fence.value = value;
        // SAFETY: one semaphore and one parameter block are passed, both
        // live; the semaphore belongs to this stream's context, which is
        // current.
        let code =
            unsafe { (fns.signal_external_semaphores_async)(&fence.raw, &params, 1, self.raw) };
        self.context
            .lib()
            .check("cuSignalExternalSemaphoresAsync", code)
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

/// A Direct3D 12 fence that CUDA signals.
pub(crate) struct ImportedFence {
    context: Context,
    raw: sys::CUexternalSemaphore,
    fence: ID3D12Fence,
}

// SAFETY: the semaphore handle may be used from any thread with its context
// current, and the fence is a free-threaded COM object.
unsafe impl Send for ImportedFence {}
// SAFETY: as above.
unsafe impl Sync for ImportedFence {}

impl ImportedFence {
    /// Creates a shared fence on `device`, starting at zero, and imports
    /// it.
    pub(crate) fn new(context: &Context, device: &ID3D12Device) -> Result<Self> {
        let fns = context.interop()?;
        // SAFETY: plain creation of a device object.
        let fence: ID3D12Fence = unsafe { device.CreateFence(0, D3D12_FENCE_FLAG_SHARED) }
            .map_err(direct3d("ID3D12Device::CreateFence"))?;
        let handle = SharedHandle::of(device, &fence.cast().map_err(direct3d("QueryInterface"))?)?;

        let mut description = sys::CUDA_EXTERNAL_SEMAPHORE_HANDLE_DESC {
            type_: sys::CU_EXTERNAL_SEMAPHORE_HANDLE_TYPE_D3D12_FENCE,
            ..Default::default()
        };
        description.handle.win32 = sys::CUDA_WIN32_HANDLE {
            handle: handle.0.0,
            name: ptr::null(),
        };
        let _bound = context.bind()?;
        let mut raw: sys::CUexternalSemaphore = ptr::null_mut();
        // SAFETY: the description names a live shared handle of a fence;
        // `raw` is a valid out-pointer; the context is current.
        let code = unsafe { (fns.import_external_semaphore)(&mut raw, &description) };
        context.lib().check("cuImportExternalSemaphore", code)?;
        Ok(Self {
            context: context.clone(),
            raw,
            fence,
        })
    }

    pub(crate) fn fence(&self) -> &ID3D12Fence {
        &self.fence
    }
}

impl Drop for ImportedFence {
    fn drop(&mut self) {
        let (Ok(fns), Ok(_bound)) = (self.context.interop(), self.context.bind()) else {
            return;
        };
        // SAFETY: the semaphore is live, its context current, and it is
        // destroyed once.
        unsafe { (fns.destroy_external_semaphore)(self.raw) };
    }
}

/// A Direct3D 12 texture that CUDA writes: the texture, its memory imported
/// into CUDA, and the CUDA array that maps it.
pub(crate) struct ImportedTexture {
    context: Context,
    resource: ID3D12Resource,
    memory: sys::CUexternalMemory,
    mipmap: sys::CUmipmappedArray,
    array: sys::CUarray,
}

// SAFETY: the handles may be used from any thread with their context
// current, and the texture is a free-threaded COM object.
unsafe impl Send for ImportedTexture {}
// SAFETY: as above; shared access only reads the handles.
unsafe impl Sync for ImportedTexture {}

impl ImportedTexture {
    /// Creates a shared 2D texture of 8-bit channels on `device` and maps
    /// it into `context`.
    ///
    /// `unordered_access` is needed when a CUDA kernel writes the texture
    /// through a surface object; plain copies do without.
    pub(crate) fn new(
        context: &Context,
        device: &ID3D12Device,
        width: u32,
        height: u32,
        format: DXGI_FORMAT,
        channels: u32,
        unordered_access: bool,
    ) -> Result<Self> {
        let fns = context.interop()?;
        let heap = D3D12_HEAP_PROPERTIES {
            Type: D3D12_HEAP_TYPE_DEFAULT,
            CreationNodeMask: 1,
            VisibleNodeMask: 1,
            ..Default::default()
        };
        let mut flags = D3D12_RESOURCE_FLAG_ALLOW_SIMULTANEOUS_ACCESS;
        if unordered_access {
            flags |= D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS;
        }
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
            Flags: flags,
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
        let handle = SharedHandle::of(
            device,
            &resource.cast().map_err(direct3d("QueryInterface"))?,
        )?;

        let mut memory_description = sys::CUDA_EXTERNAL_MEMORY_HANDLE_DESC {
            type_: sys::CU_EXTERNAL_MEMORY_HANDLE_TYPE_D3D12_RESOURCE,
            size: allocation.SizeInBytes,
            flags: sys::CUDA_EXTERNAL_MEMORY_DEDICATED,
            ..Default::default()
        };
        memory_description.handle.win32 = sys::CUDA_WIN32_HANDLE {
            handle: handle.0.0,
            name: ptr::null(),
        };
        let array_description = sys::CUDA_EXTERNAL_MEMORY_MIPMAPPED_ARRAY_DESC {
            arrayDesc: sys::CUDA_ARRAY3D_DESCRIPTOR {
                Width: width as usize,
                Height: height as usize,
                Depth: 0,
                Format: sys::CU_AD_FORMAT_UNSIGNED_INT8,
                NumChannels: channels,
                Flags: sys::CUDA_ARRAY3D_SURFACE_LDST,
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
            resource,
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

    pub(crate) fn resource(&self) -> &ID3D12Resource {
        &self.resource
    }

    /// The CUDA array that is the texture.
    pub(crate) fn array(&self) -> sys::CUarray {
        self.array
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

/// A CUDA array the decoder writes NV12 pictures into (opaque output), with
/// its two planes.
pub(crate) struct VideoArray {
    context: Context,
    raw: sys::CUarray,
    luma: sys::CUarray,
    chroma: sys::CUarray,
}

// SAFETY: the handles may be used from any thread with their context
// current.
unsafe impl Send for VideoArray {}

impl VideoArray {
    pub(crate) fn new(context: &Context, width: u32, height: u32) -> Result<Self> {
        let fns = context.interop()?;
        let description = sys::CUDA_ARRAY3D_DESCRIPTOR {
            Width: width as usize,
            Height: height as usize,
            Depth: 0,
            Format: sys::CU_AD_FORMAT_NV12,
            NumChannels: 3,
            Flags: sys::CUDA_ARRAY3D_SURFACE_LDST | sys::CUDA_ARRAY3D_VIDEO_ENCODE_DECODE,
        };
        let _bound = context.bind()?;
        let mut raw: sys::CUarray = ptr::null_mut();
        // SAFETY: the description is valid and the context current.
        let code = unsafe { (fns.array_3d_create)(&mut raw, &description) };
        context.lib().check("cuArray3DCreate", code)?;
        let mut array = Self {
            context: context.clone(),
            raw,
            luma: ptr::null_mut(),
            chroma: ptr::null_mut(),
        };
        // SAFETY: `raw` is the array made above, which has two planes.
        let code = unsafe { (fns.array_get_plane)(&mut array.luma, array.raw, 0) };
        context.lib().check("cuArrayGetPlane", code)?;
        // SAFETY: as above.
        let code = unsafe { (fns.array_get_plane)(&mut array.chroma, array.raw, 1) };
        context.lib().check("cuArrayGetPlane", code)?;
        Ok(array)
    }

    pub(crate) fn raw(&self) -> sys::CUarray {
        self.raw
    }

    pub(crate) fn luma(&self) -> sys::CUarray {
        self.luma
    }

    pub(crate) fn chroma(&self) -> sys::CUarray {
        self.chroma
    }
}

impl Drop for VideoArray {
    fn drop(&mut self) {
        let (Ok(fns), Ok(_bound)) = (self.context.interop(), self.context.bind()) else {
            return;
        };
        // SAFETY: the array is live, its context current, and it is
        // destroyed once; the plane handles belong to it.
        unsafe { (fns.array_destroy)(self.raw) };
    }
}

/// A surface object: the handle a kernel writes an array through.
pub(crate) struct SurfaceObject {
    context: Context,
    raw: sys::CUsurfObject,
}

// SAFETY: the handle may be used from any thread with its context current.
unsafe impl Send for SurfaceObject {}
// SAFETY: as above; shared access only reads the handle.
unsafe impl Sync for SurfaceObject {}

impl SurfaceObject {
    /// A surface object over the array of `texture`, which must outlive it.
    pub(crate) fn new(context: &Context, texture: &ImportedTexture) -> Result<Self> {
        let fns = context.interop()?;
        let mut description = sys::CUDA_RESOURCE_DESC {
            resType: sys::CU_RESOURCE_TYPE_ARRAY,
            ..Default::default()
        };
        description.res.array = sys::CUDA_RESOURCE_DESC_ARRAY {
            hArray: texture.array(),
        };
        let _bound = context.bind()?;
        let mut raw: sys::CUsurfObject = 0;
        // SAFETY: the description names a live array; the context is
        // current.
        let code = unsafe { (fns.surf_object_create)(&mut raw, &description) };
        context.lib().check("cuSurfObjectCreate", code)?;
        Ok(Self {
            context: context.clone(),
            raw,
        })
    }

    pub(crate) fn raw(&self) -> sys::CUsurfObject {
        self.raw
    }
}

impl Drop for SurfaceObject {
    fn drop(&mut self) {
        let (Ok(fns), Ok(_bound)) = (self.context.interop(), self.context.bind()) else {
            return;
        };
        // SAFETY: the surface object is live, its context current, and it
        // is destroyed once.
        unsafe { (fns.surf_object_destroy)(self.raw) };
    }
}

/// A compiled kernel: a module loaded from PTX and one function of it.
pub(crate) struct Kernel {
    context: Context,
    module: sys::CUmodule,
    function: sys::CUfunction,
}

// SAFETY: the handles may be used from any thread with their context
// current.
unsafe impl Send for Kernel {}
// SAFETY: as above; shared access only reads the handles.
unsafe impl Sync for Kernel {}

impl Kernel {
    /// Loads `ptx` and looks `name` up in it.
    pub(crate) fn load(context: &Context, ptx: &CStr, name: &CStr) -> Result<Self> {
        let fns = context.interop()?;
        let _bound = context.bind()?;
        let mut module: sys::CUmodule = ptr::null_mut();
        // SAFETY: `ptx` is NUL-terminated PTX text; the context is current.
        let code = unsafe { (fns.module_load_data)(&mut module, ptx.as_ptr().cast()) };
        context.lib().check("cuModuleLoadData", code)?;
        let mut kernel = Self {
            context: context.clone(),
            module,
            function: ptr::null_mut(),
        };
        // SAFETY: the module is the one loaded above and `name` is
        // NUL-terminated.
        let code = unsafe {
            (fns.module_get_function)(&mut kernel.function, kernel.module, name.as_ptr())
        };
        context.lib().check("cuModuleGetFunction", code)?;
        Ok(kernel)
    }

    /// Queues the kernel on `stream` over a grid of 16 x 16 blocks that
    /// covers `width` x `height`.
    ///
    /// # Safety
    ///
    /// `arguments` must point to one value per parameter of the kernel, of
    /// the parameter's type, and everything those values name must be valid
    /// until the launch has run.
    pub(crate) unsafe fn launch(
        &self,
        stream: &Stream,
        width: u32,
        height: u32,
        arguments: &mut [*mut c_void],
    ) -> Result<()> {
        /// Threads per block, along each axis.
        const BLOCK: u32 = 16;
        let fns = self.context.interop()?;
        let _bound = self.context.bind()?;
        // SAFETY: the function belongs to a live module of the current
        // context; the arguments are valid by the caller's contract.
        let code = unsafe {
            (fns.launch_kernel)(
                self.function,
                width.div_ceil(BLOCK),
                height.div_ceil(BLOCK),
                1,
                BLOCK,
                BLOCK,
                1,
                0,
                stream.raw(),
                arguments.as_mut_ptr(),
                ptr::null_mut(),
            )
        };
        self.context.lib().check("cuLaunchKernel", code)
    }
}

impl Drop for Kernel {
    fn drop(&mut self) {
        let (Ok(fns), Ok(_bound)) = (self.context.interop(), self.context.bind()) else {
            return;
        };
        // SAFETY: the module is live, its context current, and it is
        // unloaded once.
        unsafe { (fns.module_unload)(self.module) };
    }
}
