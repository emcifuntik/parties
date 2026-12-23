//! Errors of the crate. A status code of the runtime becomes a value; nothing
//! here panics on what a driver returns.

use crate::result::AmfResult;
use crate::variant::VariantType;
use crate::version::Version;

/// Why AMF cannot be used on this machine.
///
/// This is the expected outcome on a machine without an AMD GPU: the caller
/// falls back to another encoder or decoder.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum Unavailable {
    /// The crate has no AMF support for this operating system.
    #[error("AMF is not supported on this platform")]
    UnsupportedPlatform,
    /// The runtime library is not installed: no AMD driver, or one without
    /// AMF. `code` is the error of the operating system loader.
    #[error("the AMF runtime library {library} could not be loaded (system error {code})")]
    LibraryNotFound {
        /// The file name that was looked for in the system directory.
        library: &'static str,
        /// `GetLastError` after the load.
        code: u32,
    },
    /// The library was found but does not export an entry point of AMF.
    #[error("the AMF runtime library has no entry point {name} (system error {code})")]
    MissingEntryPoint {
        /// The missing export.
        name: &'static str,
        /// `GetLastError` after the lookup.
        code: u32,
    },
    /// `AMFQueryVersion` failed, so the runtime cannot be identified.
    #[error("AMFQueryVersion failed: {result}")]
    VersionQueryFailed {
        /// What the runtime returned.
        result: AmfResult,
    },
    /// The installed runtime predates the interfaces this crate declares.
    #[error("the AMF runtime {runtime} is older than the required {required}")]
    RuntimeTooOld {
        /// The installed runtime.
        runtime: Version,
        /// [`MINIMUM_RUNTIME_VERSION`](crate::MINIMUM_RUNTIME_VERSION).
        required: Version,
    },
    /// `AMFInit` refused to hand out its factory.
    #[error("AMFInit failed with {result} (runtime {runtime})")]
    InitFailed {
        /// What the runtime returned.
        result: AmfResult,
        /// The installed runtime.
        runtime: Version,
    },
}

/// An error of this crate.
#[derive(Clone, Debug, PartialEq, thiserror::Error)]
#[non_exhaustive]
pub enum Error {
    /// AMF cannot be used on this machine at all.
    #[error("AMF is not available: {0}")]
    NotAvailable(#[from] Unavailable),
    /// A call into the runtime returned a failure code.
    #[error("{call} failed: {result}")]
    Call {
        /// The AMF method, for example `AMFContext::InitDX11`.
        call: &'static str,
        /// What it returned.
        result: AmfResult,
    },
    /// A call reported success but did not return the object it creates.
    #[error("{call} reported success without an object")]
    NullObject {
        /// The AMF method.
        call: &'static str,
    },
    /// A property could not be read or written.
    #[error("property {property}: {result}")]
    Property {
        /// The AMF name of the property.
        property: &'static str,
        /// What the runtime returned.
        result: AmfResult,
    },
    /// A property holds a value of another type than its key declares, or a
    /// number that is not one of the values of its enumeration.
    #[error("property {property} holds a value of type {found:?} that does not fit its key")]
    PropertyType {
        /// The AMF name of the property.
        property: &'static str,
        /// The type of the value the runtime returned.
        found: VariantType,
    },
    /// An argument cannot be passed to AMF, for example a dimension that does
    /// not fit its 32-bit signed parameters.
    #[error("invalid argument: {0}")]
    InvalidArgument(&'static str),
    /// The data is in another kind of memory than the operation needs, for
    /// example reading pixels of a surface that lives on the GPU.
    #[error("the data is in {found:?} memory, the operation needs {needed:?}")]
    WrongMemory {
        /// Where the data is.
        found: crate::MemoryType,
        /// Where it would have to be.
        needed: crate::MemoryType,
    },
}

impl Error {
    /// The result code of the runtime behind this error, when there is one.
    #[must_use]
    pub const fn result(&self) -> Option<AmfResult> {
        match self {
            Self::Call { result, .. } | Self::Property { result, .. } => Some(*result),
            Self::NotAvailable(
                Unavailable::InitFailed { result, .. } | Unavailable::VersionQueryFailed { result },
            ) => Some(*result),
            _ => None,
        }
    }

    pub(crate) const fn call(call: &'static str, result: AmfResult) -> Self {
        Self::Call { call, result }
    }
}

/// Turns the result code of a call into `Ok(())` or [`Error::Call`].
pub(crate) fn check(call: &'static str, raw: crate::ffi::AmfResultRaw) -> Result<(), Error> {
    match AmfResult::from_raw(raw) {
        AmfResult::Ok => Ok(()),
        result => Err(Error::call(call, result)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn errors_carry_their_result_code() {
        let error = Error::call("AMFContext::InitDX11", AmfResult::NoDevice);
        assert_eq!(error.result(), Some(AmfResult::NoDevice));
        assert_eq!(
            error.to_string(),
            "AMFContext::InitDX11 failed: AMF_NO_DEVICE (17)"
        );

        let unavailable = Unavailable::LibraryNotFound {
            library: "amfrt64.dll",
            code: 126,
        };
        let error = Error::from(unavailable);
        assert_eq!(error.result(), None);
        assert_eq!(
            error.to_string(),
            "AMF is not available: the AMF runtime library amfrt64.dll could not be loaded \
             (system error 126)"
        );
    }

    #[test]
    fn check_passes_success_and_names_the_failing_call() {
        assert_eq!(check("X", 0), Ok(()));
        assert_eq!(check("X", 25), Err(Error::call("X", AmfResult::InputFull)));
    }
}
