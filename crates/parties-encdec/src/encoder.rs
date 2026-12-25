//! The encoder interface.
//!
//! In [`VideoEncoder::encode`] the frame carries its timestamp and the
//! bitstream is the return value. A keyframe is asked for by an argument:
//! the pipeline owns the encoder and collects keyframe requests itself. A
//! backend that registers its inputs recognises a texture it has seen by
//! [`NativeHandle::ptr_eq`](crate::frame::NativeHandle::ptr_eq) and keeps
//! the registration itself, within its own named bound.

use crate::codec::{Backend, Codec};
use crate::error::EncodeError;
use crate::frame::{EncodedFrame, GpuFrame};

/// What an encoder turned out to be (`EncoderInfo`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct EncoderInfo {
    /// The backend that encodes.
    pub backend: Backend,
    /// The codec it encodes, which may differ from the preferred one.
    pub codec: Codec,
    /// The width of the encoded picture in pixels.
    pub width: u32,
    /// The height of the encoded picture in pixels.
    pub height: u32,
}

/// A video encoder: frames in, access units out.
///
/// One thread owns an encoder at a time (`Send`, not `Sync`). An encoder
/// never emits B-frames and emits a keyframe only when asked to, at the
/// start, and at the long safety interval of the stream policy.
pub trait VideoEncoder: Send {
    /// Encodes one frame.
    ///
    /// Returns the access unit when one is ready. `Ok(None)` means the
    /// frame was taken and its output comes with a later call: some
    /// backends hold a frame or two. After a hitch of the graphics card
    /// several units are done at once: the oldest is returned, and
    /// [`take_finished`](Self::take_finished) gives the others.
    ///
    /// With `force_keyframe` the frame is encoded as a keyframe with its
    /// parameter sets, for a viewer that joined or lost a frame.
    ///
    /// # Errors
    ///
    /// [`EncodeError::DeviceLost`] when the device is gone: the encoder is
    /// unusable and the pipeline makes a new one. Any other error loses
    /// this frame only; the pipeline forces a keyframe on the next one.
    fn encode(
        &mut self,
        frame: &GpuFrame,
        force_keyframe: bool,
    ) -> Result<Option<EncodedFrame>, EncodeError>;

    /// Takes the oldest access unit that is done, without a new frame and
    /// without waiting. `None`: none is, for now or, from a backend that
    /// gives each unit with its frame, ever.
    ///
    /// The owner calls it until it gives none, before and after each
    /// [`encode`](Self::encode) and whenever it had no frame to encode.
    fn take_finished(&mut self) -> Option<EncodedFrame> {
        None
    }

    /// Asks the graphics card for the units that got done since, on a
    /// backend that does not hear of them by itself;
    /// [`take_finished`](Self::take_finished) gives what it answers.
    ///
    /// For an owner that has no frame to encode: while frames are inside
    /// and none is done, a call may take a frame interval.
    ///
    /// # Errors
    ///
    /// [`EncodeError::DeviceLost`], as [`encode`](Self::encode).
    fn ask_finished(&mut self) -> Result<(), EncodeError> {
        Ok(())
    }

    /// Whether a unit was lost inside, so that the next frame will be a
    /// keyframe whether or not one is asked for. The owner of a source that
    /// stands still gives its picture again then.
    fn owes_keyframe(&self) -> bool {
        false
    }

    /// Changes the target bitrate, in bits per second. The VBV follows the
    /// stream policy of [`crate::rate_control`]. A backend that cannot
    /// apply the change keeps its old rate; it does not fail.
    fn set_bitrate(&mut self, bits_per_second: u32);

    /// Whether [`set_bitrate`](Self::set_bitrate) could not apply the
    /// stream policy fully (a backend whose VBV size is fixed when it is
    /// made) and the encoder should be made anew at the current bitrate.
    /// The owner polls it after `set_bitrate`; a new encoder starts with a
    /// keyframe.
    fn needs_reinit(&self) -> bool {
        false
    }

    /// What the encoder is.
    fn info(&self) -> EncoderInfo;
}
