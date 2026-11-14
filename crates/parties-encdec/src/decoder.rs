//! The decoder interface. Port of `encdec/include/encdec/decoder.h`.
//!
//! | C++ `Decoder` | Here |
//! |---|---|
//! | `decode(data, len, timestamp)` returning `bool`, and the `on_decoded` callback | [`VideoDecoder::decode`]: the picture is the return value, the reason of a failure is the error |
//! | `flush()` | [`VideoDecoder::flush`] |
//! | `context_lost()` | [`DecodeError::DeviceLost`] |
//! | `info`, `codec` | [`VideoDecoder::info`] |
//! | `DecodedFrame` | [`GpuFrame`] |
//! | `set_stop_token` | [`StopToken`], taken by the NVDEC decoder only (`NvdecDecoder::set_stop_token` in [`crate::backends::nvidia`]), the one C++ backend that observes it; not in the trait |

use core::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use crate::codec::{Backend, Codec};
use crate::error::DecodeError;
use crate::frame::{EncodedFrame, GpuFrame};

/// What a decoder turned out to be (`DecoderInfo`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct DecoderInfo {
    /// The backend that decodes.
    pub backend: Backend,
    /// The codec it decodes.
    pub codec: Codec,
}

/// A video decoder: access units in, pictures out.
///
/// One thread owns a decoder at a time (`Send`, not `Sync`). A decoder is
/// configured for no delay: the streams have no B-frames, so a picture is
/// available as soon as its access unit is decoded.
pub trait VideoDecoder: Send {
    /// Decodes one access unit.
    ///
    /// Returns the next picture that is ready, oldest first, or `Ok(None)`
    /// when the access unit was consumed without output. `Ok` means the
    /// reference state of the decoder is still trustworthy.
    ///
    /// # Errors
    ///
    /// Any error means the access unit was dropped or decoded with missing
    /// or corrupt references: the frames after it, up to the next
    /// keyframe, would show corruption or nothing.
    /// [`DecodeError::recovery`] says what the caller does: ask the sender
    /// for a keyframe, and after a lost device also make a new decoder
    /// without the vendor GPU decoders.
    fn decode(&mut self, frame: &EncodedFrame) -> Result<Option<GpuFrame>, DecodeError>;

    /// Returns a picture the decoder still holds, oldest first, or
    /// `Ok(None)` when it holds none. Call it until it returns `Ok(None)`.
    ///
    /// # Errors
    ///
    /// As [`decode`](Self::decode).
    fn flush(&mut self) -> Result<Option<GpuFrame>, DecodeError> {
        Ok(None)
    }

    /// What the decoder is.
    fn info(&self) -> DecoderInfo;
}

/// A request to stop decoding, set from another thread (the C++
/// `std::stop_token` of `set_stop_token`): the owner of a decoder that is
/// being torn down asks its decode thread to give up early.
///
/// Clones share the request. A decoder that observes it stops delivering
/// pictures once [`request_stop`](Self::request_stop) was called.
#[derive(Clone, Debug, Default)]
pub struct StopToken(Arc<AtomicBool>);

impl StopToken {
    /// A token whose stop is not requested.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Requests the stop. It cannot be taken back.
    pub fn request_stop(&self) {
        self.0.store(true, Ordering::Release);
    }

    /// Whether the stop was requested.
    #[must_use]
    pub fn stop_requested(&self) -> bool {
        self.0.load(Ordering::Acquire)
    }
}
