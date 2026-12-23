//! NVENC: hardware encoding of H.264, HEVC and AV1.
//!
//! ```text
//! Nvenc::load()                      the library, checked against the driver
//!   └─ open_session_d3d11 / _cuda    Session: what can this GPU encode?
//!        └─ into_encoder(config)     Encoder: the session, initialised
//!             ├─ create_input_buffer        InputBuffer      system memory
//!             ├─ register_d3d11_texture     RegisteredResource   a texture, no copy
//!             ├─ create_bitstream_buffer    BitstreamBuffer
//!             └─ encode(input, &mut bitstream, &picture) -> Bitstream<'_>
//! ```
//!
//! Every object owns its handle and releases it when dropped, in any order:
//! each holds a share of the session, which is closed when the last of them
//! goes. Calls into one session never overlap. The types are `Send`; a
//! session may move between threads and its objects may be dropped on any
//! thread, because every call takes the session's lock first.
//!
//! The encode path is synchronous and returns one bitstream per picture.
//! The safe configuration makes sure the encoder never holds a picture back
//! (no B-frames, no lookahead); see [`Encoder::encode`].

mod buffers;
mod caps;
mod config;
mod encoder;

use core::ffi::{CStr, c_void};
use core::ptr::{self, NonNull};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

#[cfg(windows)]
pub use buffers::RegisteredResource;
pub use buffers::{Bitstream, BitstreamBuffer, InputBuffer, InputLock, PictureType};
pub use caps::{EncodeCapabilities, Profile};
pub use config::{
    BufferFormat, ConstantBitrate, EncoderConfig, FrameRate, MAX_DIMENSION, MultiPass, Preset,
    Refresh, Tuning,
};
pub use encoder::{Encoder, Input, Picture};

use crate::cuda::{Bound, Context};
use crate::error::{ApiVersion, Error, NvencStatus, Result, Unavailable};
use crate::library::{FnOf, Library, NVENC_LIBRARY, fn_table};
use crate::sys::nvenc as sys;

fn_table! {
    /// The two entry points the library exports. Everything else is reached
    /// through the function list the first of them fills.
    struct Exports {
        create_instance: FnOf<sys::PFN_NvEncodeAPICreateInstance> = c"NvEncodeAPICreateInstance",
        max_supported_version: FnOf<sys::PFN_NvEncodeAPIGetMaxSupportedVersion> = c"NvEncodeAPIGetMaxSupportedVersion",
    }
}

/// Declares the functions of the list that the crate calls, and checks that
/// the driver filled every one of them.
macro_rules! nvenc_fns {
    ($( $field:ident : $alias:ident = $entry:ident, )*) => {
        /// The entries of `NV_ENCODE_API_FUNCTION_LIST` the crate calls.
        // The entries for registered textures are only called on Windows.
        #[cfg_attr(not(windows), allow(dead_code))]
        pub(crate) struct NvencFns {
            $( pub(crate) $field: FnOf<sys::$alias>, )*
        }

        impl NvencFns {
            fn from_list(list: &sys::NV_ENCODE_API_FUNCTION_LIST) -> Result<Self, Unavailable> {
                Ok(Self {
                    $( $field: list.$entry.ok_or(Unavailable::SymbolMissing {
                        library: NVENC_LIBRARY,
                        symbol: stringify!($entry),
                    })?, )*
                })
            }
        }
    };
}

nvenc_fns! {
    open_encode_session_ex: PNVENCOPENENCODESESSIONEX = nvEncOpenEncodeSessionEx,
    destroy_encoder: PNVENCDESTROYENCODER = nvEncDestroyEncoder,
    get_last_error_string: PNVENCGETLASTERROR = nvEncGetLastErrorString,
    get_encode_guid_count: PNVENCGETENCODEGUIDCOUNT = nvEncGetEncodeGUIDCount,
    get_encode_guids: PNVENCGETENCODEGUIDS = nvEncGetEncodeGUIDs,
    get_encode_profile_guid_count: PNVENCGETENCODEPROFILEGUIDCOUNT = nvEncGetEncodeProfileGUIDCount,
    get_encode_profile_guids: PNVENCGETENCODEPROFILEGUIDS = nvEncGetEncodeProfileGUIDs,
    get_input_format_count: PNVENCGETINPUTFORMATCOUNT = nvEncGetInputFormatCount,
    get_input_formats: PNVENCGETINPUTFORMATS = nvEncGetInputFormats,
    get_encode_caps: PNVENCGETENCODECAPS = nvEncGetEncodeCaps,
    get_encode_preset_config_ex: PNVENCGETENCODEPRESETCONFIGEX = nvEncGetEncodePresetConfigEx,
    initialize_encoder: PNVENCINITIALIZEENCODER = nvEncInitializeEncoder,
    reconfigure_encoder: PNVENCRECONFIGUREENCODER = nvEncReconfigureEncoder,
    get_sequence_params: PNVENCGETSEQUENCEPARAMS = nvEncGetSequenceParams,
    create_input_buffer: PNVENCCREATEINPUTBUFFER = nvEncCreateInputBuffer,
    destroy_input_buffer: PNVENCDESTROYINPUTBUFFER = nvEncDestroyInputBuffer,
    lock_input_buffer: PNVENCLOCKINPUTBUFFER = nvEncLockInputBuffer,
    unlock_input_buffer: PNVENCUNLOCKINPUTBUFFER = nvEncUnlockInputBuffer,
    create_bitstream_buffer: PNVENCCREATEBITSTREAMBUFFER = nvEncCreateBitstreamBuffer,
    destroy_bitstream_buffer: PNVENCDESTROYBITSTREAMBUFFER = nvEncDestroyBitstreamBuffer,
    lock_bitstream: PNVENCLOCKBITSTREAM = nvEncLockBitstream,
    unlock_bitstream: PNVENCUNLOCKBITSTREAM = nvEncUnlockBitstream,
    register_resource: PNVENCREGISTERRESOURCE = nvEncRegisterResource,
    unregister_resource: PNVENCUNREGISTERRESOURCE = nvEncUnregisterResource,
    map_input_resource: PNVENCMAPINPUTRESOURCE = nvEncMapInputResource,
    unmap_input_resource: PNVENCUNMAPINPUTRESOURCE = nvEncUnmapInputResource,
    encode_picture: PNVENCENCODEPICTURE = nvEncEncodePicture,
}

/// The loaded encoder library.
pub(crate) struct NvencLib {
    pub(crate) fns: NvencFns,
    driver_version: ApiVersion,
    // Declared last: the functions above point into the module.
    _library: Library,
}

/// The version of the encoder interface the bindings describe.
pub const API_VERSION: ApiVersion = ApiVersion {
    major: sys::NVENCAPI_MAJOR_VERSION,
    minor: sys::NVENCAPI_MINOR_VERSION,
};

/// The NVENC library, loaded and checked against the installed driver.
///
/// Cheap to clone. The library stays loaded while a clone, or a session
/// opened through one, is alive.
#[derive(Clone)]
pub struct Nvenc {
    lib: Arc<NvencLib>,
}

impl core::fmt::Debug for Nvenc {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("Nvenc")
            .field("driver_api_version", &self.lib.driver_version)
            .finish()
    }
}

impl Nvenc {
    /// Loads `nvEncodeAPI64.dll`.
    ///
    /// # Errors
    ///
    /// [`Error::NotAvailable`] when the library is not installed, or the
    /// driver implements an older interface than [`API_VERSION`].
    pub fn load() -> Result<Self> {
        let library = Library::open(NVENC_LIBRARY)?;
        // SAFETY: the library is the NVENC library, whose two exports
        // `Exports` describes.
        let exports = unsafe { Exports::load(&library) }?;

        let mut packed = 0u32;
        // SAFETY: `packed` is a valid out-pointer.
        let status = unsafe { (exports.max_supported_version)(&mut packed) };
        if status != sys::NV_ENC_SUCCESS {
            return Err(Unavailable::InitFailed {
                library: NVENC_LIBRARY,
                reason: NvencStatus(status).to_string(),
            }
            .into());
        }
        // The driver packs its newest version as (major << 4) | minor.
        let driver_version = ApiVersion {
            major: packed >> 4,
            minor: packed & 0xF,
        };
        if driver_version < API_VERSION {
            return Err(Unavailable::DriverTooOld {
                required: API_VERSION,
                found: driver_version,
            }
            .into());
        }

        let mut list = sys::NV_ENCODE_API_FUNCTION_LIST {
            version: sys::NVCODEC_NV_ENCODE_API_FUNCTION_LIST_VER,
            ..Default::default()
        };
        // SAFETY: `list` is a function list of the version it declares.
        let status = unsafe { (exports.create_instance)(&mut list) };
        if status != sys::NV_ENC_SUCCESS {
            return Err(Unavailable::InitFailed {
                library: NVENC_LIBRARY,
                reason: NvencStatus(status).to_string(),
            }
            .into());
        }
        let fns = NvencFns::from_list(&list)?;
        Ok(Self {
            lib: Arc::new(NvencLib {
                fns,
                driver_version,
                _library: library,
            }),
        })
    }

    /// The newest version of the encoder interface the installed driver
    /// implements.
    #[must_use]
    pub fn driver_api_version(&self) -> ApiVersion {
        self.lib.driver_version
    }

    /// Opens a session on a CUDA context. Its input is system memory
    /// ([`Encoder::create_input_buffer`]).
    pub fn open_session_cuda(&self, context: &Context) -> Result<Session> {
        let bound = context.bind()?;
        // SAFETY: the device is a live CUDA context, current to this
        // thread, and the session keeps a clone of it.
        let raw = unsafe { self.open_raw(sys::NV_ENC_DEVICE_TYPE_CUDA, context.raw()) }?;
        drop(bound);
        Ok(self.session(raw, SessionDevice::Cuda(context.clone())))
    }

    /// Opens a session on a Direct3D 11 device. Its input is textures of
    /// that device ([`Encoder::register_d3d11_texture`]) or system memory.
    ///
    /// The encoder uses the device's immediate context while a picture is
    /// encoded: do not use that context from another thread at the same
    /// time, or turn on the device's multithread protection.
    #[cfg(windows)]
    pub fn open_session_d3d11(
        &self,
        device: &windows::Win32::Graphics::Direct3D11::ID3D11Device,
    ) -> Result<Session> {
        use windows::core::Interface;

        // SAFETY: the device is a live `ID3D11Device`, and the session keeps
        // a reference to it.
        let raw = unsafe { self.open_raw(sys::NV_ENC_DEVICE_TYPE_DIRECTX, device.as_raw()) }?;
        Ok(self.session(raw, SessionDevice::D3d11(device.clone())))
    }

    fn session(&self, raw: NonNull<c_void>, device: SessionDevice) -> Session {
        Session {
            shared: Arc::new(SessionShared {
                lib: self.lib.clone(),
                raw,
                device,
                gate: Mutex::new(()),
                failed: AtomicBool::new(false),
            }),
        }
    }

    /// Opens a session and returns its handle.
    ///
    /// # Safety
    ///
    /// `device` must be a live device of the kind `device_type` names (and,
    /// for CUDA, current to this thread), and must stay alive until the
    /// returned session is destroyed.
    unsafe fn open_raw(
        &self,
        device_type: sys::NV_ENC_DEVICE_TYPE,
        device: *mut c_void,
    ) -> Result<NonNull<c_void>> {
        let mut params = sys::NV_ENC_OPEN_ENCODE_SESSION_EX_PARAMS {
            version: sys::NVCODEC_NV_ENC_OPEN_ENCODE_SESSION_EX_PARAMS_VER,
            deviceType: device_type,
            device,
            apiVersion: sys::NVCODEC_NVENCAPI_VERSION,
            ..Default::default()
        };
        let mut raw: *mut c_void = ptr::null_mut();
        // SAFETY: `params` is fully initialised for its version, `raw` is a
        // valid out-pointer, and the device is valid by the caller's
        // contract.
        let status = unsafe { (self.lib.fns.open_encode_session_ex)(&mut params, &mut raw) };
        if status == sys::NV_ENC_SUCCESS
            && let Some(raw) = NonNull::new(raw)
        {
            return Ok(raw);
        }
        if !raw.is_null() {
            // SAFETY: the header asks for a failed session to be destroyed
            // too; `raw` is the handle the failed call returned.
            unsafe { (self.lib.fns.destroy_encoder)(raw) };
        }
        let status = NvencStatus(if status == sys::NV_ENC_SUCCESS {
            sys::NV_ENC_ERR_GENERIC
        } else {
            status
        });
        Err(match status.0 {
            // The GPU has no encoder, or none this driver can drive.
            sys::NV_ENC_ERR_NO_ENCODE_DEVICE | sys::NV_ENC_ERR_UNSUPPORTED_DEVICE => {
                Unavailable::InitFailed {
                    library: NVENC_LIBRARY,
                    reason: status.to_string(),
                }
                .into()
            }
            _ => Error::Nvenc {
                call: "NvEncOpenEncodeSessionEx",
                status,
                detail: None,
            },
        })
    }
}

/// What a session was opened on. Held so that the device outlives it.
enum SessionDevice {
    Cuda(Context),
    #[cfg(windows)]
    D3d11(#[allow(dead_code)] windows::Win32::Graphics::Direct3D11::ID3D11Device),
}

/// One encoder session of the driver, shared by every object created in it.
pub(crate) struct SessionShared {
    lib: Arc<NvencLib>,
    raw: NonNull<c_void>,
    device: SessionDevice,
    /// Held for the duration of every call into the session.
    gate: Mutex<()>,
    /// Set when the session can no longer be trusted (see
    /// [`Error::EncoderReordered`]).
    failed: AtomicBool,
}

// SAFETY: the session handle is not tied to a thread; the driver only
// requires that calls into one session do not overlap, and every call goes
// through `lock`, which holds `gate`. The Direct3D device and the CUDA
// context held here are themselves free-threaded reference-counted objects.
unsafe impl Send for SessionShared {}
// SAFETY: as above; shared access is serialised by `gate`.
unsafe impl Sync for SessionShared {}

impl SessionShared {
    /// Takes the session's lock and makes its device current.
    pub(crate) fn lock(&self) -> Result<Locked<'_>> {
        // The lock guards no data of its own, so a panic while it was held
        // leaves nothing inconsistent on this side.
        let gate = self.gate.lock().unwrap_or_else(PoisonError::into_inner);
        if self.failed.load(Ordering::Relaxed) {
            return Err(Error::EncoderReordered);
        }
        let bound = match &self.device {
            SessionDevice::Cuda(context) => Some(context.bind()?),
            #[cfg(windows)]
            SessionDevice::D3d11(_) => None,
        };
        Ok(Locked {
            shared: self,
            _bound: bound,
            _gate: gate,
        })
    }

    /// Takes the session's lock to release something, whatever state the
    /// session is in. `None` when its device cannot be made current any
    /// more, which means the device is gone and took the object with it.
    pub(crate) fn lock_for_release(&self) -> Option<Locked<'_>> {
        let gate = self.gate.lock().unwrap_or_else(PoisonError::into_inner);
        let bound = match &self.device {
            SessionDevice::Cuda(context) => Some(context.bind().ok()?),
            #[cfg(windows)]
            SessionDevice::D3d11(_) => None,
        };
        Some(Locked {
            shared: self,
            _bound: bound,
            _gate: gate,
        })
    }

    /// Marks the session as unusable.
    pub(crate) fn fail(&self) {
        self.failed.store(true, Ordering::Relaxed);
    }

    /// Whether `other` is this session.
    pub(crate) fn is(&self, other: &SessionShared) -> bool {
        ptr::eq(self, other)
    }
}

impl Drop for SessionShared {
    fn drop(&mut self) {
        let _bound = match &self.device {
            SessionDevice::Cuda(context) => context.bind().ok(),
            #[cfg(windows)]
            SessionDevice::D3d11(_) => None,
        };
        // SAFETY: `raw` is the live session; this is the last reference to
        // it, so no other call can be in flight, and every buffer and
        // registration of the session has already been released (each holds
        // a share of `self`).
        unsafe { (self.lib.fns.destroy_encoder)(self.raw.as_ptr()) };
    }
}

/// The session, locked: calls may be made until this is dropped.
pub(crate) struct Locked<'a> {
    shared: &'a SessionShared,
    // Dropped before the gate is released: the context stops being current
    // first.
    _bound: Option<Bound<'a>>,
    _gate: MutexGuard<'a, ()>,
}

impl Locked<'_> {
    pub(crate) fn fns(&self) -> &NvencFns {
        &self.shared.lib.fns
    }

    pub(crate) fn raw(&self) -> *mut c_void {
        self.shared.raw.as_ptr()
    }

    /// `Ok` for success; otherwise the error of `call`, with what the
    /// driver's last-error string adds.
    pub(crate) fn check(&self, call: &'static str, status: sys::NVENCSTATUS) -> Result<()> {
        if status == sys::NV_ENC_SUCCESS {
            return Ok(());
        }
        Err(Error::Nvenc {
            call,
            status: NvencStatus(status),
            detail: self.last_error(),
        })
    }

    fn last_error(&self) -> Option<String> {
        // SAFETY: the session is live and locked.
        let text = unsafe { (self.fns().get_last_error_string)(self.raw()) };
        if text.is_null() {
            return None;
        }
        // SAFETY: the driver returned a NUL-terminated string that stays
        // valid until the next call into the session, which cannot happen
        // while the lock is held.
        let text = unsafe { CStr::from_ptr(text.cast()) }.to_string_lossy();
        let text = text.trim();
        if text.is_empty() {
            None
        } else {
            Some(text.to_owned())
        }
    }
}

/// An encoder session that has not been configured yet: it answers what
/// the GPU can encode, and becomes an [`Encoder`].
pub struct Session {
    pub(crate) shared: Arc<SessionShared>,
}

impl core::fmt::Debug for Session {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("Session").finish_non_exhaustive()
    }
}
