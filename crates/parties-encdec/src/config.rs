//! What the caller asks of an encoder or a decoder: the arguments of
//! `create_encoder`, `create_decoder` and `create_software_decoder`
//! (`encdec/include/encdec/factory.h`) as values.

use crate::codec::{Codec, CodecSet};
use crate::error::ConfigError;
use crate::frame::NativeHandle;
use crate::limits::{MAX_FRAME_DIMENSION, MAX_FRAME_PIXELS};

/// The frame rate when the caller gives 0: 30 frames per second. The C++
/// encoders and the rate control (`make_stream_cbr_rate_control`) fall
/// back to the same value.
pub const DEFAULT_FPS: u32 = 30;

/// The bitrate when the caller chooses none, in bits per second: 2 Mbps
/// (`VIDEO_DEFAULT_BITRATE`, the default argument of `create_encoder`).
/// Twin of `parties_media::VIDEO_DEFAULT_BITRATE`.
pub const DEFAULT_BITRATE: u32 = 2_000_000;

/// The safety interval between two keyframes the encoder emits on its own,
/// in milliseconds: 120 s (`VIDEO_KEYFRAME_INTERVAL_MS`). Keyframes are
/// otherwise emitted only when asked for (see [`crate::rate_control`]).
/// Twin of `parties_media::VIDEO_KEYFRAME_INTERVAL_MS`.
pub const KEYFRAME_INTERVAL_MS: u32 = 120_000;

/// The keyframe interval in frames at `fps` frames per second, as the C++
/// encoders compute it: `fps * (VIDEO_KEYFRAME_INTERVAL_MS / 1000)`. A frame
/// rate of 0 is taken as [`DEFAULT_FPS`].
#[must_use]
pub const fn keyframe_interval_frames(fps: u32) -> u32 {
    let fps = if fps == 0 { DEFAULT_FPS } else { fps };
    fps.saturating_mul(KEYFRAME_INTERVAL_MS / 1000)
}

/// What an encoder is made for.
#[derive(Clone, Debug)]
pub struct EncoderConfig {
    /// The width of the encoded picture in pixels.
    pub width: u32,
    /// The height of the encoded picture in pixels.
    pub height: u32,
    /// The width of the frames the encoder will be given, when it differs
    /// from [`width`](Self::width); 0 means the same. Only the backends
    /// that scale on their own (Media Foundation's converter) read it.
    pub input_width: u32,
    /// The height of the frames the encoder will be given; 0 means the
    /// same as [`height`](Self::height).
    pub input_height: u32,
    /// Frames per second; 0 means [`DEFAULT_FPS`].
    pub fps: u32,
    /// The target bitrate in bits per second. The rate control is constant
    /// bitrate with the VBV of [`crate::rate_control`].
    pub bitrate: u32,
    /// The codec to try first in each backend.
    pub preferred_codec: Codec,
    /// The codecs the encoder may fall back to when a backend cannot do the
    /// preferred one. [`CodecSet::ALL`] is the C++ behaviour; a publisher
    /// narrows it to what every viewer in the room can decode
    /// (`docs/rust-rewrite/08-client-design.md` section 5.3).
    pub allowed_codecs: CodecSet,
    /// The device the frames live on: the owner of an `ID3D11Device` for
    /// the Windows encoders, nothing on Apple platforms.
    pub device: Option<NativeHandle>,
}

impl EncoderConfig {
    /// A configuration with the defaults of the C++ `create_encoder`:
    /// input as large as the output, 30 frames per second, 2 Mbps, AV1
    /// preferred with every codec allowed, no device.
    #[must_use]
    pub const fn new(width: u32, height: u32) -> Self {
        Self {
            width,
            height,
            input_width: 0,
            input_height: 0,
            fps: DEFAULT_FPS,
            bitrate: DEFAULT_BITRATE,
            preferred_codec: Codec::Av1,
            allowed_codecs: CodecSet::ALL,
            device: None,
        }
    }

    /// The configuration as the backends see it, the way `create_encoder`
    /// prepares it: both sides rounded up to an even number (NV12 needs
    /// that), the input size filled in from the output size when it was 0,
    /// and 0 frames per second replaced by [`DEFAULT_FPS`].
    ///
    /// # Errors
    ///
    /// [`ConfigError::Size`] when a side is 0 or the frame is larger than
    /// the bounds of the crate; [`ConfigError::PreferredNotAllowed`] when
    /// the preferred codec is not in the allowed set.
    pub fn normalized(&self) -> Result<Self, ConfigError> {
        check_size(self.width, self.height)?;
        if !self.allowed_codecs.contains(self.preferred_codec) {
            return Err(ConfigError::PreferredNotAllowed(self.preferred_codec));
        }
        let width = even_dimension(self.width);
        let height = even_dimension(self.height);
        Ok(Self {
            width,
            height,
            input_width: if self.input_width == 0 {
                width
            } else {
                self.input_width
            },
            input_height: if self.input_height == 0 {
                height
            } else {
                self.input_height
            },
            fps: if self.fps == 0 { DEFAULT_FPS } else { self.fps },
            ..self.clone()
        })
    }
}

/// Whether the vendor GPU decoders may be used.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
pub enum HardwareDecode {
    /// The full chain of `create_decoder`.
    #[default]
    Allowed,
    /// The chain of `create_software_decoder`: the vendor GPU decoders
    /// (NVDEC, AMF) are skipped. Used after a device loss, so that the
    /// decoder that just failed is not made again. The decoders of the
    /// operating system and the software decoders remain.
    Disabled,
}

/// What a decoder is made for.
#[derive(Clone, Debug)]
pub struct DecoderConfig {
    /// The codec of the stream.
    pub codec: Codec,
    /// The width the sender announced, in pixels; 0 when unknown. A
    /// decoder follows the size in the bitstream; this is a hint for the
    /// backends that must size something up front.
    pub width: u32,
    /// The height the sender announced, in pixels; 0 when unknown.
    pub height: u32,
    /// Whether the vendor GPU decoders may be used.
    pub hardware: HardwareDecode,
    /// The graphics card that draws the pictures, when it takes them where
    /// they are: a decoder on the same card then leaves them there
    /// (`Surface::Card`). Without it, and on another card, the hardware
    /// decoders copy them into system memory.
    pub card: Option<DrawingCard>,
}

/// The graphics card a renderer draws with, and what it draws from there.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct DrawingCard {
    /// The adapter's `LUID` as one number: the high part above the low.
    pub adapter: u64,
    /// Whether one NV12 texture is drawn where it is. Luma and chroma in a
    /// texture each always are.
    pub nv12: bool,
}

impl DrawingCard {
    /// The card with this `LUID`, given as its low and its high part.
    #[must_use]
    pub const fn new((low, high): (u32, i32), nv12: bool) -> Self {
        Self {
            adapter: ((high.cast_unsigned() as u64) << 32) | low as u64,
            nv12,
        }
    }
}

impl DecoderConfig {
    /// A configuration for `codec` with the defaults of the C++
    /// `create_decoder`: unknown size, hardware allowed, pictures in memory.
    #[must_use]
    pub const fn new(codec: Codec) -> Self {
        Self {
            codec,
            width: 0,
            height: 0,
            hardware: HardwareDecode::Allowed,
            card: None,
        }
    }

    /// Checks the announced size: 0 by 0 (unknown) or within the bounds of
    /// the crate.
    ///
    /// # Errors
    ///
    /// [`ConfigError::Size`] otherwise.
    pub fn validate(&self) -> Result<(), ConfigError> {
        if self.width == 0 && self.height == 0 {
            return Ok(());
        }
        check_size(self.width, self.height)
    }
}

/// `value` rounded up to an even number, as `create_encoder` does for NV12
/// (`(width + 1) & ~1u`). `u32::MAX` stays odd-free by saturating to
/// `u32::MAX - 1`, where the C++ wraps to 0.
#[must_use]
pub const fn even_dimension(value: u32) -> u32 {
    if value == u32::MAX {
        u32::MAX - 1
    } else {
        (value + 1) & !1
    }
}

/// Checks a frame size against the bounds of the crate.
fn check_size(width: u32, height: u32) -> Result<(), ConfigError> {
    let within = width != 0
        && height != 0
        && width <= MAX_FRAME_DIMENSION
        && height <= MAX_FRAME_DIMENSION
        && u64::from(width) * u64::from(height) <= u64::from(MAX_FRAME_PIXELS);
    if within {
        Ok(())
    } else {
        Err(ConfigError::Size { width, height })
    }
}
