//! The encoder interface. Port of `encdec/include/encdec/encoder.h`.
//!
//! | C++ `Encoder` | Here |
//! |---|---|
//! | `encode(ID3D11Texture2D*, timestamp_100ns)` and the `on_encoded` callback | [`VideoEncoder::encode`]: the frame carries its timestamp, the bitstream is the return value |
//! | `force_keyframe()`, callable from any thread | The `force_keyframe` argument: the pipeline owns the encoder and collects keyframe requests itself |
//! | `set_bitrate` | [`VideoEncoder::set_bitrate`] |
//! | `needs_reinit` | [`VideoEncoder::needs_reinit`] |
//! | `info`, `codec`, `width`, `height` | [`VideoEncoder::info`] |
//! | `supports_registered_input`, `register_input`, `unregister_inputs`, `encode_registered` | Not in the interface: a backend that registers its inputs recognises a texture it has seen by [`NativeHandle::ptr_eq`](crate::frame::NativeHandle::ptr_eq) and keeps the registration itself, within its own named bound |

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
    /// backends hold a frame or two.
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
