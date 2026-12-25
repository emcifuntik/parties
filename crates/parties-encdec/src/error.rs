//! The errors of the crate.
//!
//! [`CreateError`] says why a backend could not be made, [`EncodeError`] and
//! [`DecodeError`] why a frame failed; [`DecodeError::recovery`] says what the
//! caller does next. A lost device is a variant of each.
//!
//! A lost device (a driver reset, a GPU taken away by a full-screen game, a
//! timeout of the driver) is an ordinary value here. No backend panics on
//! it, and the pipeline handles it: see [`DecodeRecovery`].

use thiserror::Error;

use crate::codec::{Backend, Codec};
use crate::frame::SurfaceKind;

/// A status code a vendor SDK or an OS interface returned.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Error)]
#[error("{backend}: {operation} failed with code {code}")]
pub struct BackendFailure {
    /// The backend that made the call.
    pub backend: Backend,
    /// The call that failed, by the name of the SDK function.
    pub operation: &'static str,
    /// The status code as the SDK returned it (an `NVENCSTATUS`, a
    /// `CUresult`, an `AMF_RESULT`, an `HRESULT`, an `OSStatus`, a negative
    /// `errno` of dav1d).
    pub code: i64,
}

/// Why a configuration is refused before any backend sees it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Error)]
pub enum ConfigError {
    /// A side is 0 or longer than
    /// [`MAX_FRAME_DIMENSION`](crate::limits::MAX_FRAME_DIMENSION), or the
    /// frame has more than
    /// [`MAX_FRAME_PIXELS`](crate::limits::MAX_FRAME_PIXELS) pixels.
    #[error("a {width}x{height} frame is outside the supported sizes")]
    Size {
        /// The width asked for.
        width: u32,
        /// The height asked for.
        height: u32,
    },
    /// The preferred codec is not one of the allowed codecs.
    #[error("the preferred codec {0} is not among the allowed codecs")]
    PreferredNotAllowed(Codec),
}

/// Why a backend could not make an encoder or a decoder. Backend selection
/// moves on to the next candidate.
#[derive(Clone, Debug, PartialEq, Eq, Error)]
#[non_exhaustive]
pub enum CreateError {
    /// The backend is not usable on this machine: its library is not
    /// installed, there is no device of that vendor, the OS is too old.
    #[error("{backend} is not available: {reason}")]
    Unavailable {
        /// The backend.
        backend: Backend,
        /// What is missing.
        reason: &'static str,
    },
    /// The backend does not handle this codec, on this machine or at all.
    #[error("{backend} does not support {codec}")]
    UnsupportedCodec {
        /// The backend.
        backend: Backend,
        /// The codec asked for.
        codec: Codec,
    },
    /// The backend does not handle this frame size.
    #[error("{backend} does not support {width}x{height}")]
    UnsupportedSize {
        /// The backend.
        backend: Backend,
        /// The width asked for.
        width: u32,
        /// The height asked for.
        height: u32,
    },
    /// The configuration is invalid for every backend.
    #[error("invalid configuration: {0}")]
    Config(#[from] ConfigError),
    /// The device the backend was given is lost.
    #[error("{backend}: the device is lost")]
    DeviceLost {
        /// The backend.
        backend: Backend,
    },
    /// A call into the SDK failed.
    #[error(transparent)]
    Backend(#[from] BackendFailure),
}

/// Why a frame was not encoded.
#[derive(Clone, Debug, PartialEq, Eq, Error)]
#[non_exhaustive]
pub enum EncodeError {
    /// The device is lost. The encoder is unusable; the pipeline drops it
    /// and makes a new one on a new device.
    #[error("{backend}: the device is lost")]
    DeviceLost {
        /// The backend.
        backend: Backend,
    },
    /// The encoder cannot take this kind of surface.
    #[error("{backend} cannot encode this kind of surface: {kind}")]
    UnsupportedSurface {
        /// The backend.
        backend: Backend,
        /// The kind of surface it was given.
        kind: SurfaceKind,
    },
    /// The frame is not of the size the encoder was made for. A change of size
    /// is a new encoder; the pipeline makes one.
    #[error("{backend} encodes {expected_width}x{expected_height}, the frame is {width}x{height}")]
    FrameSize {
        /// The backend.
        backend: Backend,
        /// The width the encoder was made for.
        expected_width: u32,
        /// The height the encoder was made for.
        expected_height: u32,
        /// The width of the frame.
        width: u32,
        /// The height of the frame.
        height: u32,
    },
    /// A call into the SDK failed. The frame is lost; the encoder may still
    /// work for the next one, which the pipeline asks to be a keyframe.
    #[error(transparent)]
    Backend(#[from] BackendFailure),
}

impl EncodeError {
    /// Whether the device is lost.
    #[must_use]
    pub const fn is_device_lost(&self) -> bool {
        matches!(self, Self::DeviceLost { .. })
    }
}

/// Why an access unit was not decoded.
///
/// Every variant means that the access unit was dropped or decoded with
/// missing references, so the frames after it, up to the next keyframe, would
/// show corruption or nothing. [`recovery`](Self::recovery) says what to do
/// about it.
#[derive(Clone, Debug, PartialEq, Eq, Error)]
#[non_exhaustive]
pub enum DecodeError {
    /// The device is lost.
    #[error("{backend}: the device is lost")]
    DeviceLost {
        /// The backend.
        backend: Backend,
    },
    /// The decoder refused the access unit or reported an error in it: a
    /// corrupt bitstream, a reference that is not there.
    #[error("the access unit could not be decoded: {0}")]
    Corrupt(BackendFailure),
    /// The bitstream is valid but of a kind this decoder does not output:
    /// more than 8 bits per sample, a chroma layout other than 4:2:0.
    #[error("{backend} does not output this stream: {reason}")]
    UnsupportedFormat {
        /// The backend.
        backend: Backend,
        /// What about the stream is not supported.
        reason: &'static str,
    },
    /// The frame is of another codec than the decoder was made for.
    #[error("the frame is {got} but the decoder decodes {expected}")]
    WrongCodec {
        /// The codec of the decoder.
        expected: Codec,
        /// The codec of the frame.
        got: Codec,
    },
    /// The frame is longer than
    /// [`MAX_ENCODED_FRAME_BYTES`](crate::limits::MAX_ENCODED_FRAME_BYTES).
    #[error("an encoded frame of {len} bytes is longer than the limit of {max}")]
    FrameTooLarge {
        /// The length of the frame.
        len: usize,
        /// The limit.
        max: usize,
    },
    /// The decoder was told of a card that draws its pictures
    /// ([`DecoderConfig::card`](crate::config::DecoderConfig::card)) and
    /// cannot leave them there. One that is not told of it decodes the same
    /// stream into memory: nothing is wrong with the backend.
    #[error("the pictures cannot be left on the graphics card: {0}")]
    NotOnTheCard(BackendFailure),
}

/// What the pipeline does after a [`DecodeError`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum DecodeRecovery {
    /// Discard the queued delta frames, ask the sender for a keyframe and
    /// resume with it. The decoder may be kept or made anew.
    RequestKeyframe,
    /// Drop the decoder, make a new one with
    /// [`HardwareDecode::Disabled`](crate::config::HardwareDecode::Disabled)
    /// so that the vendor decoder that lost its device is not tried again,
    /// then ask the sender for a keyframe.
    RecreateWithoutHardware,
    /// Drop the decoder, make a new one without
    /// [`DecoderConfig::card`](crate::config::DecoderConfig::card), for the
    /// rest of the stream, then ask the sender for a keyframe.
    RecreateInMemory,
}

impl DecodeError {
    /// What the pipeline does next.
    #[must_use]
    pub const fn recovery(&self) -> DecodeRecovery {
        match self {
            Self::DeviceLost { .. } => DecodeRecovery::RecreateWithoutHardware,
            Self::NotOnTheCard(_) => DecodeRecovery::RecreateInMemory,
            Self::Corrupt(_)
            | Self::UnsupportedFormat { .. }
            | Self::WrongCodec { .. }
            | Self::FrameTooLarge { .. } => DecodeRecovery::RequestKeyframe,
        }
    }

    /// Whether the device is lost.
    #[must_use]
    pub const fn is_device_lost(&self) -> bool {
        matches!(self, Self::DeviceLost { .. })
    }
}
