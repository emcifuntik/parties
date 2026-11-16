//! The cuvid decoder: pictures in, surfaces on the GPU out.

use core::ffi::c_void;
use core::ptr::{self, NonNull};

use super::parser::{DisplayInfo, PictureParams};
use super::sequence::DisplayArea;
use super::{ChromaFormat, Cuvid};
use crate::codec::Codec;
use crate::cuda::Context;
use crate::error::{Error, Result};
use crate::sys::cuvid as sys;

/// Where a decoder puts its pictures.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SurfaceFormat {
    /// NV12 in the decoder's own surfaces, cropped and scaled by its output
    /// stage and reached by mapping ([`Decoder::map`]).
    Nv12,
    /// NV12 written straight into surfaces the application registers, with
    /// no output stage. Needs a driver with the opaque-output entry points
    /// and is used by the Direct3D 12 path.
    Nv12Opaque,
}

impl SurfaceFormat {
    const fn raw(self) -> sys::cudaVideoSurfaceFormat {
        match self {
            SurfaceFormat::Nv12 => sys::cudaVideoSurfaceFormat_NV12,
            SurfaceFormat::Nv12Opaque => sys::cudaVideoSurfaceFormat_NV12_Opaque,
        }
    }
}

/// How the output stage treats interlaced pictures. Progressive streams
/// (every stream of Parties) are not touched by any of them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Deinterlace {
    /// Fields are woven into a frame: no deinterlacing, and no memory for
    /// it.
    #[default]
    Weave,
    /// Each field is shown on its own, line-doubled.
    Bob,
    /// Motion-adaptive deinterlacing, which keeps neighbouring fields.
    Adaptive,
}

impl Deinterlace {
    const fn raw(self) -> sys::cudaVideoDeinterlaceMode {
        match self {
            Deinterlace::Weave => sys::cudaVideoDeinterlaceMode_Weave,
            Deinterlace::Bob => sys::cudaVideoDeinterlaceMode_Bob,
            Deinterlace::Adaptive => sys::cudaVideoDeinterlaceMode_Adaptive,
        }
    }
}

/// Which engine runs the decoder's output stage (`ulCreationFlags`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum OutputEngine {
    /// The video processor (`cudaVideoCreate_PreferCUVID`): what the SDK
    /// recommends and the C++ uses.
    #[default]
    VideoProcessor,
    /// The driver chooses (`cudaVideoCreate_Default`).
    DriverChooses,
    /// CUDA kernels (`cudaVideoCreate_PreferCUDA`).
    Cuda,
}

impl OutputEngine {
    const fn raw(self) -> u32 {
        (match self {
            OutputEngine::VideoProcessor => sys::cudaVideoCreate_PreferCUVID,
            OutputEngine::DriverChooses => sys::cudaVideoCreate_Default,
            OutputEngine::Cuda => sys::cudaVideoCreate_PreferCUDA,
        }) as u32
    }
}

/// How a decoder is created.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DecoderConfig {
    /// The codec.
    pub codec: Codec,
    /// The width of the coded picture.
    pub coded_width: u32,
    /// The height of the coded picture.
    pub coded_height: u32,
    /// The chroma format of the stream.
    pub chroma: ChromaFormat,
    /// Bits per sample of the stream.
    pub bit_depth: u32,
    /// How many decode surfaces to allocate: at least what the sequence
    /// asks for.
    pub decode_surfaces: u32,
    /// Where the pictures go.
    pub output: SurfaceFormat,
    /// The part of the coded picture the output stage keeps. `None` keeps
    /// all of it. Ignored for opaque output, which has no output stage.
    pub display_area: Option<DisplayArea>,
    /// The width of an output picture.
    pub target_width: u32,
    /// The height of an output picture.
    pub target_height: u32,
    /// How many pictures can be mapped at once. Zero for opaque output.
    pub output_surfaces: u32,
    /// The largest coded width the decoder may be reconfigured to without
    /// being made again; zero for the coded width. The decoder's memory is
    /// sized for it.
    pub max_width: u32,
    /// The largest coded height, as [`max_width`](Self::max_width).
    pub max_height: u32,
    /// What the output stage does with interlaced pictures.
    pub deinterlace: Deinterlace,
    /// Which engine runs the output stage.
    pub engine: OutputEngine,
}

/// A cuvid decoder.
///
/// It lives in a CUDA context, which every method makes current for its
/// own duration.
pub struct Decoder {
    cuvid: Cuvid,
    context: Context,
    raw: NonNull<c_void>,
    config: DecoderConfig,
    /// The surfaces registered for opaque output. Declared after nothing
    /// that uses them: `Drop` destroys the decoder first, then the fields
    /// drop.
    #[cfg(windows)]
    registered: Vec<crate::cuda::interop::VideoArray>,
}

// SAFETY: the decoder handle is not tied to a thread; it needs its CUDA
// context current, which every method arranges, and `&mut self` keeps calls
// from overlapping.
unsafe impl Send for Decoder {}

impl Decoder {
    /// Creates a decoder in `context`.
    pub fn new(cuvid: &Cuvid, context: &Context, config: &DecoderConfig) -> Result<Self> {
        if config.coded_width == 0 || config.coded_height == 0 || config.decode_surfaces == 0 {
            return Err(Error::InvalidArgument(
                "a decoder needs a size and surfaces",
            ));
        }
        if !(8..=16).contains(&config.bit_depth) {
            return Err(Error::InvalidArgument("bit depth"));
        }
        let area = match (config.output, config.display_area) {
            (SurfaceFormat::Nv12, Some(area)) if area.is_set() => {
                let edge = |value: i32| {
                    i16::try_from(value).map_err(|_| Error::InvalidArgument("display area"))
                };
                sys::_CUVIDDECODECREATEINFO__bindgen_ty_1 {
                    left: edge(area.left)?,
                    top: edge(area.top)?,
                    right: edge(area.right)?,
                    bottom: edge(area.bottom)?,
                }
            }
            _ => Default::default(),
        };
        let mut info = sys::CUVIDDECODECREATEINFO {
            ulWidth: config.coded_width,
            ulHeight: config.coded_height,
            ulNumDecodeSurfaces: config.decode_surfaces,
            CodecType: config.codec.cuvid(),
            ChromaFormat: config.chroma.raw(),
            ulCreationFlags: config.engine.raw(),
            bitDepthMinus8: config.bit_depth - 8,
            display_area: area,
            OutputFormat: config.output.raw(),
            DeinterlaceMode: config.deinterlace.raw(),
            ulTargetWidth: config.target_width,
            ulTargetHeight: config.target_height,
            ulNumOutputSurfaces: config.output_surfaces,
            ulMaxWidth: config.max_width,
            ulMaxHeight: config.max_height,
            ..Default::default()
        };
        let _bound = context.bind()?;
        let mut raw: *mut c_void = ptr::null_mut();
        // SAFETY: `info` is initialised and the context is current.
        let code = unsafe { (cuvid.fns().create_decoder)(&mut raw, &mut info) };
        cuvid.check("cuvidCreateDecoder", code)?;
        let raw = NonNull::new(raw).ok_or(Error::InvalidArgument("cuvid returned no decoder"))?;
        Ok(Self {
            cuvid: cuvid.clone(),
            context: context.clone(),
            raw,
            config: *config,
            #[cfg(windows)]
            registered: Vec::new(),
        })
    }

    /// The configuration the decoder was created with.
    #[must_use]
    pub fn config(&self) -> &DecoderConfig {
        &self.config
    }

    /// Decodes one picture into its surface and waits for nothing: the
    /// picture is complete by the time it is mapped.
    pub fn decode(&mut self, picture: &mut PictureParams<'_>) -> Result<()> {
        let _bound = self.context.bind()?;
        // SAFETY: the decoder is live, the context is current, and the
        // parameters are the ones the parser produced for this stream.
        let code =
            unsafe { (self.cuvid.fns().decode_picture)(self.raw.as_ptr(), picture.as_raw()) };
        self.cuvid.check("cuvidDecodePicture", code)
    }

    /// Maps a decoded picture: its NV12 planes in device memory, after the
    /// output stage. The picture is unmapped when the value is dropped.
    ///
    /// Only for [`SurfaceFormat::Nv12`] output.
    pub fn map(&mut self, info: &DisplayInfo) -> Result<MappedFrame<'_>> {
        if self.config.output != SurfaceFormat::Nv12 {
            return Err(Error::InvalidArgument("opaque output is not mapped"));
        }
        if u32::try_from(info.picture_index).is_ok_and(|index| index >= self.config.decode_surfaces)
            || info.picture_index < 0
        {
            return Err(Error::InvalidArgument(
                "picture index outside the decode surfaces",
            ));
        }
        let mut params = sys::CUVIDPROCPARAMS {
            progressive_frame: i32::from(info.progressive_frame),
            top_field_first: i32::from(info.top_field_first),
            ..Default::default()
        };
        let mut device = 0u64;
        let mut pitch = 0u32;
        let code = {
            let _bound = self.context.bind()?;
            // SAFETY: the decoder is live, the context is current, the
            // index is one of its surfaces, and the out-pointers are valid.
            unsafe {
                (self.cuvid.fns().map_video_frame)(
                    self.raw.as_ptr(),
                    info.picture_index,
                    &mut device,
                    &mut pitch,
                    &mut params,
                )
            }
        };
        self.cuvid.check("cuvidMapVideoFrame", code)?;
        Ok(MappedFrame {
            decoder: self,
            device,
            pitch,
        })
    }

    /// Registers the surfaces opaque output writes into, and takes them
    /// over: they are released after the decoder.
    #[cfg(windows)]
    pub(crate) fn register_surfaces(
        &mut self,
        surfaces: Vec<crate::cuda::interop::VideoArray>,
    ) -> Result<()> {
        let Some(register) = self.cuvid.fns().register_decode_surfaces else {
            return Err(Error::Unsupported(
                "the driver has no opaque decode output".into(),
            ));
        };
        let mut arrays: Vec<_> = surfaces.iter().map(|surface| surface.raw()).collect();
        let mut info = sys::CUVIDREGISTERDECODESURFACESINFO {
            ulNumDecodeSurfaces: u32::try_from(arrays.len())
                .map_err(|_| Error::InvalidArgument("too many surfaces"))?,
            pDecodeSurfaces: arrays.as_mut_ptr(),
            ..Default::default()
        };
        let _bound = self.context.bind()?;
        // SAFETY: the decoder is live, the context is current, and `info`
        // names `arrays.len()` live arrays of this context, which `self`
        // keeps alive from here on.
        let code = unsafe { register(self.raw.as_ptr(), &mut info) };
        self.cuvid.check("cuvidRegisterDecodeSurfaces", code)?;
        self.registered = surfaces;
        Ok(())
    }

    /// The registered surface a picture index names.
    #[cfg(windows)]
    pub(crate) fn registered_surface(
        &self,
        picture_index: i32,
    ) -> Option<&crate::cuda::interop::VideoArray> {
        self.registered.get(usize::try_from(picture_index).ok()?)
    }

    /// Queues the decoding of one picture on `stream`, into its registered
    /// surface.
    #[cfg(windows)]
    pub(crate) fn decode_async(
        &mut self,
        picture: &mut PictureParams<'_>,
        stream: &crate::cuda::interop::Stream,
    ) -> Result<()> {
        let Some(decode) = self.cuvid.fns().decode_picture_async else {
            return Err(Error::Unsupported(
                "the driver has no opaque decode output".into(),
            ));
        };
        let _bound = self.context.bind()?;
        // SAFETY: the decoder is live with registered surfaces, the context
        // is current, the parameters come from the parser, and the stream
        // belongs to the same context.
        let code = unsafe { decode(self.raw.as_ptr(), picture.as_raw(), stream.raw()) };
        self.cuvid.check("cuvidDecodePictureAsync", code)
    }
}

impl Drop for Decoder {
    fn drop(&mut self) {
        // Without the context the decoder cannot be destroyed; that only
        // happens when the device is gone, which took the decoder with it.
        if let Ok(_bound) = self.context.bind() {
            // SAFETY: the decoder is live and destroyed once; no frame is
            // mapped (a `MappedFrame` borrows the decoder).
            unsafe { (self.cuvid.fns().destroy_decoder)(self.raw.as_ptr()) };
        }
    }
}

impl core::fmt::Debug for Decoder {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("Decoder")
            .field("config", &self.config)
            .finish_non_exhaustive()
    }
}

/// A decoded picture, mapped: NV12 in device memory.
pub struct MappedFrame<'d> {
    decoder: &'d mut Decoder,
    device: u64,
    pitch: u32,
}

impl MappedFrame<'_> {
    /// The width of the picture, in pixels.
    #[must_use]
    pub fn width(&self) -> u32 {
        self.decoder.config.target_width
    }

    /// The height of the picture, in pixels.
    #[must_use]
    pub fn height(&self) -> u32 {
        self.decoder.config.target_height
    }

    /// Bytes per row of both planes in device memory.
    #[must_use]
    pub fn pitch(&self) -> u32 {
        self.pitch
    }

    /// Bytes per row of the chroma plane that carry samples: the width,
    /// rounded up to a whole pair of U and V.
    #[must_use]
    pub fn chroma_row_bytes(&self) -> usize {
        (self.width() as usize + 1) & !1
    }

    /// The number of rows of the chroma plane.
    #[must_use]
    pub fn chroma_rows(&self) -> usize {
        self.height().div_ceil(2) as usize
    }

    /// The address of the luma plane in device memory.
    #[cfg(windows)]
    pub(crate) fn device_address(&self) -> u64 {
        self.device
    }

    /// Copies the picture to host memory, without padding: `luma` receives
    /// `height` rows of `width` bytes, `chroma`
    /// [`chroma_rows`](MappedFrame::chroma_rows) rows of
    /// [`chroma_row_bytes`](MappedFrame::chroma_row_bytes) bytes.
    ///
    /// This is the one copy of the system-memory path.
    pub fn copy_to_host(&self, luma: &mut [u8], chroma: &mut [u8]) -> Result<()> {
        let width = self.width() as usize;
        let height = self.height() as usize;
        let pitch = self.pitch as usize;
        let context = &self.decoder.context;
        // SAFETY: the mapping holds `height` luma rows at `pitch` bytes
        // each; the copy checks that a row fits the pitch.
        unsafe { context.copy_device_to_host(self.device, pitch, luma, width, height) }?;
        // The chroma plane follows the luma plane, which occupies an even
        // number of rows.
        let chroma_offset = (pitch as u64) * ((self.height() as u64 + 1) & !1);
        // SAFETY: the mapping holds the chroma plane at that offset, half
        // as many rows at the same pitch.
        unsafe {
            context.copy_device_to_host(
                self.device + chroma_offset,
                pitch,
                chroma,
                self.chroma_row_bytes(),
                self.chroma_rows(),
            )
        }
    }
}

impl Drop for MappedFrame<'_> {
    fn drop(&mut self) {
        let decoder = &*self.decoder;
        if let Ok(_bound) = decoder.context.bind() {
            // SAFETY: the decoder is live, the context is current, and
            // `device` is the mapping made by `Decoder::map`, unmapped once.
            unsafe { (decoder.cuvid.fns().unmap_video_frame)(decoder.raw.as_ptr(), self.device) };
        }
    }
}

impl core::fmt::Debug for MappedFrame<'_> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("MappedFrame")
            .field("width", &self.width())
            .field("height", &self.height())
            .field("pitch", &self.pitch)
            .finish()
    }
}
