//! `AMF_RESULT` as a type (`core/Result.h`).

use crate::ffi::AmfResultRaw;

macro_rules! amf_results {
    ($( $(#[$meta:meta])* $variant:ident = $value:literal, $c_name:literal; )+) => {
        /// A result code of the AMF runtime.
        ///
        /// Not every code that is not [`AmfResult::Ok`] is a failure:
        /// [`AmfResult::Repeat`], [`AmfResult::InputFull`],
        /// [`AmfResult::NeedMoreInput`] and [`AmfResult::Eof`] steer the
        /// submit and query loop of a component. See
        /// [`decode_state`](crate::decode_state) for how a decoder reads them.
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
        #[non_exhaustive]
        pub enum AmfResult {
            $( $(#[$meta])* $variant, )+
            /// A code this crate does not know, as the runtime returned it.
            Unknown(i32),
        }

        impl AmfResult {
            /// Every code the headers of AMF SDK 1.5.0 define, in order.
            pub const KNOWN: &'static [Self] = &[$(Self::$variant),+];

            /// Reads a code as the runtime returns it.
            #[must_use]
            pub const fn from_raw(raw: AmfResultRaw) -> Self {
                match raw {
                    $( $value => Self::$variant, )+
                    other => Self::Unknown(other),
                }
            }

            /// The numeric value of the code.
            #[must_use]
            pub const fn raw(self) -> AmfResultRaw {
                match self {
                    $( Self::$variant => $value, )+
                    Self::Unknown(raw) => raw,
                }
            }

            /// The name the headers give the code, for example
            /// `AMF_INPUT_FULL`.
            #[must_use]
            pub const fn name(self) -> &'static str {
                match self {
                    $( Self::$variant => $c_name, )+
                    Self::Unknown(_) => "unknown AMF_RESULT",
                }
            }
        }
    };
}

amf_results! {
    /// Success.
    Ok = 0, "AMF_OK";
    /// Unspecified failure.
    Fail = 1, "AMF_FAIL";
    /// The runtime met a state it does not expect.
    Unexpected = 2, "AMF_UNEXPECTED";
    /// Access denied.
    AccessDenied = 3, "AMF_ACCESS_DENIED";
    /// An argument is not valid.
    InvalidArg = 4, "AMF_INVALID_ARG";
    /// A value is out of its range.
    OutOfRange = 5, "AMF_OUT_OF_RANGE";
    /// An allocation failed.
    OutOfMemory = 6, "AMF_OUT_OF_MEMORY";
    /// A required pointer is null.
    InvalidPointer = 7, "AMF_INVALID_POINTER";
    /// The object does not implement the interface asked for.
    NoInterface = 8, "AMF_NO_INTERFACE";
    /// The method is not implemented.
    NotImplemented = 9, "AMF_NOT_IMPLEMENTED";
    /// The operation is not supported by this hardware or runtime.
    NotSupported = 10, "AMF_NOT_SUPPORTED";
    /// The item, for example a property, does not exist.
    NotFound = 11, "AMF_NOT_FOUND";
    /// The object is already initialized.
    AlreadyInitialized = 12, "AMF_ALREADY_INITIALIZED";
    /// The object is not initialized.
    NotInitialized = 13, "AMF_NOT_INITIALIZED";
    /// The data format is not valid.
    InvalidFormat = 14, "AMF_INVALID_FORMAT";
    /// The call is not allowed in the current state.
    WrongState = 15, "AMF_WRONG_STATE";
    /// A file could not be opened.
    FileNotOpen = 16, "AMF_FILE_NOT_OPEN";
    /// The context has no device of the kind the call needs.
    NoDevice = 17, "AMF_NO_DEVICE";
    /// A Direct3D call failed.
    DirectxFailed = 18, "AMF_DIRECTX_FAILED";
    /// An OpenCL call failed.
    OpenclFailed = 19, "AMF_OPENCL_FAILED";
    /// A GLX call failed.
    GlxFailed = 20, "AMF_GLX_FAILED";
    /// An Xv call failed.
    XvFailed = 21, "AMF_XV_FAILED";
    /// An ALSA call failed.
    AlsaFailed = 22, "AMF_ALSA_FAILED";
    /// End of stream: a drain has delivered its last output.
    Eof = 23, "AMF_EOF";
    /// Not ready: ask again. From `SubmitInput` of a decoder it means the
    /// accepted buffer holds more than one frame.
    Repeat = 24, "AMF_REPEAT";
    /// `SubmitInput`: the input queue is full; collect output and submit the
    /// same input again.
    InputFull = 25, "AMF_INPUT_FULL";
    /// The resolution of the stream changed; the component must be drained,
    /// terminated and initialized again.
    ResolutionChanged = 26, "AMF_RESOLUTION_CHANGED";
    /// The resolution changed in adaptive mode; new frames carry the new
    /// region.
    ResolutionUpdated = 27, "AMF_RESOLUTION_UPDATED";
    /// The data is of the wrong type for the component.
    InvalidDataType = 28, "AMF_INVALID_DATA_TYPE";
    /// The width or height is not valid.
    InvalidResolution = 29, "AMF_INVALID_RESOLUTION";
    /// The codec is not supported.
    CodecNotSupported = 30, "AMF_CODEC_NOT_SUPPORTED";
    /// The surface format is not supported.
    SurfaceFormatNotSupported = 31, "AMF_SURFACE_FORMAT_NOT_SUPPORTED";
    /// The Direct3D surface must be created as a shared resource.
    SurfaceMustBeShared = 32, "AMF_SURFACE_MUST_BE_SHARED";
    /// The hardware has no decoder for the codec.
    DecoderNotPresent = 33, "AMF_DECODER_NOT_PRESENT";
    /// The decoder could not allocate a surface.
    DecoderSurfaceAllocationFailed = 34, "AMF_DECODER_SURFACE_ALLOCATION_FAILED";
    /// The decoder has no free surface: release decoded surfaces, then submit
    /// the same input again.
    DecoderNoFreeSurfaces = 35, "AMF_DECODER_NO_FREE_SURFACES";
    /// The hardware has no encoder for the codec.
    EncoderNotPresent = 36, "AMF_ENCODER_NOT_PRESENT";
    /// Display encode mode: failure.
    DemError = 37, "AMF_DEM_ERROR";
    /// Display encode mode: the property is read-only.
    DemPropertyReadonly = 38, "AMF_DEM_PROPERTY_READONLY";
    /// Display encode mode: the remote display could not be created.
    DemRemoteDisplayCreateFailed = 39, "AMF_DEM_REMOTE_DISPLAY_CREATE_FAILED";
    /// Display encode mode: encoding could not start.
    DemStartEncodingFailed = 40, "AMF_DEM_START_ENCODING_FAILED";
    /// Display encode mode: the output query failed.
    DemQueryOutputFailed = 41, "AMF_DEM_QUERY_OUTPUT_FAILED";
    /// TrueAudio Next: the result was clipped.
    TanClippingWasRequired = 42, "AMF_TAN_CLIPPING_WAS_REQUIRED";
    /// TrueAudio Next: the version is not supported.
    TanUnsupportedVersion = 43, "AMF_TAN_UNSUPPORTED_VERSION";
    /// `SubmitInput` accepted the input and needs more before it can produce
    /// output.
    NeedMoreInput = 44, "AMF_NEED_MORE_INPUT";
    /// A Vulkan call failed.
    VulkanFailed = 45, "AMF_VULKAN_FAILED";
}

impl AmfResult {
    /// Whether the code is [`AmfResult::Ok`].
    #[must_use]
    pub const fn is_ok(self) -> bool {
        matches!(self, Self::Ok)
    }
}

impl core::fmt::Display for AmfResult {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(f, "{} ({})", self.name(), self.raw())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_codes_are_numbered_without_gaps_as_in_the_header() {
        // `Result.h` declares the enumerators without explicit values, so the
        // n-th one has the value n.
        for (index, code) in AmfResult::KNOWN.iter().enumerate() {
            assert_eq!(code.raw(), index as i32, "{}", code.name());
            assert_eq!(AmfResult::from_raw(code.raw()), *code);
        }
        assert_eq!(AmfResult::KNOWN.len(), 46);
    }

    #[test]
    fn an_unknown_code_keeps_its_value() {
        let code = AmfResult::from_raw(1234);
        assert_eq!(code, AmfResult::Unknown(1234));
        assert_eq!(code.raw(), 1234);
        assert_eq!(AmfResult::from_raw(-1), AmfResult::Unknown(-1));
    }

    #[test]
    fn a_code_prints_its_header_name_and_value() {
        assert_eq!(AmfResult::InputFull.to_string(), "AMF_INPUT_FULL (25)");
        assert_eq!(
            AmfResult::Unknown(99).to_string(),
            "unknown AMF_RESULT (99)"
        );
    }
}
