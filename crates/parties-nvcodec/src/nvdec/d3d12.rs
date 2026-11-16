//! Decoding into Direct3D 12 textures: the frame never leaves the GPU.
//!
//! This is the interop path of the C++ decoder
//! (`encdec/src/nvidia/nvdec_decoder.cpp`). The decoder runs in a CUDA
//! context on the renderer's adapter. Its output reaches the renderer
//! through textures that Direct3D 12 created and CUDA imported, and through
//! a Direct3D 12 fence that CUDA signals when a texture is complete. Two
//! ways of filling the textures exist, and the driver decides which is
//! used:
//!
//! | [`OutputPath`] | Decoder output | What the renderer gets |
//! |---|---|---|
//! | `OpaqueNv12` | Straight into CUDA arrays registered with the decoder (newer drivers) | A luma texture (`R8`) and a chroma texture (`R8G8`) of the coded size, copied plane by plane on the GPU |
//! | `Rgba` | The decoder's own surface, mapped | One `R8G8B8A8` texture of the visible size, converted by a CUDA kernel |
//!
//! The textures the renderer samples are never the ones the decoder
//! predicts from. Decoding therefore does not wait for the renderer: when
//! every output texture is still held, the frame is decoded and not shown
//! ([`DecodeStats::frames_skipped`]), and showing resumes with the next
//! free texture, without a keyframe.
//!
//! The copy between the decoder's surface and the texture is a copy on the
//! GPU, not to host memory. It is the "single GPU-side copy" that
//! `docs/rust-rewrite/10-migration-plan.md` (risk R-04) accepts: the
//! decoder's surfaces have a layout private to the driver, which Direct3D
//! cannot sample.

use core::ffi::{CStr, c_void};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use windows::Win32::Graphics::Direct3D12::{ID3D12Device, ID3D12Fence, ID3D12Resource};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_FORMAT_R8_UNORM, DXGI_FORMAT_R8G8_UNORM, DXGI_FORMAT_R8G8B8A8_UNORM,
};

use super::decoder::{Decoder, DecoderConfig, Deinterlace, OutputEngine, SurfaceFormat};
use super::host::{DecodeStats, check_sequence};
use super::parser::{
    DisplayInfo, PacketFlags, Parser, ParserEvents, ParserOptions, PictureParams, VideoFormat,
};
use super::sequence::{SequenceFormat, SequenceState, can_reuse_decoder};
use super::{ChromaFormat, Cuvid, DecodeCapabilities};
use crate::codec::Codec;
use crate::cuda::Context;
use crate::cuda::interop::{
    ImportedFence, ImportedTexture, Kernel, Stream, SurfaceObject, VideoArray,
};
use crate::error::{Error, Result};

/// The most output textures a decoder can be asked for.
pub const MAX_PRESENTATION_SURFACES: u32 = 32;

/// The conversion kernel of the `Rgba` path, compiled from
/// `kernel/nv12_to_rgba.cu` (BT.601, limited range, to 8-bit RGBA).
const KERNEL_PTX: &CStr = {
    const TEXT: &str = concat!(include_str!("kernel/nv12_to_rgba.ptx"), "\0");
    match CStr::from_bytes_with_nul(TEXT.as_bytes()) {
        Ok(text) => text,
        Err(_) => panic!("the PTX text contains a NUL byte"),
    }
};
const KERNEL_NAME: &CStr = c"parties_nv12_to_rgba";

/// How a [`D3d12Decoder`] is set up.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct D3d12Options {
    /// How many output textures exist, which is how many frames the
    /// consumer can hold at once. Between 1 and
    /// [`MAX_PRESENTATION_SURFACES`].
    pub presentation_surfaces: u32,
    /// Whether the opaque path is used when the driver has it. Turning it
    /// off forces the `Rgba` path, which is what older drivers get.
    pub allow_opaque: bool,
}

impl Default for D3d12Options {
    /// Four output textures, and the opaque path when it exists.
    fn default() -> Self {
        Self {
            presentation_surfaces: 4,
            allow_opaque: true,
        }
    }
}

/// Which of the two ways of filling the output textures is in use.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum OutputPath {
    /// Opaque decoder output, copied plane by plane: NV12 in two textures.
    OpaqueNv12,
    /// Mapped decoder output, converted by a kernel: one RGBA texture.
    Rgba,
}

/// The textures of a frame.
#[derive(Debug, Clone, Copy)]
pub enum D3d12Planes<'a> {
    /// NV12 in two textures.
    Nv12 {
        /// `DXGI_FORMAT_R8_UNORM`, the size of the coded picture.
        luma: &'a ID3D12Resource,
        /// `DXGI_FORMAT_R8G8_UNORM`, half that size: U in red, V in green.
        chroma: &'a ID3D12Resource,
    },
    /// `DXGI_FORMAT_R8G8B8A8_UNORM`, the size of the visible picture.
    Rgba(&'a ID3D12Resource),
}

/// The stream every decode, copy and signal is ordered on, and the fence it
/// signals.
struct Timeline {
    stream: Stream,
    fence: ImportedFence,
}

enum SlotTextures {
    Nv12 {
        luma: ImportedTexture,
        chroma: ImportedTexture,
    },
    Rgba {
        // Declared before the texture it writes, and so dropped first.
        surface: SurfaceObject,
        texture: ImportedTexture,
    },
}

struct Slot {
    in_use: AtomicBool,
    textures: SlotTextures,
}

/// The output textures of one sequence. Shared by the decoder and by every
/// frame that is out, so it lives until the last of them is gone, even when
/// the decoder has moved on to a new size or has been dropped.
struct Pool {
    slots: Vec<Slot>,
    timeline: Arc<Timeline>,
}

impl Pool {
    fn acquire(self: &Arc<Self>) -> Option<Lease> {
        self.slots
            .iter()
            .position(|slot| {
                slot.in_use
                    .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
                    .is_ok()
            })
            .map(|slot| Lease {
                pool: self.clone(),
                slot,
            })
    }
}

impl Drop for Pool {
    fn drop(&mut self) {
        // Work that writes these textures may still be queued. Let it run
        // before they are released. If the device is gone this fails, and
        // so does everything that could have written them.
        let _ = self.timeline.stream.synchronize();
    }
}

/// One output texture, taken. It returns to the pool when dropped.
struct Lease {
    pool: Arc<Pool>,
    slot: usize,
}

impl Lease {
    fn textures(&self) -> &SlotTextures {
        &self.pool.slots[self.slot].textures
    }
}

impl Drop for Lease {
    fn drop(&mut self) {
        self.pool.slots[self.slot]
            .in_use
            .store(false, Ordering::Release);
    }
}

/// A decoded frame in Direct3D 12 textures.
///
/// Before sampling the textures, wait for [`fence`](D3d12Frame::fence) to
/// reach [`fence_value`](D3d12Frame::fence_value) (for example with
/// `ID3D12CommandQueue::Wait`): the decoder fills them asynchronously. Keep
/// the frame until the GPU work that reads the textures has completed;
/// dropping it hands the textures back to the decoder, which will overwrite
/// them. The textures are in the `COMMON` state and allow simultaneous
/// access.
pub struct D3d12Frame {
    /// The width of the visible picture.
    pub width: u32,
    /// The height of the visible picture.
    pub height: u32,
    /// The timestamp of the packet the picture came in.
    pub timestamp: i64,
    /// The width of the luma or RGBA texture. With NV12 this is the coded
    /// width, which can be larger than the visible one.
    pub texture_width: u32,
    /// The height of the luma or RGBA texture.
    pub texture_height: u32,
    /// Where the visible picture starts in the texture, horizontally.
    pub crop_x: u32,
    /// Where the visible picture starts in the texture, vertically.
    pub crop_y: u32,
    /// The value the fence reaches when the textures are complete.
    pub fence_value: u64,
    lease: Lease,
}

impl D3d12Frame {
    /// The textures.
    #[must_use]
    pub fn planes(&self) -> D3d12Planes<'_> {
        match self.lease.textures() {
            SlotTextures::Nv12 { luma, chroma } => D3d12Planes::Nv12 {
                luma: luma.resource(),
                chroma: chroma.resource(),
            },
            SlotTextures::Rgba { texture, .. } => D3d12Planes::Rgba(texture.resource()),
        }
    }

    /// The fence the decoder signals.
    #[must_use]
    pub fn fence(&self) -> &ID3D12Fence {
        self.lease.pool.timeline.fence.fence()
    }
}

impl core::fmt::Debug for D3d12Frame {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("D3d12Frame")
            .field("width", &self.width)
            .field("height", &self.height)
            .field("timestamp", &self.timestamp)
            .field("fence_value", &self.fence_value)
            .finish_non_exhaustive()
    }
}

struct State {
    cuvid: Cuvid,
    context: Context,
    device: ID3D12Device,
    codec: Codec,
    capabilities: DecodeCapabilities,
    options: D3d12Options,
    sequence: SequenceState,
    path: Option<OutputPath>,
    opaque_refusal: Option<Error>,
    next_fence_value: u64,
    stats: DecodeStats,
    kernel: Option<Kernel>,
    decoder: Option<Decoder>,
    pool: Option<Arc<Pool>>,
    timeline: Arc<Timeline>,
}

/// A decoder that delivers frames as Direct3D 12 textures.
pub struct D3d12Decoder {
    // Dropped before the decoder it feeds, as the C++ does.
    parser: Parser,
    state: State,
}

impl D3d12Decoder {
    /// Creates a decoder for `codec` whose frames are textures of `device`.
    ///
    /// The decoder creates its own CUDA context on the adapter of `device`.
    ///
    /// # Errors
    ///
    /// [`Error::Unsupported`] when no CUDA device is that adapter or the
    /// GPU does not decode the codec in 4:2:0 at 8 bits, and
    /// [`Error::NotAvailable`] when the driver has no interop with
    /// Direct3D 12. [`HostDecoder`](super::HostDecoder) is the fallback.
    pub fn new(
        cuvid: &Cuvid,
        device: &ID3D12Device,
        codec: Codec,
        options: D3d12Options,
    ) -> Result<Self> {
        if !(1..=MAX_PRESENTATION_SURFACES).contains(&options.presentation_surfaces) {
            return Err(Error::InvalidArgument("presentation_surfaces"));
        }
        // SAFETY: a plain getter on a live device.
        let luid = unsafe { device.GetAdapterLuid() };
        let mut adapter = [0u8; 8];
        adapter[..4].copy_from_slice(&luid.LowPart.to_le_bytes());
        adapter[4..].copy_from_slice(&luid.HighPart.to_le_bytes());
        let cuda_device = cuvid.cuda().device_for_adapter(adapter)?.ok_or_else(|| {
            Error::Unsupported("no CUDA device is the adapter of this Direct3D 12 device".into())
        })?;
        let context = cuvid.cuda().create_context(&cuda_device)?;
        let capabilities = cuvid.decode_capabilities(&context, codec, ChromaFormat::Yuv420, 8)?;
        if !capabilities.supported {
            return Err(Error::Unsupported(format!(
                "this GPU does not decode {codec}"
            )));
        }
        let timeline = Arc::new(Timeline {
            stream: Stream::new(&context)?,
            fence: ImportedFence::new(&context, device)?,
        });
        let parser = Parser::new(cuvid, codec, ParserOptions::default())?;
        Ok(Self {
            parser,
            state: State {
                cuvid: cuvid.clone(),
                context,
                device: device.clone(),
                codec,
                capabilities,
                options,
                sequence: SequenceState::default(),
                path: None,
                opaque_refusal: None,
                next_fence_value: 0,
                stats: DecodeStats::default(),
                kernel: None,
                decoder: None,
                pool: None,
                timeline,
            },
        })
    }

    /// Decodes one access unit. `on_frame` is called for every frame that
    /// becomes ready, before the call returns.
    ///
    /// A frame is not delivered when every output texture is still held by
    /// frames handed out earlier; decoding continues regardless.
    ///
    /// # Errors
    ///
    /// On any error the chain of reference pictures is broken: drop what
    /// follows up to the next keyframe, and ask the sender for one.
    /// [`Error::is_device_lost`] tells when the decoder itself has to be
    /// created again.
    pub fn decode(
        &mut self,
        access_unit: &[u8],
        timestamp: i64,
        mut on_frame: impl FnMut(D3d12Frame),
    ) -> Result<()> {
        let context = self.state.context.clone();
        let _bound = context.bind()?;
        let mut handler = Handler {
            state: &mut self.state,
            on_frame: &mut on_frame,
        };
        let flags = PacketFlags {
            end_of_picture: true,
            discontinuity: false,
        };
        self.parser
            .parse(access_unit, timestamp, flags, &mut handler)
    }

    /// Delivers the frames the parser still holds, at the end of a stream.
    pub fn flush(&mut self, mut on_frame: impl FnMut(D3d12Frame)) -> Result<()> {
        let context = self.state.context.clone();
        let _bound = context.bind()?;
        let mut handler = Handler {
            state: &mut self.state,
            on_frame: &mut on_frame,
        };
        self.parser.flush(&mut handler)
    }

    /// The codec the decoder was created for.
    #[must_use]
    pub fn codec(&self) -> Codec {
        self.state.codec
    }

    /// Which path fills the output textures; `None` before the first
    /// sequence.
    #[must_use]
    pub fn output_path(&self) -> Option<OutputPath> {
        self.state.path
    }

    /// Why the opaque path was not taken for the current sequence, when it
    /// was tried and the driver refused it.
    #[must_use]
    pub fn opaque_refusal(&self) -> Option<&Error> {
        self.state.opaque_refusal.as_ref()
    }

    /// The counters of the decoder.
    #[must_use]
    pub fn stats(&self) -> DecodeStats {
        self.state.stats
    }
}

impl Drop for D3d12Decoder {
    fn drop(&mut self) {
        // Decodes and copies may still be queued. They use the decoder's
        // surfaces, so they run to the end before the decoder goes.
        let _ = self.state.timeline.stream.synchronize();
        self.state.decoder = None;
    }
}

impl core::fmt::Debug for D3d12Decoder {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("D3d12Decoder")
            .field("codec", &self.state.codec)
            .field("path", &self.state.path)
            .field("sequence", &self.state.sequence)
            .finish_non_exhaustive()
    }
}

struct Handler<'a> {
    state: &'a mut State,
    on_frame: &'a mut dyn FnMut(D3d12Frame),
}

impl State {
    /// The decoder and the textures of the opaque path.
    fn build_opaque(&self, sequence: &SequenceFormat) -> Result<(Decoder, Arc<Pool>, u32)> {
        let surfaces = sequence.opaque_surfaces();
        // No output stage: the decoder writes the coded picture as it is,
        // and the consumer crops through its texture coordinates.
        let config = DecoderConfig {
            codec: self.codec,
            coded_width: sequence.coded_width,
            coded_height: sequence.coded_height,
            chroma: ChromaFormat::Yuv420,
            bit_depth: 8,
            decode_surfaces: surfaces,
            output: SurfaceFormat::Nv12Opaque,
            display_area: None,
            target_width: sequence.coded_width,
            target_height: sequence.coded_height,
            output_surfaces: 0,
            max_width: 0,
            max_height: 0,
            deinterlace: Deinterlace::Weave,
            engine: OutputEngine::VideoProcessor,
        };
        let mut decoder = Decoder::new(&self.cuvid, &self.context, &config)?;
        let arrays = (0..surfaces)
            .map(|_| VideoArray::new(&self.context, sequence.coded_width, sequence.coded_height))
            .collect::<Result<Vec<_>>>()?;
        decoder.register_surfaces(arrays)?;

        let slots = (0..self.options.presentation_surfaces)
            .map(|_| {
                Ok(Slot {
                    in_use: AtomicBool::new(false),
                    textures: SlotTextures::Nv12 {
                        luma: ImportedTexture::new(
                            &self.context,
                            &self.device,
                            sequence.coded_width,
                            sequence.coded_height,
                            DXGI_FORMAT_R8_UNORM,
                            1,
                            false,
                        )?,
                        chroma: ImportedTexture::new(
                            &self.context,
                            &self.device,
                            sequence.coded_width.div_ceil(2),
                            sequence.coded_height.div_ceil(2),
                            DXGI_FORMAT_R8G8_UNORM,
                            2,
                            false,
                        )?,
                    },
                })
            })
            .collect::<Result<Vec<_>>>()?;
        Ok((
            decoder,
            Arc::new(Pool {
                slots,
                timeline: self.timeline.clone(),
            }),
            surfaces,
        ))
    }

    /// The decoder and the textures of the conversion path.
    fn build_rgba(
        &mut self,
        format: &VideoFormat,
        sequence: &SequenceFormat,
    ) -> Result<(Decoder, Arc<Pool>, u32)> {
        if self.kernel.is_none() {
            self.kernel = Some(Kernel::load(&self.context, KERNEL_PTX, KERNEL_NAME)?);
        }
        let surfaces = sequence.mapped_surfaces();
        let config = DecoderConfig {
            codec: self.codec,
            coded_width: sequence.coded_width,
            coded_height: sequence.coded_height,
            chroma: ChromaFormat::Yuv420,
            bit_depth: 8,
            decode_surfaces: surfaces,
            output: SurfaceFormat::Nv12,
            display_area: Some(format.display_area),
            target_width: sequence.width,
            target_height: sequence.height,
            output_surfaces: 2,
            max_width: 0,
            max_height: 0,
            deinterlace: Deinterlace::Weave,
            engine: OutputEngine::VideoProcessor,
        };
        let decoder = Decoder::new(&self.cuvid, &self.context, &config)?;
        let slots = (0..self.options.presentation_surfaces)
            .map(|_| {
                let texture = ImportedTexture::new(
                    &self.context,
                    &self.device,
                    sequence.width,
                    sequence.height,
                    DXGI_FORMAT_R8G8B8A8_UNORM,
                    4,
                    true,
                )?;
                let surface = SurfaceObject::new(&self.context, &texture)?;
                Ok(Slot {
                    in_use: AtomicBool::new(false),
                    textures: SlotTextures::Rgba { surface, texture },
                })
            })
            .collect::<Result<Vec<_>>>()?;
        Ok((
            decoder,
            Arc::new(Pool {
                slots,
                timeline: self.timeline.clone(),
            }),
            surfaces,
        ))
    }

    fn next_fence_value(&mut self) -> u64 {
        self.next_fence_value += 1;
        self.next_fence_value
    }
}

impl ParserEvents for Handler<'_> {
    fn sequence(&mut self, format: &VideoFormat) -> Result<u32> {
        let state = &mut *self.state;
        state.stats.sequences += 1;
        let Some(sequence) = SequenceFormat::from_stream(
            format.coded_width,
            format.coded_height,
            format.display_area,
            format.bit_depth_luma,
            format.min_decode_surfaces,
        ) else {
            return Ok(state.sequence.decode_surfaces.max(1));
        };
        if can_reuse_decoder(&state.sequence, &sequence) {
            state.stats.decoder_reuses += 1;
            return Ok(state.sequence.decode_surfaces);
        }

        // What is queued still uses the old decoder's surfaces. The old
        // textures stay with the frames that are out; the decoder lets go
        // of them here.
        state.timeline.stream.synchronize()?;
        state.decoder = None;
        state.pool = None;
        state.path = None;
        state.opaque_refusal = None;
        state.sequence = SequenceState::default();
        check_sequence(format, &sequence, &state.capabilities)?;

        let opaque_possible = state.options.allow_opaque
            && state.cuvid.has_opaque_output()
            && state.capabilities.opaque_nv12_output();
        let mut built = None;
        if opaque_possible {
            match state.build_opaque(&sequence) {
                Ok(parts) => built = Some((parts, OutputPath::OpaqueNv12)),
                // A driver that advertises the path and then refuses it:
                // the conversion path still works.
                Err(error) => state.opaque_refusal = Some(error),
            }
        }
        let ((decoder, pool, surfaces), path) = match built {
            Some(built) => built,
            None => (state.build_rgba(format, &sequence)?, OutputPath::Rgba),
        };
        state.decoder = Some(decoder);
        state.pool = Some(pool);
        state.path = Some(path);
        state.sequence = SequenceState::created(&sequence, surfaces);
        state.stats.decoder_creations += 1;
        Ok(surfaces)
    }

    fn decode(&mut self, picture: &mut PictureParams<'_>) -> Result<()> {
        let state = &mut *self.state;
        let decoder = state
            .decoder
            .as_mut()
            .ok_or(Error::UnsupportedStream("a picture before a sequence"))?;
        match state.path {
            Some(OutputPath::OpaqueNv12) => {
                decoder.decode_async(picture, &state.timeline.stream)?
            }
            _ => decoder.decode(picture)?,
        }
        state.stats.pictures += 1;
        Ok(())
    }

    fn display(&mut self, info: &DisplayInfo) -> Result<()> {
        let state = &mut *self.state;
        let (Some(decoder), Some(pool), Some(path)) =
            (state.decoder.as_mut(), state.pool.as_ref(), state.path)
        else {
            return Err(Error::UnsupportedStream("a picture before a sequence"));
        };
        let sequence = state.sequence;
        let stream = &state.timeline.stream;

        let frame = match path {
            OutputPath::OpaqueNv12 => {
                let source = decoder.registered_surface(info.picture_index).ok_or(
                    Error::InvalidArgument("picture index outside the decode surfaces"),
                )?;
                let Some(lease) = pool.acquire() else {
                    state.stats.frames_skipped += 1;
                    return Ok(());
                };
                let SlotTextures::Nv12 { luma, chroma } = lease.textures() else {
                    return Err(Error::InvalidArgument("output textures of the other path"));
                };
                let width = sequence.coded_width as usize;
                let height = sequence.coded_height as usize;
                // SAFETY: the source planes belong to a surface the decoder
                // keeps until it is dropped, the destinations to textures
                // the pool keeps until its last frame is dropped; both drop
                // paths wait for the stream first. All four are at least
                // the coded size.
                unsafe {
                    stream.copy_array(source.luma(), luma.array(), width, height)?;
                    stream.copy_array(
                        source.chroma(),
                        chroma.array(),
                        width.div_ceil(2) * 2,
                        height.div_ceil(2),
                    )?;
                }
                D3d12Frame {
                    width: sequence.width,
                    height: sequence.height,
                    timestamp: info.timestamp,
                    texture_width: sequence.coded_width,
                    texture_height: sequence.coded_height,
                    crop_x: sequence.crop_x,
                    crop_y: sequence.crop_y,
                    fence_value: 0,
                    lease,
                }
            }
            OutputPath::Rgba => {
                let kernel = state.kernel.as_ref().ok_or(Error::InvalidArgument(
                    "the conversion kernel is not loaded",
                ))?;
                let mapped = decoder.map(info)?;
                let Some(lease) = pool.acquire() else {
                    state.stats.frames_skipped += 1;
                    return Ok(());
                };
                let SlotTextures::Rgba { surface, .. } = lease.textures() else {
                    return Err(Error::InvalidArgument("output textures of the other path"));
                };
                let mut destination = surface.raw();
                let mut source = mapped.device_address();
                let mut pitch = mapped.pitch();
                let mut width = sequence.width;
                let mut height = sequence.height;
                let mut arguments: [*mut c_void; 5] = [
                    (&raw mut destination).cast(),
                    (&raw mut source).cast(),
                    (&raw mut pitch).cast(),
                    (&raw mut width).cast(),
                    (&raw mut height).cast(),
                ];
                // SAFETY: the five values have the types of the kernel's
                // parameters (a surface object, a device pointer and three
                // 32-bit integers). The mapped frame and the texture stay
                // valid until the stream is synchronised below.
                unsafe { kernel.launch(stream, sequence.width, sequence.height, &mut arguments) }?;
                // The kernel reads the mapped frame: it has to finish
                // before the frame is unmapped.
                stream.synchronize()?;
                drop(mapped);
                D3d12Frame {
                    width: sequence.width,
                    height: sequence.height,
                    timestamp: info.timestamp,
                    texture_width: sequence.width,
                    texture_height: sequence.height,
                    crop_x: 0,
                    crop_y: 0,
                    fence_value: 0,
                    lease,
                }
            }
        };

        let value = state.next_fence_value();
        state.timeline.stream.signal(&state.timeline.fence, value)?;
        state.stats.frames += 1;
        state.stats.gpu_copies += 1;
        (self.on_frame)(D3d12Frame {
            fence_value: value,
            ..frame
        });
        Ok(())
    }
}
