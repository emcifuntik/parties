//! The part of the CUDA driver API the Video Codec SDK needs, written by
//! hand: handle types, the few constants, and the structures of the 2D copy
//! and of the external-memory and external-semaphore interfaces.
//!
//! Nothing here is generated. The names, values and layouts are those of the
//! CUDA driver ABI, taken from `encdec/src/nvidia/cuda_drvapi.h` of this
//! repository (a hand-written subset that the C++ decoder has been running
//! on) and checked against the driver by the hardware tests. The layouts are
//! asserted at the end of the file.

#![allow(
    non_camel_case_types,
    non_snake_case,
    non_upper_case_globals,
    missing_docs
)]

use super::ctypes::{c_int, c_uint, c_ulonglong, c_void};

pub type CUresult = c_int;
pub type CUdevice = c_int;
pub type CUcontext = *mut c_void;
pub type CUstream = *mut c_void;
pub type CUdeviceptr = c_ulonglong;
pub type CUmodule = *mut c_void;
pub type CUfunction = *mut c_void;
pub type CUarray = *mut c_void;
pub type CUmipmappedArray = *mut c_void;
pub type CUsurfObject = c_ulonglong;
pub type CUexternalMemory = *mut c_void;
pub type CUexternalSemaphore = *mut c_void;

pub const CUDA_SUCCESS: CUresult = 0;
pub const CUDA_ERROR_INVALID_VALUE: CUresult = 1;
pub const CUDA_ERROR_OUT_OF_MEMORY: CUresult = 2;
pub const CUDA_ERROR_NOT_INITIALIZED: CUresult = 3;
pub const CUDA_ERROR_DEINITIALIZED: CUresult = 4;
pub const CUDA_ERROR_NO_DEVICE: CUresult = 100;
pub const CUDA_ERROR_INVALID_DEVICE: CUresult = 101;
pub const CUDA_ERROR_INVALID_CONTEXT: CUresult = 201;
pub const CUDA_ERROR_INVALID_HANDLE: CUresult = 400;
pub const CUDA_ERROR_CONTEXT_IS_DESTROYED: CUresult = 709;
pub const CUDA_ERROR_NOT_SUPPORTED: CUresult = 801;
pub const CUDA_ERROR_UNKNOWN: CUresult = 999;

pub const CU_CTX_SCHED_AUTO: c_uint = 0;
pub const CU_CTX_SCHED_SPIN: c_uint = 0x01;
pub const CU_CTX_SCHED_YIELD: c_uint = 0x02;
pub const CU_CTX_SCHED_BLOCKING_SYNC: c_uint = 0x04;
pub const CU_CTX_LMEM_RESIZE_TO_MAX: c_uint = 0x10;
pub const CU_STREAM_DEFAULT: c_uint = 0;

pub type CUlimit = c_int;
pub const CU_LIMIT_STACK_SIZE: CUlimit = 0x00;
pub const CU_LIMIT_PRINTF_FIFO_SIZE: CUlimit = 0x01;
pub const CU_LIMIT_MALLOC_HEAP_SIZE: CUlimit = 0x02;

pub type CUmemorytype = c_int;
pub const CU_MEMORYTYPE_HOST: CUmemorytype = 0x01;
pub const CU_MEMORYTYPE_DEVICE: CUmemorytype = 0x02;
pub const CU_MEMORYTYPE_ARRAY: CUmemorytype = 0x03;
pub const CU_MEMORYTYPE_UNIFIED: CUmemorytype = 0x04;

pub type CUarray_format = c_int;
pub const CU_AD_FORMAT_UNSIGNED_INT8: CUarray_format = 0x01;
pub const CU_AD_FORMAT_P016: CUarray_format = 0xa1;
pub const CU_AD_FORMAT_NV12: CUarray_format = 0xb0;

pub type CUresourcetype = c_int;
pub const CU_RESOURCE_TYPE_ARRAY: CUresourcetype = 0x00;

pub const CUDA_ARRAY3D_SURFACE_LDST: c_uint = 0x02;
pub const CUDA_ARRAY3D_VIDEO_ENCODE_DECODE: c_uint = 0x100;
pub const CUDA_EXTERNAL_MEMORY_DEDICATED: c_uint = 0x01;

pub type CUexternalMemoryHandleType = c_int;
pub const CU_EXTERNAL_MEMORY_HANDLE_TYPE_D3D12_RESOURCE: CUexternalMemoryHandleType = 5;

pub type CUexternalSemaphoreHandleType = c_int;
pub const CU_EXTERNAL_SEMAPHORE_HANDLE_TYPE_D3D12_FENCE: CUexternalSemaphoreHandleType = 4;

#[repr(C)]
#[derive(Clone, Copy)]
pub struct CUDA_MEMCPY2D {
    pub srcXInBytes: usize,
    pub srcY: usize,
    pub srcMemoryType: CUmemorytype,
    pub srcHost: *const c_void,
    pub srcDevice: CUdeviceptr,
    pub srcArray: CUarray,
    pub srcPitch: usize,
    pub dstXInBytes: usize,
    pub dstY: usize,
    pub dstMemoryType: CUmemorytype,
    pub dstHost: *mut c_void,
    pub dstDevice: CUdeviceptr,
    pub dstArray: CUarray,
    pub dstPitch: usize,
    pub WidthInBytes: usize,
    pub Height: usize,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct CUDA_ARRAY3D_DESCRIPTOR {
    pub Width: usize,
    pub Height: usize,
    pub Depth: usize,
    pub Format: CUarray_format,
    pub NumChannels: c_uint,
    pub Flags: c_uint,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct CUDA_WIN32_HANDLE {
    pub handle: *mut c_void,
    pub name: *const c_void,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub union CUDA_EXTERNAL_HANDLE {
    pub fd: c_int,
    pub win32: CUDA_WIN32_HANDLE,
    pub nvSciObject: *const c_void,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct CUDA_EXTERNAL_MEMORY_HANDLE_DESC {
    pub type_: CUexternalMemoryHandleType,
    pub handle: CUDA_EXTERNAL_HANDLE,
    pub size: c_ulonglong,
    pub flags: c_uint,
    pub reserved: [c_uint; 16],
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct CUDA_EXTERNAL_MEMORY_MIPMAPPED_ARRAY_DESC {
    pub offset: c_ulonglong,
    pub arrayDesc: CUDA_ARRAY3D_DESCRIPTOR,
    pub numLevels: c_uint,
    pub reserved: [c_uint; 16],
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct CUDA_EXTERNAL_SEMAPHORE_HANDLE_DESC {
    pub type_: CUexternalSemaphoreHandleType,
    pub handle: CUDA_EXTERNAL_HANDLE,
    pub flags: c_uint,
    pub reserved: [c_uint; 16],
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct CUDA_SEMAPHORE_FENCE {
    pub value: c_ulonglong,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub union CUDA_SEMAPHORE_NVSCISYNC {
    pub fence: *mut c_void,
    pub reserved: c_ulonglong,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct CUDA_SEMAPHORE_SIGNAL_KEYED_MUTEX {
    pub key: c_ulonglong,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct CUDA_EXTERNAL_SEMAPHORE_SIGNAL_PARAMS_INNER {
    pub fence: CUDA_SEMAPHORE_FENCE,
    pub nvSciSync: CUDA_SEMAPHORE_NVSCISYNC,
    pub keyedMutex: CUDA_SEMAPHORE_SIGNAL_KEYED_MUTEX,
    pub reserved: [c_uint; 12],
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct CUDA_EXTERNAL_SEMAPHORE_SIGNAL_PARAMS {
    pub params: CUDA_EXTERNAL_SEMAPHORE_SIGNAL_PARAMS_INNER,
    pub flags: c_uint,
    pub reserved: [c_uint; 16],
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct CUDA_SEMAPHORE_WAIT_KEYED_MUTEX {
    pub key: c_ulonglong,
    pub timeoutMs: c_uint,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct CUDA_EXTERNAL_SEMAPHORE_WAIT_PARAMS_INNER {
    pub fence: CUDA_SEMAPHORE_FENCE,
    pub nvSciSync: CUDA_SEMAPHORE_NVSCISYNC,
    pub keyedMutex: CUDA_SEMAPHORE_WAIT_KEYED_MUTEX,
    pub reserved: [c_uint; 10],
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct CUDA_EXTERNAL_SEMAPHORE_WAIT_PARAMS {
    pub params: CUDA_EXTERNAL_SEMAPHORE_WAIT_PARAMS_INNER,
    pub flags: c_uint,
    pub reserved: [c_uint; 16],
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct CUDA_RESOURCE_DESC_ARRAY {
    pub hArray: CUarray,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct CUDA_RESOURCE_DESC_MIPMAP {
    pub hMipmappedArray: CUmipmappedArray,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct CUDA_RESOURCE_DESC_LINEAR {
    pub devPtr: CUdeviceptr,
    pub format: CUarray_format,
    pub numChannels: c_uint,
    pub sizeInBytes: usize,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct CUDA_RESOURCE_DESC_PITCH2D {
    pub devPtr: CUdeviceptr,
    pub format: CUarray_format,
    pub numChannels: c_uint,
    pub width: usize,
    pub height: usize,
    pub pitchInBytes: usize,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub union CUDA_RESOURCE_DESC_RES {
    pub array: CUDA_RESOURCE_DESC_ARRAY,
    pub mipmap: CUDA_RESOURCE_DESC_MIPMAP,
    pub linear: CUDA_RESOURCE_DESC_LINEAR,
    pub pitch2D: CUDA_RESOURCE_DESC_PITCH2D,
    pub reserved: [c_int; 32],
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct CUDA_RESOURCE_DESC {
    pub resType: CUresourcetype,
    pub res: CUDA_RESOURCE_DESC_RES,
    pub flags: c_uint,
}

/// `Default` as the all-zero value, which is what the C API expects of
/// fields a caller does not set.
macro_rules! zeroed_default {
    ($($name:ident),* $(,)?) => {
        $(
            impl Default for $name {
                fn default() -> Self {
                    // SAFETY: the type is a `repr(C)` aggregate of integers,
                    // raw pointers and unions of those; the all-zero bit
                    // pattern is a valid value of each.
                    unsafe { core::mem::zeroed() }
                }
            }
        )*
    };
}

zeroed_default!(
    CUDA_MEMCPY2D,
    CUDA_ARRAY3D_DESCRIPTOR,
    CUDA_EXTERNAL_MEMORY_HANDLE_DESC,
    CUDA_EXTERNAL_MEMORY_MIPMAPPED_ARRAY_DESC,
    CUDA_EXTERNAL_SEMAPHORE_HANDLE_DESC,
    CUDA_EXTERNAL_SEMAPHORE_SIGNAL_PARAMS,
    CUDA_EXTERNAL_SEMAPHORE_WAIT_PARAMS,
    CUDA_RESOURCE_DESC,
);

// The sizes the C definitions have on a 64-bit target. A field added,
// dropped or mistyped above changes at least one of them.
const _: () = {
    assert!(size_of::<CUDA_MEMCPY2D>() == 128);
    assert!(size_of::<CUDA_ARRAY3D_DESCRIPTOR>() == 40);
    assert!(size_of::<CUDA_EXTERNAL_MEMORY_HANDLE_DESC>() == 104);
    assert!(size_of::<CUDA_EXTERNAL_MEMORY_MIPMAPPED_ARRAY_DESC>() == 120);
    assert!(size_of::<CUDA_EXTERNAL_SEMAPHORE_HANDLE_DESC>() == 96);
    assert!(size_of::<CUDA_EXTERNAL_SEMAPHORE_SIGNAL_PARAMS>() == 144);
    assert!(size_of::<CUDA_EXTERNAL_SEMAPHORE_WAIT_PARAMS>() == 144);
    assert!(size_of::<CUDA_RESOURCE_DESC>() == 144);
};
