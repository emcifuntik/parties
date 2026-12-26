//! The frames the pipelines pass around: [`EncodedFrame`] on the compressed
//! side, [`GpuFrame`] on the picture side.
//!
//! # `GpuFrame`
//!
//! A picture is a [`GpuFrame`]: the visible size, a timestamp and a
//! [`Surface`], which says where the pixels live. There is one variant per
//! kind of storage:
//!
//! | Variant | Pixels | Produced by | Consumed by |
//! |---|---|---|---|
//! | [`Surface::D3d11`] | An `ID3D11Texture2D` | Windows capture and scaling | NVENC, AMF and Media Foundation encoders |
//! | `Surface::Card` (Windows) | A texture on the graphics card, shared by handle, of a bounded set (the module `card`) | The hardware decoders (NVDEC, AMF, Media Foundation) on the card that draws | The renderer |
//! | [`Surface::PixelBuffer`] | A `CVPixelBuffer` | Apple capture, VideoToolbox decoders | VideoToolbox encoders, the renderer |
//! | [`Surface::HardwareBuffer`] | An `AHardwareBuffer` of Android | The MediaCodec decoder, when the window draws them | The renderer |
//! | [`Surface::I420`] | Three planes in system memory | Software decoders | The renderer (upload), software encoders |
//! | [`Surface::Nv12`] | Two planes in system memory, in a buffer of a bounded pool | The system-memory paths of the hardware decoders (NVDEC, AMF, Media Foundation) | The renderer (upload) |
//!
//! ## Pictures of the hardware decoders in system memory
//!
//! A hardware decoder that is not on the card that draws copies each picture
//! from the graphics card into memory once (the copy is the driver's, into
//! a buffer of the decoder) and then once more on the CPU into an
//! [`Nv12Frame`]: the layout it decoded in, cropped to the visible size,
//! so that a renderer that takes NV12 copies it without converting. The
//! buffers come from an [`Nv12Pool`] of the decoder, which holds at most
//! [`NV12_POOL_BUFFERS`](crate::limits::NV12_POOL_BUFFERS); a buffer goes
//! back to the pool when the last clone of its frame is dropped, so a
//! running stream allocates nothing per picture.
//!
//! ## Native handles
//!
//! This crate does not name `windows` or `objc2` types in its interface.
//! A native object travels as a [`NativeHandle`]: a reference-counted,
//! type-erased owner. The backend that makes the frame puts its own struct
//! inside (the COM pointers); the consumer that knows that backend takes it
//! out again with [`NativeHandle::downcast_ref`]. Dropping the last clone
//! releases the object.
//!
//! What goes inside each handle is the contract of the backend module that
//! produces it; those modules arrive in later passes (see
//! [`crate::backends`]) and export the payload types under `cfg`.

use core::any::Any;
use core::fmt;
use std::sync::Arc;

use crate::codec::Codec;

mod memory;

pub use self::memory::{FrameError, I420Frame, Nv12Frame, Nv12Pool};

/// One encoded access unit: the output of an encoder, the input of a
/// decoder.
///
/// The bytes are in the format the wire carries: Annex B for H.264 and
/// H.265 (parameter sets in front of every keyframe), a temporal unit of
/// OBUs with size fields for AV1.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EncodedFrame {
    /// The codec of the bytes.
    pub codec: Codec,
    /// Whether the frame is a keyframe: decodable without any earlier
    /// frame.
    pub keyframe: bool,
    /// The timestamp of the picture, copied from [`GpuFrame::timestamp`]
    /// by an encoder and into it by a decoder.
    pub timestamp: i64,
    /// The encoded bytes.
    pub data: Vec<u8>,
}

/// A reference-counted, type-erased owner of a native object (a texture, a
/// pixel buffer, a device). See the [module documentation](self).
#[derive(Clone)]
pub struct NativeHandle(Arc<dyn Any + Send + Sync>);

impl NativeHandle {
    /// Wraps `payload`. It is dropped when the last clone of the handle
    /// is.
    #[must_use]
    pub fn new<T: Any + Send + Sync>(payload: T) -> Self {
        Self(Arc::new(payload))
    }

    /// The payload, if it is a `T`.
    #[must_use]
    pub fn downcast_ref<T: Any>(&self) -> Option<&T> {
        self.0.downcast_ref()
    }

    /// Whether both handles own the same object. An encoder that registers
    /// its input textures (NVENC, AMF) recognises a texture it has seen by
    /// this.
    #[must_use]
    pub fn ptr_eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

impl fmt::Debug for NativeHandle {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("NativeHandle(..)")
    }
}

/// How the pixels of a native surface are laid out.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PixelFormat {
    /// Packed BGRA, 8 bits per channel: what capture delivers.
    Bgra8,
    /// NV12 in one two-plane surface.
    Nv12,
    /// NV12 as two surfaces: an 8-bit luma surface and a two-channel 8-bit
    /// chroma surface, for decoders whose own NV12 layout cannot be shared
    /// as one two-plane texture.
    Nv12Planes,
}

/// The physical size of a native surface and where the visible picture
/// starts in it.
///
/// A decoder surface is as large as the coded picture (1920x1088 for 1080p),
/// so the consumer crops through texture coordinates instead of copying. The
/// visible size is [`GpuFrame::width`] by [`GpuFrame::height`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct SurfaceLayout {
    /// The width of the surface in pixels.
    pub surface_width: u32,
    /// The height of the surface in pixels.
    pub surface_height: u32,
    /// The column of the first visible pixel.
    pub crop_x: u32,
    /// The row of the first visible pixel.
    pub crop_y: u32,
    /// The pixel format.
    pub format: PixelFormat,
}

impl SurfaceLayout {
    /// A surface exactly as large as the picture.
    #[must_use]
    pub const fn uncropped(width: u32, height: u32, format: PixelFormat) -> Self {
        Self {
            surface_width: width,
            surface_height: height,
            crop_x: 0,
            crop_y: 0,
            format,
        }
    }
}

/// A Direct3D 11 texture.
#[derive(Clone, Debug)]
pub struct D3d11Texture {
    /// Owns the `ID3D11Texture2D`.
    pub texture: NativeHandle,
    /// Size, crop and format.
    pub layout: SurfaceLayout,
}

/// A CoreVideo pixel buffer.
#[derive(Clone, Debug)]
pub struct PixelBuffer {
    /// Owns the retained `CVPixelBuffer`.
    pub buffer: NativeHandle,
    /// Size, crop and format.
    pub layout: SurfaceLayout,
}

/// A picture in an `AHardwareBuffer` of Android. Its pixels are in a layout
/// of the graphics card's own, so there is no [`PixelFormat`] to name; the
/// size of the buffer, which may be larger than the picture, is told by the
/// buffer itself.
#[derive(Clone, Debug)]
pub struct HardwareBuffer {
    /// Owns the image the buffer belongs to
    /// (`backends::media_codec::DecodedImage`). The decoder does not write
    /// the buffer again while a clone of it is alive.
    pub image: NativeHandle,
    /// The column of the first visible pixel.
    pub crop_x: u32,
    /// The row of the first visible pixel.
    pub crop_y: u32,
}

/// Where the pixels of a [`GpuFrame`] live. See the
/// [module documentation](self).
#[derive(Clone, Debug)]
#[non_exhaustive]
pub enum Surface {
    /// A Direct3D 11 texture.
    D3d11(D3d11Texture),
    /// A shared texture on the graphics card that draws.
    #[cfg(windows)]
    Card(crate::card::CardPicture),
    /// A CoreVideo pixel buffer.
    PixelBuffer(PixelBuffer),
    /// A hardware buffer of Android.
    HardwareBuffer(HardwareBuffer),
    /// Three planes in system memory.
    I420(I420Frame),
    /// Two planes in system memory, in a buffer of a pool: what the
    /// hardware decoders hand out when they cannot leave it on the card.
    Nv12(Nv12Frame),
}

/// The kind of a [`Surface`], for errors and logs.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SurfaceKind {
    /// [`Surface::D3d11`].
    D3d11,
    /// `Surface::Card`.
    Card,
    /// [`Surface::PixelBuffer`].
    PixelBuffer,
    /// [`Surface::HardwareBuffer`].
    HardwareBuffer,
    /// [`Surface::I420`].
    I420,
    /// [`Surface::Nv12`].
    Nv12,
}

impl SurfaceKind {
    /// Whether the pixels are in system memory, where a renderer reads
    /// them without a device.
    #[must_use]
    pub const fn in_memory(self) -> bool {
        matches!(self, Self::I420 | Self::Nv12)
    }
}

impl Surface {
    /// The kind of the surface.
    #[must_use]
    pub const fn kind(&self) -> SurfaceKind {
        match self {
            Self::D3d11(_) => SurfaceKind::D3d11,
            #[cfg(windows)]
            Self::Card(_) => SurfaceKind::Card,
            Self::PixelBuffer(_) => SurfaceKind::PixelBuffer,
            Self::HardwareBuffer(_) => SurfaceKind::HardwareBuffer,
            Self::I420(_) => SurfaceKind::I420,
            Self::Nv12(_) => SurfaceKind::Nv12,
        }
    }
}

impl fmt::Display for SurfaceKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::D3d11 => "Direct3D 11 texture",
            Self::Card => "shared texture on the graphics card",
            Self::PixelBuffer => "CoreVideo pixel buffer",
            Self::HardwareBuffer => "Android hardware buffer",
            Self::I420 => "I420 frame in memory",
            Self::Nv12 => "NV12 frame in memory",
        })
    }
}

/// One picture: the input of an encoder, the output of a decoder.
#[derive(Clone, Debug)]
pub struct GpuFrame {
    /// The timestamp of the picture. The codecs carry it through unchanged;
    /// the encoders that need a time base (Media Foundation, AMF) read it in
    /// units of 100 ns.
    pub timestamp: i64,
    /// The visible width in pixels.
    pub width: u32,
    /// The visible height in pixels.
    pub height: u32,
    /// Where the pixels live.
    pub surface: Surface,
}

impl GpuFrame {
    /// A frame in system memory.
    #[must_use]
    pub fn from_i420(frame: I420Frame, timestamp: i64) -> Self {
        Self {
            timestamp,
            width: frame.width(),
            height: frame.height(),
            surface: Surface::I420(frame),
        }
    }

    /// The planes, when the frame is in system memory.
    #[must_use]
    pub const fn as_i420(&self) -> Option<&I420Frame> {
        match &self.surface {
            Surface::I420(frame) => Some(frame),
            _ => None,
        }
    }

    /// A frame in system memory as NV12.
    #[must_use]
    pub const fn from_nv12(frame: Nv12Frame, timestamp: i64) -> Self {
        Self {
            timestamp,
            width: frame.width(),
            height: frame.height(),
            surface: Surface::Nv12(frame),
        }
    }

    /// The picture, when it stayed on the graphics card.
    #[cfg(windows)]
    #[must_use]
    pub const fn as_card(&self) -> Option<&crate::card::CardPicture> {
        match &self.surface {
            Surface::Card(picture) => Some(picture),
            _ => None,
        }
    }

    /// The CoreVideo buffer, when the picture is in one.
    #[must_use]
    pub const fn as_pixel_buffer(&self) -> Option<&PixelBuffer> {
        match &self.surface {
            Surface::PixelBuffer(buffer) => Some(buffer),
            _ => None,
        }
    }

    /// The hardware buffer of Android, when the picture is in one.
    #[must_use]
    pub const fn as_hardware_buffer(&self) -> Option<&HardwareBuffer> {
        match &self.surface {
            Surface::HardwareBuffer(buffer) => Some(buffer),
            _ => None,
        }
    }

    /// The planes, when the frame is NV12 in system memory.
    #[must_use]
    pub const fn as_nv12(&self) -> Option<&Nv12Frame> {
        match &self.surface {
            Surface::Nv12(frame) => Some(frame),
            _ => None,
        }
    }
}
