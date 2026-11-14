//! Errors: SDK status codes as values.
//!
//! Three kinds of failure are kept apart, because a caller acts differently
//! on each. [`Error::NotAvailable`] says the machine cannot do this at all
//! (no driver, an old driver, a platform the crate does not load libraries
//! on): choose another backend. [`Error::Nvenc`] and [`Error::Cuda`] carry
//! the status of one refused call. [`Error::is_device_lost`] picks out the
//! statuses after which every object of the device has to be created again.

use core::fmt;

use crate::sys::{cuda as cuda_sys, nvenc as nvenc_sys};

/// The result type of the crate.
pub type Result<T, E = Error> = core::result::Result<T, E>;

/// Why the NVIDIA libraries cannot be used on this machine.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum Unavailable {
    /// The crate does not load the libraries on this target. Only Windows
    /// on x86-64 is supported.
    #[error("the NVIDIA Video Codec SDK is not supported on this platform")]
    UnsupportedPlatform,
    /// The library is not installed: no NVIDIA driver, or one without this
    /// component.
    #[error("{library} could not be loaded (OS error {os_error}): no NVIDIA driver is installed")]
    LibraryNotFound {
        /// The file name that was asked for.
        library: &'static str,
        /// The error code of the operating system's loader.
        os_error: i32,
    },
    /// The library is installed but lacks an entry point the crate needs:
    /// the driver is older than the SDK the bindings were generated from.
    #[error("{library} has no `{symbol}`: the NVIDIA driver is too old")]
    SymbolMissing {
        /// The library that was loaded.
        library: &'static str,
        /// The entry point it does not export.
        symbol: &'static str,
    },
    /// The driver implements an older version of the encoder interface than
    /// the bindings describe.
    #[error(
        "the NVIDIA driver implements NVENC API {found}, the crate needs {required}: update the driver"
    )]
    DriverTooOld {
        /// The version the bindings were generated from.
        required: ApiVersion,
        /// The newest version the installed driver implements.
        found: ApiVersion,
    },
    /// The driver is installed but reports no usable NVIDIA GPU.
    #[error("no NVIDIA GPU is usable: {0}")]
    NoDevice(CudaError),
    /// The library loaded and then refused to start.
    #[error("{library} failed to initialise: {reason}")]
    InitFailed {
        /// The library that was loaded.
        library: &'static str,
        /// What it answered.
        reason: String,
    },
}

/// A major and minor version of the encoder interface.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ApiVersion {
    /// The major version.
    pub major: u32,
    /// The minor version.
    pub minor: u32,
}

impl fmt::Display for ApiVersion {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{}", self.major, self.minor)
    }
}

/// A status code of the encoder interface (`NVENCSTATUS`) other than
/// success.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct NvencStatus(pub i32);

impl NvencStatus {
    /// The name the SDK gives the code, or `None` for one it does not
    /// define.
    #[must_use]
    pub fn name(self) -> Option<&'static str> {
        Some(match self.0 {
            nvenc_sys::NV_ENC_ERR_NO_ENCODE_DEVICE => "NV_ENC_ERR_NO_ENCODE_DEVICE",
            nvenc_sys::NV_ENC_ERR_UNSUPPORTED_DEVICE => "NV_ENC_ERR_UNSUPPORTED_DEVICE",
            nvenc_sys::NV_ENC_ERR_INVALID_ENCODERDEVICE => "NV_ENC_ERR_INVALID_ENCODERDEVICE",
            nvenc_sys::NV_ENC_ERR_INVALID_DEVICE => "NV_ENC_ERR_INVALID_DEVICE",
            nvenc_sys::NV_ENC_ERR_DEVICE_NOT_EXIST => "NV_ENC_ERR_DEVICE_NOT_EXIST",
            nvenc_sys::NV_ENC_ERR_INVALID_PTR => "NV_ENC_ERR_INVALID_PTR",
            nvenc_sys::NV_ENC_ERR_INVALID_EVENT => "NV_ENC_ERR_INVALID_EVENT",
            nvenc_sys::NV_ENC_ERR_INVALID_PARAM => "NV_ENC_ERR_INVALID_PARAM",
            nvenc_sys::NV_ENC_ERR_INVALID_CALL => "NV_ENC_ERR_INVALID_CALL",
            nvenc_sys::NV_ENC_ERR_OUT_OF_MEMORY => "NV_ENC_ERR_OUT_OF_MEMORY",
            nvenc_sys::NV_ENC_ERR_ENCODER_NOT_INITIALIZED => "NV_ENC_ERR_ENCODER_NOT_INITIALIZED",
            nvenc_sys::NV_ENC_ERR_UNSUPPORTED_PARAM => "NV_ENC_ERR_UNSUPPORTED_PARAM",
            nvenc_sys::NV_ENC_ERR_LOCK_BUSY => "NV_ENC_ERR_LOCK_BUSY",
            nvenc_sys::NV_ENC_ERR_NOT_ENOUGH_BUFFER => "NV_ENC_ERR_NOT_ENOUGH_BUFFER",
            nvenc_sys::NV_ENC_ERR_INVALID_VERSION => "NV_ENC_ERR_INVALID_VERSION",
            nvenc_sys::NV_ENC_ERR_MAP_FAILED => "NV_ENC_ERR_MAP_FAILED",
            nvenc_sys::NV_ENC_ERR_NEED_MORE_INPUT => "NV_ENC_ERR_NEED_MORE_INPUT",
            nvenc_sys::NV_ENC_ERR_ENCODER_BUSY => "NV_ENC_ERR_ENCODER_BUSY",
            nvenc_sys::NV_ENC_ERR_EVENT_NOT_REGISTERD => "NV_ENC_ERR_EVENT_NOT_REGISTERD",
            nvenc_sys::NV_ENC_ERR_GENERIC => "NV_ENC_ERR_GENERIC",
            nvenc_sys::NV_ENC_ERR_INCOMPATIBLE_CLIENT_KEY => "NV_ENC_ERR_INCOMPATIBLE_CLIENT_KEY",
            nvenc_sys::NV_ENC_ERR_UNIMPLEMENTED => "NV_ENC_ERR_UNIMPLEMENTED",
            nvenc_sys::NV_ENC_ERR_RESOURCE_REGISTER_FAILED => "NV_ENC_ERR_RESOURCE_REGISTER_FAILED",
            nvenc_sys::NV_ENC_ERR_RESOURCE_NOT_REGISTERED => "NV_ENC_ERR_RESOURCE_NOT_REGISTERED",
            nvenc_sys::NV_ENC_ERR_RESOURCE_NOT_MAPPED => "NV_ENC_ERR_RESOURCE_NOT_MAPPED",
            nvenc_sys::NV_ENC_ERR_NEED_MORE_OUTPUT => "NV_ENC_ERR_NEED_MORE_OUTPUT",
            _ => return None,
        })
    }

    /// Whether the code says the device the session was opened on is gone.
    #[must_use]
    pub fn is_device_lost(self) -> bool {
        matches!(
            self.0,
            nvenc_sys::NV_ENC_ERR_INVALID_ENCODERDEVICE
                | nvenc_sys::NV_ENC_ERR_INVALID_DEVICE
                | nvenc_sys::NV_ENC_ERR_DEVICE_NOT_EXIST
        )
    }
}

impl fmt::Debug for NvencStatus {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(self, f)
    }
}

impl fmt::Display for NvencStatus {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.name() {
            Some(name) => write!(f, "{name} ({})", self.0),
            None => write!(f, "NVENCSTATUS {}", self.0),
        }
    }
}

/// A result code of the CUDA driver or of cuvid (`CUresult`) other than
/// success, with the name the driver gave it when it could be asked.
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct CudaError {
    code: i32,
    name: Option<Box<str>>,
}

impl CudaError {
    pub(crate) fn new(code: i32, name: Option<Box<str>>) -> Self {
        Self { code, name }
    }

    /// The numeric code.
    #[must_use]
    pub fn code(&self) -> i32 {
        self.code
    }

    /// The driver's name for the code, for example
    /// `CUDA_ERROR_OUT_OF_MEMORY`.
    #[must_use]
    pub fn name(&self) -> Option<&str> {
        self.name.as_deref()
    }

    /// Whether the code says the context or the device behind it is gone.
    ///
    /// `CUDA_ERROR_UNKNOWN` does not count, although a driver answers it
    /// after a device reset too: it is also what the cuvid parser answers
    /// to bytes that are no bitstream (measured with the AV1 parser), which
    /// loses nothing. A lost device shows itself at the next call, when the
    /// context can no longer be made current.
    #[must_use]
    pub fn is_device_lost(&self) -> bool {
        matches!(
            self.code,
            cuda_sys::CUDA_ERROR_DEINITIALIZED
                | cuda_sys::CUDA_ERROR_NO_DEVICE
                | cuda_sys::CUDA_ERROR_INVALID_DEVICE
                | cuda_sys::CUDA_ERROR_INVALID_CONTEXT
                | cuda_sys::CUDA_ERROR_CONTEXT_IS_DESTROYED
        )
    }
}

impl fmt::Debug for CudaError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(self, f)
    }
}

impl fmt::Display for CudaError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.name {
            Some(name) => write!(f, "{name} ({})", self.code),
            None => write!(f, "CUresult {}", self.code),
        }
    }
}

/// What went wrong.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum Error {
    /// The machine cannot do this at all; the reason says why.
    #[error("NVIDIA codec support is not available: {0}")]
    NotAvailable(#[from] Unavailable),
    /// A call of the encoder interface was refused.
    #[error("{call} failed: {status}{}", detail_suffix(.detail))]
    Nvenc {
        /// The function that was called.
        call: &'static str,
        /// The status it returned.
        status: NvencStatus,
        /// What the driver's last-error string added, when it had one.
        detail: Option<String>,
    },
    /// A call of the CUDA driver or of cuvid was refused.
    #[error("{call} failed: {error}")]
    Cuda {
        /// The function that was called.
        call: &'static str,
        /// The code it returned.
        error: CudaError,
    },
    /// A call of Direct3D was refused.
    #[error("{call} failed: HRESULT {hresult:#010x}")]
    Direct3D {
        /// The method that was called.
        call: &'static str,
        /// The `HRESULT` it returned.
        hresult: u32,
    },
    /// The GPU or the driver does not support what was asked for.
    #[error("not supported: {0}")]
    Unsupported(String),
    /// An argument is outside what the call accepts. Nothing was sent to
    /// the driver.
    #[error("invalid argument: {0}")]
    InvalidArgument(&'static str),
    /// The encoder kept a picture back instead of returning its bitstream.
    /// The synchronous path of this crate configures the encoder so that
    /// this cannot happen; a raw configuration with B-frames or lookahead
    /// makes it happen, and the session is unusable afterwards.
    #[error("the encoder buffered a frame; the session cannot continue")]
    EncoderReordered,
    /// The bitstream handed to the decoder uses a format this crate does
    /// not output, for example more than 8 bits per sample.
    #[error("the stream cannot be decoded by this path: {0}")]
    UnsupportedStream(&'static str),
}

fn detail_suffix(detail: &Option<String>) -> String {
    match detail {
        Some(text) if !text.is_empty() => format!(" ({text})"),
        _ => String::new(),
    }
}

impl Error {
    /// Whether the device or its context is gone, so that every object
    /// created on it must be dropped and created again.
    #[must_use]
    pub fn is_device_lost(&self) -> bool {
        match self {
            Error::Nvenc { status, .. } => status.is_device_lost(),
            Error::Cuda { error, .. } => error.is_device_lost(),
            // DXGI_ERROR_DEVICE_REMOVED, _DEVICE_HUNG, _DEVICE_RESET.
            Error::Direct3D { hresult, .. } => {
                matches!(*hresult, 0x887A_0005..=0x887A_0007)
            }
            _ => false,
        }
    }

    /// Whether the machine cannot do this at all.
    #[must_use]
    pub fn is_not_available(&self) -> bool {
        matches!(self, Error::NotAvailable(_))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nvenc_statuses_have_their_names() {
        assert_eq!(
            NvencStatus(nvenc_sys::NV_ENC_ERR_INVALID_PARAM).to_string(),
            "NV_ENC_ERR_INVALID_PARAM (8)"
        );
        assert_eq!(NvencStatus(1234).to_string(), "NVENCSTATUS 1234");
        // Every code the header defines has a name.
        for code in 1..=nvenc_sys::NV_ENC_ERR_NEED_MORE_OUTPUT {
            assert!(NvencStatus(code).name().is_some(), "{code}");
        }
    }

    #[test]
    fn device_loss_is_told_apart_from_a_refused_call() {
        let lost = Error::Nvenc {
            call: "NvEncEncodePicture",
            status: NvencStatus(nvenc_sys::NV_ENC_ERR_DEVICE_NOT_EXIST),
            detail: None,
        };
        assert!(lost.is_device_lost());
        let refused = Error::Nvenc {
            call: "NvEncEncodePicture",
            status: NvencStatus(nvenc_sys::NV_ENC_ERR_INVALID_PARAM),
            detail: Some("width".into()),
        };
        assert!(!refused.is_device_lost());
        assert_eq!(
            refused.to_string(),
            "NvEncEncodePicture failed: NV_ENC_ERR_INVALID_PARAM (8) (width)"
        );

        let context = Error::Cuda {
            call: "cuCtxPushCurrent",
            error: CudaError::new(cuda_sys::CUDA_ERROR_INVALID_CONTEXT, None),
        };
        assert!(context.is_device_lost());
        // What the parser answers to noise is a refused call, not a loss.
        let refused = Error::Cuda {
            call: "cuvidParseVideoData",
            error: CudaError::new(cuda_sys::CUDA_ERROR_UNKNOWN, None),
        };
        assert!(!refused.is_device_lost());
        let memory = Error::Cuda {
            call: "cuMemAllocHost",
            error: CudaError::new(
                cuda_sys::CUDA_ERROR_OUT_OF_MEMORY,
                Some("CUDA_ERROR_OUT_OF_MEMORY".into()),
            ),
        };
        assert!(!memory.is_device_lost());
        assert_eq!(
            memory.to_string(),
            "cuMemAllocHost failed: CUDA_ERROR_OUT_OF_MEMORY (2)"
        );

        let removed = Error::Direct3D {
            call: "CreateCommittedResource",
            hresult: 0x887A_0005,
        };
        assert!(removed.is_device_lost());
    }

    #[test]
    fn unavailability_carries_its_reason() {
        let error = Error::from(Unavailable::DriverTooOld {
            required: ApiVersion {
                major: 13,
                minor: 0,
            },
            found: ApiVersion {
                major: 12,
                minor: 1,
            },
        });
        assert!(error.is_not_available());
        assert!(!error.is_device_lost());
        assert_eq!(
            error.to_string(),
            "NVIDIA codec support is not available: the NVIDIA driver implements NVENC API 12.1, \
             the crate needs 13.0: update the driver"
        );
    }
}
