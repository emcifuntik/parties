//! NVDEC: hardware decoding through the cuvid parser and decoder.
//!
//! ```text
//! Cuvid::load(&cuda)                    the library
//!   ├─ decode_capabilities(..)          what can this GPU decode?
//!   ├─ D3d12Decoder::new(..)            frames as Direct3D 12 textures, no host copy
//!   ├─ HostDecoder::new(..)             frames as NV12 in system memory (fallback)
//!   └─ Parser + Decoder                 the two SDK objects, to build another path on
//! ```
//!
//! The [`Parser`] splits a bitstream into pictures and calls back
//! ([`ParserEvents`]): a sequence starts, a picture is ready to decode, a
//! picture is ready to show. The [`Decoder`] decodes pictures into surfaces
//! on the GPU. [`HostDecoder`] and [`D3d12Decoder`] connect the two the way
//! the C++ decoder of Parties does, with its sequence policy
//! ([`sequence`]).

#[cfg(windows)]
mod d3d12;
mod decoder;
mod host;
mod parser;
pub mod sequence;

use std::sync::Arc;

#[cfg(windows)]
pub use d3d12::{
    D3d12Decoder, D3d12Frame, D3d12Options, D3d12Planes, MAX_PRESENTATION_SURFACES, OutputPath,
};
pub use decoder::{Decoder, DecoderConfig, Deinterlace, MappedFrame, OutputEngine, SurfaceFormat};
pub use host::{DecodeStats, HostDecoder, HostFrame, HostOptions};
pub use parser::{
    DisplayInfo, PacketFlags, Parser, ParserEvents, ParserOptions, PictureParams, VideoFormat,
};

use crate::codec::Codec;
use crate::cuda::{Context, Cuda};
use crate::error::{Error, Result};
use crate::library::{CUVID_LIBRARY, FnOf, Library, fn_table};
use crate::sys::cuvid as sys;

fn_table! {
    /// The entry points of the decoder library. The last two belong to the
    /// opaque-output path, which only newer drivers have.
    pub(crate) struct CuvidFns {
        get_decoder_caps: FnOf<sys::PFN_cuvidGetDecoderCaps> = c"cuvidGetDecoderCaps",
        create_decoder: FnOf<sys::PFN_cuvidCreateDecoder> = c"cuvidCreateDecoder",
        destroy_decoder: FnOf<sys::PFN_cuvidDestroyDecoder> = c"cuvidDestroyDecoder",
        decode_picture: FnOf<sys::PFN_cuvidDecodePicture> = c"cuvidDecodePicture",
        map_video_frame: FnOf<sys::PFN_cuvidMapVideoFrame64> = c"cuvidMapVideoFrame64",
        unmap_video_frame: FnOf<sys::PFN_cuvidUnmapVideoFrame64> = c"cuvidUnmapVideoFrame64",
        create_video_parser: FnOf<sys::PFN_cuvidCreateVideoParser> = c"cuvidCreateVideoParser",
        parse_video_data: FnOf<sys::PFN_cuvidParseVideoData> = c"cuvidParseVideoData",
        destroy_video_parser: FnOf<sys::PFN_cuvidDestroyVideoParser> = c"cuvidDestroyVideoParser",
        ? register_decode_surfaces: FnOf<sys::PFN_cuvidRegisterDecodeSurfaces> = c"cuvidRegisterDecodeSurfaces",
        ? decode_picture_async: FnOf<sys::PFN_cuvidDecodePictureAsync> = c"cuvidDecodePictureAsync",
    }
}

pub(crate) struct CuvidLib {
    pub(crate) fns: CuvidFns,
    // Declared last: the table above points into the module.
    _library: Library,
}

/// The cuvid library, loaded.
///
/// Cheap to clone. The library stays loaded while a clone, or anything
/// created through one, is alive.
#[derive(Clone)]
pub struct Cuvid {
    lib: Arc<CuvidLib>,
    cuda: Cuda,
}

impl core::fmt::Debug for Cuvid {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("Cuvid")
            .field("opaque_output", &self.has_opaque_output())
            .finish_non_exhaustive()
    }
}

/// How the chroma planes are subsampled.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ChromaFormat {
    /// No chroma.
    Monochrome,
    /// Half the width and half the height.
    Yuv420,
    /// Half the width.
    Yuv422,
    /// Full resolution.
    Yuv444,
}

impl ChromaFormat {
    /// The subsampled formats and the full-resolution one, the ones a
    /// capability query is worth asking for.
    pub const ALL: [ChromaFormat; 3] = [
        ChromaFormat::Yuv420,
        ChromaFormat::Yuv422,
        ChromaFormat::Yuv444,
    ];

    pub(crate) const fn raw(self) -> sys::cudaVideoChromaFormat {
        match self {
            ChromaFormat::Monochrome => sys::cudaVideoChromaFormat_Monochrome,
            ChromaFormat::Yuv420 => sys::cudaVideoChromaFormat_420,
            ChromaFormat::Yuv422 => sys::cudaVideoChromaFormat_422,
            ChromaFormat::Yuv444 => sys::cudaVideoChromaFormat_444,
        }
    }

    pub(crate) const fn from_raw(raw: sys::cudaVideoChromaFormat) -> Option<Self> {
        Some(match raw {
            sys::cudaVideoChromaFormat_Monochrome => ChromaFormat::Monochrome,
            sys::cudaVideoChromaFormat_420 => ChromaFormat::Yuv420,
            sys::cudaVideoChromaFormat_422 => ChromaFormat::Yuv422,
            sys::cudaVideoChromaFormat_444 => ChromaFormat::Yuv444,
            _ => return None,
        })
    }
}

/// What the GPU decodes for one codec, chroma format and bit depth.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DecodeCapabilities {
    /// The codec.
    pub codec: Codec,
    /// The chroma format.
    pub chroma: ChromaFormat,
    /// Bits per sample.
    pub bit_depth: u32,
    /// Whether the GPU decodes this combination at all. The other fields
    /// mean nothing when it does not.
    pub supported: bool,
    /// The smallest coded width.
    pub min_width: u32,
    /// The smallest coded height.
    pub min_height: u32,
    /// The largest coded width.
    pub max_width: u32,
    /// The largest coded height.
    pub max_height: u32,
    /// The largest picture, in macroblocks of 16 x 16 pixels.
    pub max_macroblocks: u32,
    /// The output formats, as a mask with one bit per
    /// `sys::cuvid::cudaVideoSurfaceFormat` value.
    pub output_format_mask: u32,
    /// How many decoder engines the GPU has.
    pub decoder_engines: u32,
}

impl DecodeCapabilities {
    /// Whether the decoder can write into surfaces the application
    /// registers (the opaque NV12 output the Direct3D 12 path uses).
    #[must_use]
    pub fn opaque_nv12_output(&self) -> bool {
        self.output_format_mask & (1 << sys::cudaVideoSurfaceFormat_NV12_Opaque) != 0
    }
}

impl Cuvid {
    /// Loads `nvcuvid.dll`.
    ///
    /// # Errors
    ///
    /// [`Error::NotAvailable`] when the library is not installed or lacks
    /// an entry point the crate needs.
    pub fn load(cuda: &Cuda) -> Result<Self> {
        let library = Library::open(CUVID_LIBRARY)?;
        // SAFETY: the library is cuvid, whose interface `CuvidFns`
        // describes.
        let fns = unsafe { CuvidFns::load(&library) }?;
        Ok(Self {
            lib: Arc::new(CuvidLib {
                fns,
                _library: library,
            }),
            cuda: cuda.clone(),
        })
    }

    /// The CUDA driver the library was loaded for.
    #[must_use]
    pub fn cuda(&self) -> &Cuda {
        &self.cuda
    }

    /// Whether the library has the entry points of the opaque-output path.
    /// Whether the GPU supports that output for a codec is a capability
    /// ([`DecodeCapabilities::opaque_nv12_output`]).
    #[must_use]
    pub fn has_opaque_output(&self) -> bool {
        self.lib.fns.register_decode_surfaces.is_some()
            && self.lib.fns.decode_picture_async.is_some()
    }

    pub(crate) fn fns(&self) -> &CuvidFns {
        &self.lib.fns
    }

    /// `Ok` for success, the error of `call` otherwise.
    pub(crate) fn check(&self, call: &'static str, code: i32) -> Result<()> {
        self.cuda.lib().check(call, code)
    }

    /// What the GPU of `context` decodes for one combination.
    pub fn decode_capabilities(
        &self,
        context: &Context,
        codec: Codec,
        chroma: ChromaFormat,
        bit_depth: u32,
    ) -> Result<DecodeCapabilities> {
        if !(8..=16).contains(&bit_depth) {
            return Err(Error::InvalidArgument("bit depth"));
        }
        let _bound = context.bind()?;
        let mut caps = sys::CUVIDDECODECAPS {
            eCodecType: codec.cuvid(),
            eChromaFormat: chroma.raw(),
            nBitDepthMinus8: bit_depth - 8,
            ..Default::default()
        };
        // SAFETY: `caps` is a valid structure and the context is current.
        let code = unsafe { (self.lib.fns.get_decoder_caps)(&mut caps) };
        self.check("cuvidGetDecoderCaps", code)?;
        Ok(DecodeCapabilities {
            codec,
            chroma,
            bit_depth,
            supported: caps.bIsSupported != 0,
            min_width: u32::from(caps.nMinWidth),
            min_height: u32::from(caps.nMinHeight),
            max_width: caps.nMaxWidth,
            max_height: caps.nMaxHeight,
            max_macroblocks: caps.nMaxMBCount,
            output_format_mask: u32::from(caps.nOutputFormatMask),
            decoder_engines: u32::from(caps.nNumNVDECs),
        })
    }

    /// What the GPU of `context` decodes: every codec of this crate, in
    /// 4:2:0, 4:2:2 and 4:4:4, at 8, 10 and 12 bits. Combinations the GPU
    /// does not decode are left out.
    pub fn all_decode_capabilities(&self, context: &Context) -> Result<Vec<DecodeCapabilities>> {
        let mut all = Vec::new();
        for codec in Codec::ALL {
            for chroma in ChromaFormat::ALL {
                for bit_depth in [8, 10, 12] {
                    let caps = self.decode_capabilities(context, codec, chroma, bit_depth)?;
                    if caps.supported {
                        all.push(caps);
                    }
                }
            }
        }
        Ok(all)
    }
}
