//! Run-time loading of the NVIDIA libraries.
//!
//! Nothing of the SDK is linked. A library is opened when a caller asks for
//! it, its entry points are looked up by name, and the module is released
//! when the last object created through it is dropped. A machine without the
//! driver gets [`Unavailable`], with the reason.
//!
//! The libraries are driver components and live in the Windows system
//! directory. They are searched there and nowhere else, so a file of the
//! same name next to the executable or in the working directory is never
//! loaded.

use core::ffi::{CStr, c_void};
use core::ptr::NonNull;

use crate::error::Unavailable;

/// The encoder library.
pub(crate) const NVENC_LIBRARY: &str = "nvEncodeAPI64.dll";
/// The decoder library.
pub(crate) const CUVID_LIBRARY: &str = "nvcuvid.dll";
/// The CUDA driver library.
pub(crate) const CUDA_LIBRARY: &str = "nvcuda.dll";

/// A loaded library. Dropping it unloads the module.
pub(crate) struct Library {
    name: &'static str,
    #[cfg(all(windows, target_arch = "x86_64"))]
    module: windows::Win32::Foundation::HMODULE,
}

// SAFETY: a module handle is a process-wide value; looking up symbols in it
// and releasing it are allowed from any thread.
unsafe impl Send for Library {}
// SAFETY: as above; `GetProcAddress` takes no lock the caller must hold.
unsafe impl Sync for Library {}

impl Library {
    /// Opens `name` from the system directory.
    #[cfg(all(windows, target_arch = "x86_64"))]
    pub(crate) fn open(name: &'static str) -> Result<Self, Unavailable> {
        use windows::Win32::System::LibraryLoader::{LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW};
        use windows::core::PCWSTR;

        let wide: Vec<u16> = name.encode_utf16().chain(core::iter::once(0)).collect();
        // SAFETY: `wide` is a NUL-terminated UTF-16 string that outlives the
        // call. Loading runs the library's initialisation code; these are
        // the driver's own libraries, taken from the system directory only.
        let loaded =
            unsafe { LoadLibraryExW(PCWSTR(wide.as_ptr()), None, LOAD_LIBRARY_SEARCH_SYSTEM32) };
        match loaded {
            Ok(module) => Ok(Self { name, module }),
            Err(error) => Err(Unavailable::LibraryNotFound {
                library: name,
                // A Win32 error wrapped in an HRESULT keeps its code in the
                // low 16 bits.
                os_error: error.code().0 & 0xFFFF,
            }),
        }
    }

    /// Opens `name`: not on this target.
    #[cfg(not(all(windows, target_arch = "x86_64")))]
    pub(crate) fn open(name: &'static str) -> Result<Self, Unavailable> {
        let _ = name;
        Err(Unavailable::UnsupportedPlatform)
    }

    #[cfg(all(windows, target_arch = "x86_64"))]
    fn address(&self, symbol: &CStr) -> Option<NonNull<c_void>> {
        use windows::Win32::System::LibraryLoader::GetProcAddress;
        use windows::core::PCSTR;

        // SAFETY: `module` is a live handle owned by `self`, and `symbol` is
        // a NUL-terminated string that outlives the call.
        let address = unsafe { GetProcAddress(self.module, PCSTR(symbol.as_ptr().cast())) }?;
        NonNull::new(address as *mut c_void)
    }

    #[cfg(not(all(windows, target_arch = "x86_64")))]
    fn address(&self, symbol: &CStr) -> Option<NonNull<c_void>> {
        let _ = symbol;
        None
    }

    /// Looks up an entry point the crate cannot work without.
    ///
    /// # Safety
    ///
    /// `F` must be a function pointer type, and it must be the type the
    /// library gives the entry point `symbol` (signature and calling
    /// convention). The returned pointer must not be called after `self` is
    /// dropped.
    pub(crate) unsafe fn symbol<F: Copy>(&self, symbol: &'static CStr) -> Result<F, Unavailable> {
        // SAFETY: the caller's contract is the contract of `optional_symbol`.
        unsafe { self.optional_symbol(symbol) }.ok_or(Unavailable::SymbolMissing {
            library: self.name,
            symbol: symbol.to_str().unwrap_or("?"),
        })
    }

    /// Looks up an entry point that newer drivers have and older ones lack.
    ///
    /// # Safety
    ///
    /// As for [`Library::symbol`].
    pub(crate) unsafe fn optional_symbol<F: Copy>(&self, symbol: &'static CStr) -> Option<F> {
        const { assert!(size_of::<F>() == size_of::<NonNull<c_void>>()) };
        let address = self.address(symbol)?;
        // SAFETY: `F` is a function pointer type (the caller's contract) of
        // the size of a pointer (asserted above), and `address` is the
        // non-null address of the function it describes.
        Some(unsafe { core::mem::transmute_copy::<NonNull<c_void>, F>(&address) })
    }
}

#[cfg(all(windows, target_arch = "x86_64"))]
impl Drop for Library {
    fn drop(&mut self) {
        use windows::Win32::Foundation::FreeLibrary;

        // SAFETY: `module` came from `LoadLibraryExW` and is released once.
        // Every object that holds a function pointer of this library also
        // holds the table that owns `self`, so none outlives the module.
        // A failure leaves the module loaded, which is harmless.
        let _ = unsafe { FreeLibrary(self.module) };
    }
}

/// Maps `Option<fn>` to `fn`: the generated bindings name every entry point
/// as a nullable function pointer, the tables hold the pointer itself.
pub(crate) trait Nullable {
    /// The function pointer type inside the `Option`.
    type Pointer: Copy;
}

impl<F: Copy> Nullable for Option<F> {
    type Pointer = F;
}

/// The function pointer type of a generated `PFN_*` or `PNVENC*` alias.
pub(crate) type FnOf<P> = <P as Nullable>::Pointer;

/// Declares a table of entry points and its loader.
///
/// Fields marked `?` are optional: a driver that lacks them still loads,
/// and the field is `None`.
macro_rules! fn_table {
    (
        $(#[$meta:meta])*
        $vis:vis struct $name:ident {
            $( $field:ident : $ty:ty = $symbol:literal, )*
            $( ? $ofield:ident : $oty:ty = $osymbol:literal, )*
        }
    ) => {
        $(#[$meta])*
        $vis struct $name {
            $( pub(crate) $field: $ty, )*
            $( pub(crate) $ofield: Option<$oty>, )*
        }

        impl $name {
            /// Looks every entry point up in `library`.
            ///
            /// # Safety
            ///
            /// `library` must be the library whose interface this table
            /// describes.
            #[cfg_attr(not(all(windows, target_arch = "x86_64")), allow(dead_code))]
            pub(crate) unsafe fn load(
                library: &$crate::library::Library,
            ) -> Result<Self, $crate::error::Unavailable> {
                Ok(Self {
                    // SAFETY: each field's type is the type the SDK header
                    // declares for the entry point of that name, and the
                    // table is stored next to the library it came from.
                    $( $field: unsafe { library.symbol::<$ty>($symbol) }?, )*
                    // SAFETY: as above.
                    $( $ofield: unsafe { library.optional_symbol::<$oty>($osymbol) }, )*
                })
            }
        }
    };
}

pub(crate) use fn_table;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_library_that_does_not_exist_is_reported_with_its_reason() {
        match Library::open("parties-nvcodec-no-such-library.dll") {
            Ok(_) => panic!("a library that does not exist was loaded"),
            #[cfg(all(windows, target_arch = "x86_64"))]
            Err(Unavailable::LibraryNotFound { library, os_error }) => {
                assert_eq!(library, "parties-nvcodec-no-such-library.dll");
                // ERROR_MOD_NOT_FOUND.
                assert_eq!(os_error, 126);
            }
            #[cfg(not(all(windows, target_arch = "x86_64")))]
            Err(Unavailable::UnsupportedPlatform) => {}
            Err(other) => panic!("unexpected reason: {other}"),
        }
    }

    #[cfg(all(windows, target_arch = "x86_64"))]
    #[test]
    fn a_missing_entry_point_names_the_library_and_the_symbol() {
        // A library every Windows installation has.
        let library = Library::open("kernel32.dll").expect("kernel32.dll loads");
        type Probe = unsafe extern "system" fn() -> u32;
        // SAFETY: `GetCurrentProcessId` has this signature.
        let present = unsafe { library.symbol::<Probe>(c"GetCurrentProcessId") };
        assert!(present.is_ok());
        // SAFETY: the symbol does not exist, so nothing is returned to call.
        let missing = unsafe { library.symbol::<Probe>(c"PartiesNvcodecNoSuchSymbol") };
        assert_eq!(
            missing.err(),
            Some(Unavailable::SymbolMissing {
                library: "kernel32.dll",
                symbol: "PartiesNvcodecNoSuchSymbol",
            })
        );
        // SAFETY: as above.
        let optional = unsafe { library.optional_symbol::<Probe>(c"PartiesNvcodecNoSuchSymbol") };
        assert!(optional.is_none());
    }
}
