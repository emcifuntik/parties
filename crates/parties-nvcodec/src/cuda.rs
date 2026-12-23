//! The CUDA driver, as far as the codec paths need it: devices, contexts,
//! page-locked host memory and the 2D copy.
//!
//! The decoder lives in a CUDA context, and so does an encoder that takes
//! its input from system memory. This module owns those contexts. It is not
//! a general CUDA binding.
//!
//! A [`Context`] is "floating": it is current to no thread until a call of
//! this crate makes it current for its own duration, and it may be used from
//! any thread. It is destroyed when the last clone, and every object created
//! in it, is dropped.

use core::ffi::{CStr, c_char, c_void};
use core::marker::PhantomData;
use core::ptr::{self, NonNull};
use std::sync::Arc;

use crate::error::{CudaError, Error, Result, Unavailable};
use crate::library::{CUDA_LIBRARY, Library, fn_table};
use crate::sys::cuda as sys;

#[cfg(windows)]
pub(crate) mod interop;

fn_table! {
    /// The entry points of the CUDA driver every path needs. They have been
    /// part of the driver since long before the first NVENC API this crate
    /// can talk to, so a driver that lacks one is refused as too old.
    pub(crate) struct CudaFns {
        init: unsafe extern "system" fn(u32) -> sys::CUresult = c"cuInit",
        driver_get_version: unsafe extern "system" fn(*mut i32) -> sys::CUresult = c"cuDriverGetVersion",
        device_get_count: unsafe extern "system" fn(*mut i32) -> sys::CUresult = c"cuDeviceGetCount",
        device_get: unsafe extern "system" fn(*mut sys::CUdevice, i32) -> sys::CUresult = c"cuDeviceGet",
        device_get_name: unsafe extern "system" fn(*mut c_char, i32, sys::CUdevice) -> sys::CUresult = c"cuDeviceGetName",
        device_total_mem: unsafe extern "system" fn(*mut usize, sys::CUdevice) -> sys::CUresult = c"cuDeviceTotalMem_v2",
        ctx_create: unsafe extern "system" fn(*mut sys::CUcontext, u32, sys::CUdevice) -> sys::CUresult = c"cuCtxCreate_v2",
        ctx_destroy: unsafe extern "system" fn(sys::CUcontext) -> sys::CUresult = c"cuCtxDestroy_v2",
        ctx_push_current: unsafe extern "system" fn(sys::CUcontext) -> sys::CUresult = c"cuCtxPushCurrent_v2",
        ctx_pop_current: unsafe extern "system" fn(*mut sys::CUcontext) -> sys::CUresult = c"cuCtxPopCurrent_v2",
        mem_get_info: unsafe extern "system" fn(*mut usize, *mut usize) -> sys::CUresult = c"cuMemGetInfo_v2",
        mem_alloc_host: unsafe extern "system" fn(*mut *mut c_void, usize) -> sys::CUresult = c"cuMemAllocHost_v2",
        mem_free_host: unsafe extern "system" fn(*mut c_void) -> sys::CUresult = c"cuMemFreeHost",
        memcpy_2d: unsafe extern "system" fn(*const sys::CUDA_MEMCPY2D) -> sys::CUresult = c"cuMemcpy2D_v2",
        get_error_name: unsafe extern "system" fn(sys::CUresult, *mut *const c_char) -> sys::CUresult = c"cuGetErrorName",
        ? device_get_luid: unsafe extern "system" fn(*mut c_char, *mut u32, sys::CUdevice) -> sys::CUresult = c"cuDeviceGetLuid",
        ? ctx_set_limit: unsafe extern "system" fn(sys::CUlimit, usize) -> sys::CUresult = c"cuCtxSetLimit",
        ? ctx_get_limit: unsafe extern "system" fn(*mut usize, sys::CUlimit) -> sys::CUresult = c"cuCtxGetLimit",
    }
}

/// How a thread that waits for the GPU in a context waits (the scheduling
/// flags of `cuCtxCreate`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Scheduling {
    /// The driver chooses: it spins when there are fewer contexts than
    /// processors, and yields otherwise.
    #[default]
    Auto,
    /// Spin on the processor.
    Spin,
    /// Yield the thread while waiting.
    Yield,
    /// Block on a synchronisation primitive.
    BlockingSync,
}

/// How a context is made.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct ContextOptions {
    /// How a waiting thread waits.
    pub scheduling: Scheduling,
    /// Keep the local memory a kernel launch grew instead of shrinking it
    /// again (`CU_CTX_LMEM_RESIZE_TO_MAX`).
    pub keep_local_memory: bool,
    /// The stack of each GPU thread, in bytes, set when the context is
    /// made ([`Limit::StackSize`]); `None` keeps the driver's (1 KiB).
    ///
    /// The driver reserves the stack for every thread the device can run
    /// at once, before any kernel runs: 252 MB of the 449 MB a context
    /// costs on an RTX 5090 at the default, nothing at zero. A kernel that
    /// needs more gets it when it is launched (the driver raises the limit
    /// itself), so a context that runs no kernel of its own, such as a
    /// decoder's, loses nothing by zero.
    pub stack_size: Option<usize>,
}

impl ContextOptions {
    /// What a decoder's context is made with: the driver's defaults, but no
    /// stack reserved ([`stack_size`](Self::stack_size)).
    pub const DECODER: Self = Self {
        scheduling: Scheduling::Auto,
        keep_local_memory: false,
        stack_size: Some(0),
    };

    const fn flags(self) -> u32 {
        let scheduling = match self.scheduling {
            Scheduling::Auto => sys::CU_CTX_SCHED_AUTO,
            Scheduling::Spin => sys::CU_CTX_SCHED_SPIN,
            Scheduling::Yield => sys::CU_CTX_SCHED_YIELD,
            Scheduling::BlockingSync => sys::CU_CTX_SCHED_BLOCKING_SYNC,
        };
        if self.keep_local_memory {
            scheduling | sys::CU_CTX_LMEM_RESIZE_TO_MAX
        } else {
            scheduling
        }
    }
}

/// A resource limit of a context (`CUlimit`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Limit {
    /// Bytes of stack per GPU thread. The driver reserves it for every
    /// thread the device can run at once.
    StackSize,
    /// Bytes of the FIFO kernels print into.
    PrintfFifoSize,
    /// Bytes of the heap kernels allocate from.
    MallocHeapSize,
}

impl Limit {
    const fn raw(self) -> sys::CUlimit {
        match self {
            Limit::StackSize => sys::CU_LIMIT_STACK_SIZE,
            Limit::PrintfFifoSize => sys::CU_LIMIT_PRINTF_FIFO_SIZE,
            Limit::MallocHeapSize => sys::CU_LIMIT_MALLOC_HEAP_SIZE,
        }
    }
}

/// How many devices can have a shared context at once
/// ([`Cuda::shared_context`]): more than any machine has GPUs.
pub const MAX_SHARED_CONTEXTS: usize = 16;

/// The shared contexts that exist, one per device at most. Weak: a context
/// is destroyed with its last user, not kept here.
static SHARED_CONTEXTS: std::sync::Mutex<Vec<(sys::CUdevice, std::sync::Weak<ContextInner>)>> =
    std::sync::Mutex::new(Vec::new());

/// The loaded CUDA driver: its entry points and the module they live in.
pub(crate) struct CudaLib {
    pub(crate) fns: CudaFns,
    /// The entry points of the Direct3D 12 interop path, or the reason they
    /// are missing.
    #[cfg(windows)]
    pub(crate) interop: core::result::Result<interop::InteropFns, Unavailable>,
    // Declared last: the tables above point into the module.
    _library: Library,
}

impl CudaLib {
    /// The name the driver gives `code`, copied out of the library so that
    /// it stays valid after the library is unloaded.
    fn error_name(&self, code: sys::CUresult) -> Option<Box<str>> {
        let mut name: *const c_char = ptr::null();
        // SAFETY: `name` is a valid out-pointer; the function only reads its
        // code argument.
        let status = unsafe { (self.fns.get_error_name)(code, &mut name) };
        if status != sys::CUDA_SUCCESS || name.is_null() {
            return None;
        }
        // SAFETY: on success the driver returned a NUL-terminated string
        // with static storage inside the library, which is loaded while
        // `self` exists.
        let name = unsafe { CStr::from_ptr(name.cast()) };
        name.to_str().ok().map(Box::from)
    }

    /// `code` as an error value.
    pub(crate) fn cuda_error(&self, code: sys::CUresult) -> CudaError {
        CudaError::new(code, self.error_name(code))
    }

    /// `code` as the error of `call`.
    pub(crate) fn error(&self, call: &'static str, code: sys::CUresult) -> Error {
        Error::Cuda {
            call,
            error: self.cuda_error(code),
        }
    }

    /// `Ok` for success, the error of `call` otherwise.
    pub(crate) fn check(&self, call: &'static str, code: sys::CUresult) -> Result<()> {
        if code == sys::CUDA_SUCCESS {
            Ok(())
        } else {
            Err(self.error(call, code))
        }
    }
}

/// The CUDA driver, loaded and initialised.
///
/// Cheap to clone. The library stays loaded while a clone, or anything
/// created through one, is alive; keep one around to avoid loading it again
/// for every session.
#[derive(Clone)]
pub struct Cuda {
    lib: Arc<CudaLib>,
}

impl Cuda {
    /// Loads `nvcuda.dll` and initialises the driver.
    ///
    /// # Errors
    ///
    /// [`Error::NotAvailable`] when the driver is not installed, is too old,
    /// or reports no usable GPU.
    pub fn load() -> Result<Self> {
        let library = Library::open(CUDA_LIBRARY)?;
        // SAFETY: the library is the CUDA driver, whose interface `CudaFns`
        // describes.
        let fns = unsafe { CudaFns::load(&library) }?;
        #[cfg(windows)]
        // SAFETY: as above, for the interop table.
        let interop = unsafe { interop::InteropFns::load(&library) };
        let lib = CudaLib {
            fns,
            #[cfg(windows)]
            interop,
            _library: library,
        };
        // SAFETY: `cuInit` takes a flags word that must be zero and may be
        // called any number of times.
        let code = unsafe { (lib.fns.init)(0) };
        if code != sys::CUDA_SUCCESS {
            let error = lib.cuda_error(code);
            let reason = if code == sys::CUDA_ERROR_NO_DEVICE {
                Unavailable::NoDevice(error)
            } else {
                Unavailable::InitFailed {
                    library: CUDA_LIBRARY,
                    reason: error.to_string(),
                }
            };
            return Err(reason.into());
        }
        Ok(Self { lib: Arc::new(lib) })
    }

    /// The CUDA version the driver implements, as `major * 1000 + minor *
    /// 10` (for example 12090 for 12.9).
    pub fn driver_version(&self) -> Result<u32> {
        let mut version = 0i32;
        // SAFETY: `version` is a valid out-pointer.
        let code = unsafe { (self.lib.fns.driver_get_version)(&mut version) };
        self.lib.check("cuDriverGetVersion", code)?;
        Ok(u32::try_from(version).unwrap_or(0))
    }

    /// How many CUDA devices the driver reports.
    pub fn device_count(&self) -> Result<u32> {
        let mut count = 0i32;
        // SAFETY: `count` is a valid out-pointer.
        let code = unsafe { (self.lib.fns.device_get_count)(&mut count) };
        self.lib.check("cuDeviceGetCount", code)?;
        Ok(u32::try_from(count).unwrap_or(0))
    }

    /// The device with the given ordinal, counting from zero.
    pub fn device(&self, ordinal: u32) -> Result<Device> {
        let index = i32::try_from(ordinal).map_err(|_| Error::InvalidArgument("device ordinal"))?;
        let mut handle: sys::CUdevice = 0;
        // SAFETY: `handle` is a valid out-pointer.
        let code = unsafe { (self.lib.fns.device_get)(&mut handle, index) };
        self.lib.check("cuDeviceGet", code)?;
        Ok(Device {
            cuda: self.clone(),
            handle,
            ordinal,
        })
    }

    /// Every device the driver reports.
    pub fn devices(&self) -> Result<Vec<Device>> {
        (0..self.device_count()?)
            .map(|ordinal| self.device(ordinal))
            .collect()
    }

    /// The device that is the graphics adapter with this locally unique
    /// identifier (the eight bytes of a DXGI adapter's `LUID`, low part
    /// first), or `None` if no CUDA device is that adapter.
    ///
    /// A decoder that shares surfaces with a renderer has to live on the
    /// renderer's GPU; this is how the two are matched.
    pub fn device_for_adapter(&self, luid: [u8; 8]) -> Result<Option<Device>> {
        for device in self.devices()? {
            if device.adapter_luid()? == Some(luid) {
                return Ok(Some(device));
            }
        }
        Ok(None)
    }

    /// Creates a context on `device`, with the default options.
    pub fn create_context(&self, device: &Device) -> Result<Context> {
        self.create_context_with(device, ContextOptions::default())
    }

    /// The context of `device` that every caller of this function shares:
    /// the one that exists, or a new one when none does. It is destroyed
    /// with its last user, like any context, so a process that decodes
    /// nothing holds none.
    ///
    /// Several decoders in one context cost one context's memory instead of
    /// one each (`tests/decoder_memory.rs` of `parties-encdec` measures
    /// both). The context is made with `options` when it is made here;
    /// when it already exists, `options` are ignored.
    pub fn shared_context(&self, device: &Device, options: ContextOptions) -> Result<Context> {
        let mut shared = SHARED_CONTEXTS
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        shared.retain(|(_, context)| context.strong_count() > 0);
        if let Some(inner) = shared
            .iter()
            .find(|(handle, _)| *handle == device.handle)
            .and_then(|(_, context)| context.upgrade())
        {
            return Ok(Context { inner });
        }
        let context = self.create_context_with(device, options)?;
        if shared.len() < MAX_SHARED_CONTEXTS {
            shared.push((device.handle, Arc::downgrade(&context.inner)));
        }
        Ok(context)
    }

    /// Creates a context on `device`.
    pub fn create_context_with(&self, device: &Device, options: ContextOptions) -> Result<Context> {
        let mut raw: sys::CUcontext = ptr::null_mut();
        // SAFETY: `raw` is a valid out-pointer and `device.handle` came from
        // `cuDeviceGet` of this driver.
        let code = unsafe { (self.lib.fns.ctx_create)(&mut raw, options.flags(), device.handle) };
        self.lib.check("cuCtxCreate", code)?;
        // From here on the context is owned: an early return destroys it.
        let context = Context {
            inner: Arc::new(ContextInner {
                lib: self.lib.clone(),
                raw,
            }),
        };
        // Creating a context also makes it current to this thread. Undo
        // that, so the context floats and the thread is left as it was.
        let mut popped: sys::CUcontext = ptr::null_mut();
        // SAFETY: `popped` is a valid out-pointer, and the context just
        // created is on top of this thread's stack.
        let code = unsafe { (self.lib.fns.ctx_pop_current)(&mut popped) };
        self.lib.check("cuCtxPopCurrent", code)?;
        if let Some(stack) = options.stack_size {
            // A driver without the call keeps its default: more memory, no
            // failure.
            match context.set_limit(Limit::StackSize, stack) {
                Ok(()) | Err(Error::Unsupported(_)) => {}
                Err(error) => return Err(error),
            }
        }
        Ok(context)
    }

    pub(crate) fn lib(&self) -> &Arc<CudaLib> {
        &self.lib
    }
}

impl core::fmt::Debug for Cuda {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("Cuda").finish_non_exhaustive()
    }
}

/// A GPU the CUDA driver reports.
#[derive(Clone, Debug)]
pub struct Device {
    cuda: Cuda,
    handle: sys::CUdevice,
    ordinal: u32,
}

/// The longest device name that is read, terminator included.
const DEVICE_NAME_CAPACITY: usize = 256;

impl Device {
    /// The ordinal the device was asked for by.
    #[must_use]
    pub fn ordinal(&self) -> u32 {
        self.ordinal
    }

    /// The product name, for example `NVIDIA GeForce RTX 5090`.
    pub fn name(&self) -> Result<String> {
        let mut buffer = [0 as c_char; DEVICE_NAME_CAPACITY];
        // SAFETY: the driver writes at most the given number of bytes,
        // terminator included, into `buffer`.
        let code = unsafe {
            (self.cuda.lib.fns.device_get_name)(
                buffer.as_mut_ptr(),
                DEVICE_NAME_CAPACITY as i32,
                self.handle,
            )
        };
        self.cuda.lib.check("cuDeviceGetName", code)?;
        // The last byte is forced to NUL, so the buffer holds a terminated
        // string whatever the driver wrote.
        buffer[DEVICE_NAME_CAPACITY - 1] = 0;
        // SAFETY: `buffer` is NUL-terminated (see above) and lives until the
        // end of the function.
        let name = unsafe { CStr::from_ptr(buffer.as_ptr().cast()) };
        Ok(name.to_string_lossy().into_owned())
    }

    /// The memory of the device, in bytes.
    pub fn total_memory(&self) -> Result<u64> {
        let mut bytes = 0usize;
        // SAFETY: `bytes` is a valid out-pointer.
        let code = unsafe { (self.cuda.lib.fns.device_total_mem)(&mut bytes, self.handle) };
        self.cuda.lib.check("cuDeviceTotalMem", code)?;
        Ok(bytes as u64)
    }

    /// The locally unique identifier of the graphics adapter this device
    /// is, or `None` when the driver cannot tell (it predates the call, or
    /// the device is not a graphics adapter).
    pub fn adapter_luid(&self) -> Result<Option<[u8; 8]>> {
        let Some(get_luid) = self.cuda.lib.fns.device_get_luid else {
            return Ok(None);
        };
        let mut luid = [0 as c_char; 8];
        let mut node_mask = 0u32;
        // SAFETY: the driver writes eight bytes to `luid` and one word to
        // `node_mask`.
        let code = unsafe { get_luid(luid.as_mut_ptr(), &mut node_mask, self.handle) };
        if code != sys::CUDA_SUCCESS {
            return Ok(None);
        }
        Ok(Some(luid.map(|byte| byte as u8)))
    }
}

struct ContextInner {
    lib: Arc<CudaLib>,
    raw: sys::CUcontext,
}

// SAFETY: a CUDA context may be made current to, and used from, any thread;
// the driver synchronises access to it.
unsafe impl Send for ContextInner {}
// SAFETY: as above. The only shared operation is making it current, which
// the driver allows on several threads at once.
unsafe impl Sync for ContextInner {}

impl Drop for ContextInner {
    fn drop(&mut self) {
        // SAFETY: `raw` came from `cuCtxCreate` and is destroyed once.
        // Everything created in the context holds a clone of the `Context`,
        // so nothing of it is left when the last clone goes.
        unsafe { (self.lib.fns.ctx_destroy)(self.raw) };
    }
}

/// A CUDA context: the GPU state a decoder, or an encoder fed from system
/// memory, lives in.
///
/// Cheap to clone; the context is destroyed with its last clone.
#[derive(Clone)]
pub struct Context {
    inner: Arc<ContextInner>,
}

impl core::fmt::Debug for Context {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("Context").finish_non_exhaustive()
    }
}

/// Free and total memory of a device, in bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MemoryInfo {
    /// Bytes the driver could still allocate.
    pub free: u64,
    /// Bytes the device has.
    pub total: u64,
}

impl Context {
    /// Free and total memory of the device, as the driver sees them. The
    /// figures cover every process using the GPU.
    pub fn memory_info(&self) -> Result<MemoryInfo> {
        let _bound = self.bind()?;
        let (mut free, mut total) = (0usize, 0usize);
        // SAFETY: both are valid out-pointers, and the context is current.
        let code = unsafe { (self.lib().fns.mem_get_info)(&mut free, &mut total) };
        self.lib().check("cuMemGetInfo", code)?;
        Ok(MemoryInfo {
            free: free as u64,
            total: total as u64,
        })
    }

    /// The value of a resource limit.
    ///
    /// # Errors
    ///
    /// [`Error::Unsupported`] when the driver lacks `cuCtxGetLimit`.
    pub fn limit(&self, limit: Limit) -> Result<usize> {
        let get = self
            .lib()
            .fns
            .ctx_get_limit
            .ok_or_else(|| Error::Unsupported("the driver has no cuCtxGetLimit".into()))?;
        let _bound = self.bind()?;
        let mut value = 0usize;
        // SAFETY: `value` is a valid out-pointer, and the context is current.
        let code = unsafe { get(&mut value, limit.raw()) };
        self.lib().check("cuCtxGetLimit", code)?;
        Ok(value)
    }

    /// Sets a resource limit. The driver may round the value, and gives
    /// back memory a lower limit no longer needs.
    ///
    /// # Errors
    ///
    /// [`Error::Unsupported`] when the driver lacks `cuCtxSetLimit`; the
    /// driver's error for a value it refuses.
    pub fn set_limit(&self, limit: Limit, value: usize) -> Result<()> {
        let set = self
            .lib()
            .fns
            .ctx_set_limit
            .ok_or_else(|| Error::Unsupported("the driver has no cuCtxSetLimit".into()))?;
        let _bound = self.bind()?;
        // SAFETY: the context is current; the driver checks the value.
        let code = unsafe { set(limit.raw(), value) };
        self.lib().check("cuCtxSetLimit", code)
    }

    /// Whether two handles name the same context.
    #[must_use]
    pub fn is_same(&self, other: &Context) -> bool {
        Arc::ptr_eq(&self.inner, &other.inner)
    }

    /// Makes the context current to the calling thread until the returned
    /// guard is dropped. Calls nest.
    pub(crate) fn bind(&self) -> Result<Bound<'_>> {
        // SAFETY: `raw` is a live context (it is destroyed only when the
        // last clone of `self` is dropped).
        let code = unsafe { (self.lib().fns.ctx_push_current)(self.inner.raw) };
        self.lib().check("cuCtxPushCurrent", code)?;
        Ok(Bound {
            context: self,
            _thread: PhantomData,
        })
    }

    pub(crate) fn lib(&self) -> &Arc<CudaLib> {
        &self.inner.lib
    }

    pub(crate) fn raw(&self) -> sys::CUcontext {
        self.inner.raw
    }

    /// Allocates page-locked host memory, zeroed.
    pub(crate) fn alloc_pinned(&self, len: usize) -> Result<PinnedBuffer> {
        if len == 0 {
            return Err(Error::InvalidArgument("a pinned buffer cannot be empty"));
        }
        let _bound = self.bind()?;
        let mut raw: *mut c_void = ptr::null_mut();
        // SAFETY: `raw` is a valid out-pointer, and the context is current.
        let code = unsafe { (self.lib().fns.mem_alloc_host)(&mut raw, len) };
        self.lib().check("cuMemAllocHost", code)?;
        let Some(data) = NonNull::new(raw.cast::<u8>()) else {
            return Err(self
                .lib()
                .error("cuMemAllocHost", sys::CUDA_ERROR_OUT_OF_MEMORY));
        };
        // SAFETY: the driver returned `len` writable bytes at `data`.
        // Zeroing them makes every later read of the buffer defined.
        unsafe { ptr::write_bytes(data.as_ptr(), 0, len) };
        Ok(PinnedBuffer {
            context: self.clone(),
            data,
            len,
        })
    }

    /// Copies a rectangle of bytes from device memory to host memory.
    ///
    /// # Safety
    ///
    /// `source` must be the address of device memory of this context that
    /// holds at least `rows` rows of `source_pitch` bytes, of which the
    /// first `row_bytes` are read.
    pub(crate) unsafe fn copy_device_to_host(
        &self,
        source: sys::CUdeviceptr,
        source_pitch: usize,
        destination: &mut [u8],
        row_bytes: usize,
        rows: usize,
    ) -> Result<()> {
        let needed = row_bytes
            .checked_mul(rows)
            .ok_or(Error::InvalidArgument("copy size"))?;
        if destination.len() < needed || source_pitch < row_bytes {
            return Err(Error::InvalidArgument("copy does not fit its buffers"));
        }
        let _bound = self.bind()?;
        let copy = sys::CUDA_MEMCPY2D {
            srcMemoryType: sys::CU_MEMORYTYPE_DEVICE,
            srcDevice: source,
            srcPitch: source_pitch,
            dstMemoryType: sys::CU_MEMORYTYPE_HOST,
            dstHost: destination.as_mut_ptr().cast(),
            dstPitch: row_bytes,
            WidthInBytes: row_bytes,
            Height: rows,
            ..Default::default()
        };
        // SAFETY: the source is valid by the caller's contract; the
        // destination holds `row_bytes * rows` bytes (checked above) and is
        // written with a pitch of `row_bytes`; the context is current.
        let code = unsafe { (self.lib().fns.memcpy_2d)(&copy) };
        self.lib().check("cuMemcpy2D", code)
    }
}

/// The context is current to this thread while the guard lives.
pub(crate) struct Bound<'a> {
    context: &'a Context,
    // Making a context current is a property of the thread: the guard must
    // be dropped where it was made.
    _thread: PhantomData<*mut ()>,
}

impl Drop for Bound<'_> {
    fn drop(&mut self) {
        let mut popped: sys::CUcontext = ptr::null_mut();
        // SAFETY: the guard was made by pushing this context on this
        // thread's stack, guards are dropped in reverse order of creation
        // (they are never stored), so the context is on top.
        unsafe { (self.context.lib().fns.ctx_pop_current)(&mut popped) };
    }
}

/// Page-locked host memory: what the GPU copies a decoded frame into.
pub(crate) struct PinnedBuffer {
    context: Context,
    data: NonNull<u8>,
    len: usize,
}

// SAFETY: the buffer is plain host memory owned by this value; the context
// it frees itself through may be used from any thread.
unsafe impl Send for PinnedBuffer {}

impl PinnedBuffer {
    pub(crate) fn len(&self) -> usize {
        self.len
    }

    pub(crate) fn as_mut_slice(&mut self) -> &mut [u8] {
        // SAFETY: `data` points to `len` initialised bytes owned by `self`,
        // which is borrowed exclusively.
        unsafe { core::slice::from_raw_parts_mut(self.data.as_ptr(), self.len) }
    }
}

impl Drop for PinnedBuffer {
    fn drop(&mut self) {
        // Without the context current the memory cannot be returned; that
        // only happens when the device is gone, and then the driver has
        // already dropped the allocation.
        if let Ok(_bound) = self.context.bind() {
            // SAFETY: `data` came from `cuMemAllocHost` in this context and
            // is freed once.
            unsafe { (self.context.lib().fns.mem_free_host)(self.data.as_ptr().cast()) };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn context_options_become_the_flags_of_cu_ctx_create() {
        assert_eq!(ContextOptions::default().flags(), sys::CU_CTX_SCHED_AUTO);
        let blocking = ContextOptions {
            scheduling: Scheduling::BlockingSync,
            keep_local_memory: true,
            stack_size: None,
        };
        assert_eq!(blocking.flags(), 0x04 | 0x10);
        assert_eq!(
            ContextOptions {
                scheduling: Scheduling::Yield,
                ..ContextOptions::default()
            }
            .flags(),
            0x02
        );
        assert_eq!(
            ContextOptions {
                scheduling: Scheduling::Spin,
                ..ContextOptions::default()
            }
            .flags(),
            0x01
        );
        // A decoder's context reserves no stack, and differs in nothing else.
        assert_eq!(ContextOptions::DECODER.stack_size, Some(0));
        assert_eq!(ContextOptions::DECODER.flags(), sys::CU_CTX_SCHED_AUTO);
    }
}
