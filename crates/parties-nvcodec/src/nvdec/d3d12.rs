//! Decoding into Direct3D 12 textures: the frame never leaves the GPU.
//!
//! The decoder runs in a CUDA context on the renderer's adapter. A decoded
//! picture is mapped as on the system-memory path
//! ([`HostDecoder`](super::HostDecoder)): the decoder's output stage crops
//! it and lays it out as pitched NV12 in device memory. From there it is
//! copied, plane by plane and on the GPU, into textures that Direct3D 12
//! created and CUDA imported: a luma texture (`R8`) and a chroma texture
//! (`R8G8`) of the visible size. That copy is the "single GPU-side copy"
//! that `docs/rust-rewrite/10-migration-plan.md` (risk R-04) accepts: the
//! decoder's own memory cannot be sampled by Direct3D.
//!
//! A frame is handed out when the copy is complete, so whoever draws it
//! waits for nothing.
//!
//! The textures the renderer samples are never the ones the decoder
//! predicts from. Decoding therefore does not wait for the renderer: when
//! every output texture is still held, the frame is decoded and not shown
//! ([`DecodeStats::frames_skipped`]), and showing resumes with the next
//! free texture, without a keyframe.
//!
//! The textures travel by the NT handles they are shared by
//! ([`D3d12Frame::textures`]), and a decoder keeps no object of Direct3D
//! between two sequences: see `ImportedTexture`.

use std::os::windows::io::BorrowedHandle;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use windows::Win32::Foundation::LUID;
use windows::Win32::Graphics::Direct3D::D3D_FEATURE_LEVEL_11_0;
use windows::Win32::Graphics::Direct3D12::{D3D12CreateDevice, ID3D12Device};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_R8_UNORM, DXGI_FORMAT_R8G8_UNORM};
use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory1, IDXGIAdapter1, IDXGIFactory4};

use super::decoder::{Decoder, DecoderConfig, Deinterlace, OutputEngine};
use super::host::{DecodeStats, check_sequence};
use super::parser::{
    DisplayInfo, PacketFlags, Parser, ParserEvents, ParserOptions, PictureParams, VideoFormat,
};
use super::sequence::{SequenceFormat, SequenceState, can_reuse_decoder};
use super::{ChromaFormat, Cuvid, DecodeCapabilities};
use crate::codec::Codec;
use crate::cuda::interop::{ImportedTexture, Stream, direct3d};
use crate::cuda::{Context, ContextOptions};
use crate::error::{Error, Result};

/// The most output textures a decoder can be asked for.
pub const MAX_PRESENTATION_SURFACES: u32 = 32;

struct Slot {
    in_use: AtomicBool,
    luma: ImportedTexture,
    chroma: ImportedTexture,
}

/// The output textures of one sequence. Shared by the decoder and by every
/// frame that is out, so it lives until the last of them is gone, even when
/// the decoder has moved on to a new size or has been dropped.
struct Pool {
    slots: Vec<Slot>,
    sequence: u64,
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

/// One output texture pair, taken. It returns to the pool when dropped.
struct Lease {
    pool: Arc<Pool>,
    slot: usize,
}

impl Drop for Lease {
    fn drop(&mut self) {
        self.pool.slots[self.slot]
            .in_use
            .store(false, Ordering::Release);
    }
}

/// A decoded frame in two Direct3D 12 textures, complete.
///
/// Keep the frame until the GPU work that reads the textures has completed;
/// dropping it hands the textures back to the decoder, which will overwrite
/// them. The textures are in the `COMMON` state and allow simultaneous
/// access.
pub struct D3d12Frame {
    /// The width of the picture, and of the luma texture.
    pub width: u32,
    /// The height of the picture, and of the luma texture.
    pub height: u32,
    /// The timestamp of the packet the picture came in.
    pub timestamp: i64,
    lease: Lease,
}

impl D3d12Frame {
    /// Which of the [`textures`](Self::textures) hold the frame.
    #[must_use]
    pub fn index(&self) -> usize {
        self.lease.slot
    }

    /// Which set of textures the frame is in, counted from one: the frames
    /// of one decoder with the same number share their textures, and a new
    /// picture size has a new set.
    #[must_use]
    pub fn texture_set(&self) -> u64 {
        self.lease.pool.sequence
    }

    /// The NT handles of every texture pair of the frame's set: a
    /// `DXGI_FORMAT_R8_UNORM` texture of the size of the picture, and a
    /// `DXGI_FORMAT_R8G8_UNORM` texture of half that size, rounded up, with
    /// U in red and V in green. A renderer opens them once
    /// (`ID3D12Device::OpenSharedHandle`) and draws the pair that
    /// [`index`](Self::index) says.
    pub fn textures(&self) -> impl Iterator<Item = (BorrowedHandle<'_>, BorrowedHandle<'_>)> {
        self.lease
            .pool
            .slots
            .iter()
            .map(|slot| (slot.luma.handle(), slot.chroma.handle()))
    }
}

impl core::fmt::Debug for D3d12Frame {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("D3d12Frame")
            .field("width", &self.width)
            .field("height", &self.height)
            .field("timestamp", &self.timestamp)
            .field("texture_set", &self.texture_set())
            .field("index", &self.index())
            .finish_non_exhaustive()
    }
}

/// The Direct3D 12 device of the adapter with this identifier: the one the
/// process has on it already, or a new one.
fn device_of(adapter: [u8; 8]) -> Result<ID3D12Device> {
    let [a, b, c, d, e, f, g, h] = adapter;
    let luid = LUID {
        LowPart: u32::from_le_bytes([a, b, c, d]),
        HighPart: i32::from_le_bytes([e, f, g, h]),
    };
    // SAFETY: no precondition; the factory is released when dropped.
    let factory: IDXGIFactory4 =
        unsafe { CreateDXGIFactory1() }.map_err(direct3d("CreateDXGIFactory1"))?;
    // SAFETY: a live factory; an unknown identifier is an error.
    let adapter: IDXGIAdapter1 = unsafe { factory.EnumAdapterByLuid(luid) }
        .map_err(direct3d("IDXGIFactory4::EnumAdapterByLuid"))?;
    let mut device: Option<ID3D12Device> = None;
    // SAFETY: a live adapter, and `device` receives the object.
    unsafe { D3D12CreateDevice(&adapter, D3D_FEATURE_LEVEL_11_0, &mut device) }
        .map_err(direct3d("D3D12CreateDevice"))?;
    device.ok_or(Error::Direct3D {
        call: "D3D12CreateDevice",
        hresult: 0x8000_4005,
    })
}

struct State {
    cuvid: Cuvid,
    context: Context,
    adapter: [u8; 8],
    codec: Codec,
    capabilities: DecodeCapabilities,
    surfaces: u32,
    sequence: SequenceState,
    stats: DecodeStats,
    stream: Stream,
    decoder: Option<Decoder>,
    pool: Option<Arc<Pool>>,
    textures_failed: bool,
}

/// A decoder that delivers frames as Direct3D 12 textures.
pub struct D3d12Decoder {
    // Dropped before the decoder it feeds, as the C++ does.
    parser: Parser,
    state: State,
}

impl D3d12Decoder {
    /// Creates a decoder for `codec` whose frames are textures of the
    /// adapter with the identifier `adapter` (the eight bytes of its
    /// `LUID`, low part first), at most `surfaces` of them out at once:
    /// between 1 and [`MAX_PRESENTATION_SURFACES`].
    ///
    /// It lives in the shared context of that adapter
    /// ([`Cuda::shared_context`](crate::cuda::Cuda::shared_context)).
    ///
    /// # Errors
    ///
    /// [`Error::Unsupported`] when no CUDA device is that adapter or the
    /// GPU does not decode the codec in 4:2:0 at 8 bits, and
    /// [`Error::NotAvailable`] when the driver has no interop with
    /// Direct3D 12. [`HostDecoder`](super::HostDecoder) is the fallback.
    pub fn new(cuvid: &Cuvid, adapter: [u8; 8], codec: Codec, surfaces: u32) -> Result<Self> {
        if !(1..=MAX_PRESENTATION_SURFACES).contains(&surfaces) {
            return Err(Error::InvalidArgument("presentation surfaces"));
        }
        let cuda = cuvid.cuda();
        let device = cuda
            .device_for_adapter(adapter)?
            .ok_or_else(|| Error::Unsupported("no CUDA device is the renderer's adapter".into()))?;
        let context = cuda.shared_context(&device, ContextOptions::DECODER)?;
        let capabilities = cuvid.decode_capabilities(&context, codec, ChromaFormat::Yuv420, 8)?;
        if !capabilities.supported {
            return Err(Error::Unsupported(format!(
                "this GPU does not decode {codec}"
            )));
        }
        let stream = Stream::new(&context)?;
        let parser = Parser::new(cuvid, codec, ParserOptions::default())?;
        Ok(Self {
            parser,
            state: State {
                cuvid: cuvid.clone(),
                context,
                adapter,
                codec,
                capabilities,
                surfaces,
                sequence: SequenceState::default(),
                stats: DecodeStats::default(),
                stream,
                decoder: None,
                pool: None,
                textures_failed: false,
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

    /// Whether the last sequence failed because its textures could not be
    /// made or shared: the stream decodes, and
    /// [`HostDecoder`](super::HostDecoder) can take over from the access
    /// unit that failed, which starts a sequence.
    #[must_use]
    pub fn textures_failed(&self) -> bool {
        self.state.textures_failed
    }

    /// The counters of the decoder.
    #[must_use]
    pub fn stats(&self) -> DecodeStats {
        self.state.stats
    }
}

impl core::fmt::Debug for D3d12Decoder {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("D3d12Decoder")
            .field("codec", &self.state.codec)
            .field("sequence", &self.state.sequence)
            .finish_non_exhaustive()
    }
}

struct Handler<'a> {
    state: &'a mut State,
    on_frame: &'a mut dyn FnMut(D3d12Frame),
}

impl State {
    /// The textures of a sequence.
    fn build_pool(&self, sequence: &SequenceFormat) -> Result<Pool> {
        let device = device_of(self.adapter)?;
        let slots = (0..self.surfaces)
            .map(|_| {
                Ok(Slot {
                    in_use: AtomicBool::new(false),
                    luma: ImportedTexture::new(
                        &self.context,
                        &device,
                        sequence.width,
                        sequence.height,
                        DXGI_FORMAT_R8_UNORM,
                        1,
                    )?,
                    chroma: ImportedTexture::new(
                        &self.context,
                        &device,
                        sequence.width.div_ceil(2),
                        sequence.height.div_ceil(2),
                        DXGI_FORMAT_R8G8_UNORM,
                        2,
                    )?,
                })
            })
            .collect::<Result<Vec<_>>>()?;
        Ok(Pool {
            slots,
            sequence: self.stats.decoder_creations + 1,
        })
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

        // The old textures stay with the frames that are out; the decoder
        // lets go of them here.
        state.decoder = None;
        state.pool = None;
        state.sequence = SequenceState::default();
        check_sequence(format, &sequence, &state.capabilities)?;

        // As the system-memory path sizes its decoder by default: a picture
        // is mapped, copied and unmapped inside the display callback.
        let surfaces = sequence.minimum_decode_surfaces.max(1);
        let decoder = Decoder::new(
            &state.cuvid,
            &state.context,
            &DecoderConfig {
                codec: state.codec,
                coded_width: sequence.coded_width,
                coded_height: sequence.coded_height,
                chroma: ChromaFormat::Yuv420,
                bit_depth: 8,
                decode_surfaces: surfaces,
                display_area: Some(format.display_area),
                target_width: sequence.width,
                target_height: sequence.height,
                output_surfaces: 1,
                max_width: 0,
                max_height: 0,
                deinterlace: Deinterlace::Weave,
                engine: OutputEngine::VideoProcessor,
            },
        )?;
        let pool = state.build_pool(&sequence);
        state.textures_failed = pool.is_err();
        state.pool = Some(Arc::new(pool?));
        state.decoder = Some(decoder);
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
        decoder.decode(picture)?;
        state.stats.pictures += 1;
        Ok(())
    }

    fn display(&mut self, info: &DisplayInfo) -> Result<()> {
        let state = &mut *self.state;
        let (Some(decoder), Some(pool)) = (state.decoder.as_mut(), state.pool.as_ref()) else {
            return Err(Error::UnsupportedStream("a picture before a sequence"));
        };
        let Some(lease) = pool.acquire() else {
            state.stats.frames_skipped += 1;
            return Ok(());
        };
        let slot = &pool.slots[lease.slot];
        decoder
            .map(info)?
            .copy_to_textures(&state.stream, &slot.luma, &slot.chroma)?;
        state.stats.frames += 1;
        state.stats.gpu_copies += 1;
        (self.on_frame)(D3d12Frame {
            width: state.sequence.width,
            height: state.sequence.height,
            timestamp: info.timestamp,
            lease,
        });
        Ok(())
    }
}
