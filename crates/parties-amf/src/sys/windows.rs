//! Windows: the runtime library is `amfrt64.dll` (`amfrt32.dll` in a 32-bit
//! process), which the AMD display driver installs in the system directory.

use core::ffi::c_void;

use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::System::LibraryLoader::{
    GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW,
};
use windows::core::{PCSTR, PCWSTR};

use super::EntryPoints;
use crate::error::Unavailable;
use crate::ffi;

/// `AMF_DLL_NAMEA`.
#[cfg(target_pointer_width = "64")]
pub(crate) const LIBRARY_NAME: &str = "amfrt64.dll";
/// `AMF_DLL_NAMEA`.
#[cfg(not(target_pointer_width = "64"))]
pub(crate) const LIBRARY_NAME: &str = "amfrt32.dll";

/// The Win32 error code inside an error of the `windows` crate.
fn win32_code(error: &windows::core::Error) -> u32 {
    // An HRESULT made from a Win32 error keeps the code in its low 16 bits.
    (error.code().0 as u32) & 0xffff
}

/// Loads the runtime library and finds its two entry points.
///
/// The library is looked for in the system directory only, where the driver
/// installs it: a file of the same name next to the executable or in the
/// working directory is never loaded. It is not unloaded again: the runtime
/// keeps process-wide state and worker threads.
pub(crate) fn load() -> Result<EntryPoints, Unavailable> {
    let name: Vec<u16> = LIBRARY_NAME.encode_utf16().chain([0]).collect();
    // SAFETY: `name` is a terminated wide string that lives across the call.
    // Loading runs the initialization code of the driver's library, which is
    // the purpose of the call.
    let module =
        unsafe { LoadLibraryExW(PCWSTR(name.as_ptr()), None, LOAD_LIBRARY_SEARCH_SYSTEM32) }
            .map_err(|error| Unavailable::LibraryNotFound {
                library: LIBRARY_NAME,
                code: win32_code(&error),
            })?;

    let find = |name: &'static core::ffi::CStr, text: &'static str| {
        // SAFETY: `module` is a loaded module and `name` a terminated string.
        unsafe { GetProcAddress(module, PCSTR(name.as_ptr().cast())) }.ok_or_else(|| {
            Unavailable::MissingEntryPoint {
                name: text,
                code: win32_code(&windows::core::Error::from_thread()),
            }
        })
    };
    let init = find(ffi::AMF_INIT_FUNCTION_NAME, "AMFInit")?;
    let query_version = find(ffi::AMF_QUERY_VERSION_FUNCTION_NAME, "AMFQueryVersion")?;

    // SAFETY: the two exports have the signatures `Factory.h` declares for
    // them (`AMFInit_Fn`, `AMFQueryVersion_Fn`); a function pointer is
    // transmuted to a function pointer of the real type.
    Ok(unsafe {
        EntryPoints {
            init: core::mem::transmute::<unsafe extern "system" fn() -> isize, ffi::AMFInitFn>(
                init,
            ),
            query_version: core::mem::transmute::<
                unsafe extern "system" fn() -> isize,
                ffi::AMFQueryVersionFn,
            >(query_version),
        }
    })
}

/// `amf_variant_free`: frees a string the runtime allocated for a variant.
///
/// # Safety
///
/// `memory` is null or was allocated with `CoTaskMemAlloc` (which is what
/// `amf_variant_alloc` is on Windows) and is not used afterwards.
pub(crate) unsafe fn variant_free(memory: *mut c_void) {
    // SAFETY: guaranteed by the caller.
    unsafe { CoTaskMemFree(Some(memory.cast_const())) };
}
