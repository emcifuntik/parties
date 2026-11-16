//! The NVDEC decoder on Windows. See the [parent module](super) for its two
//! output paths and where it differs from the C++.

use core::fmt;

use parties_nvcodec::cuda::{ContextOptions, Cuda};
use parties_nvcodec::nvdec::{
    Cuvid, D3d12Decoder, D3d12Frame, D3d12Options, D3d12Planes, DecodeStats, HostDecoder,
    HostFrame, OutputPath,
};
use windows::Win32::Graphics::Direct3D12::ID3D12Device;

use super::encoder::classify;
use super::{
    NVDEC_PRESENTATION_SURFACES, NvdecOutput, decoder_codecs, falls_back_to_host, nvdec_output,
};
use crate::backends::d3d12::{self, D3d12Payload, D3d12Resources};
use crate::backends::vendor::{DecodeSession, Failure};
use crate::codec::{Backend, Codec, CodecSet};
use crate::config::DecoderConfig;
use crate::decoder::{DecoderInfo, StopToken, VideoDecoder};
use crate::error::{CreateError, DecodeError};
use crate::frame::{
    D3d12Texture, EncodedFrame, GpuFrame, NativeHandle, Nv12Frame, Nv12Pool, PixelFormat, Surface,
    SurfaceLayout,
};
use crate::limits::{MAX_ENCODED_FRAME_BYTES, NV12_POOL_BUFFERS};
use crate::probe::Adapter;
use crate::registry::DecoderFactory;

const BACKEND: Backend = Backend::Nvdec;

/// `D3D12_RESOURCE_STATE_COMMON`: the state the wrapper leaves its output
/// textures in.
const RESOURCE_STATE_COMMON: u32 = 0;

/// The codec of `parties-nvcodec` for a codec of this crate.
const fn nv_codec(codec: Codec) -> parties_nvcodec::Codec {
    match codec {
        Codec::H264 => parties_nvcodec::Codec::H264,
        Codec::H265 => parties_nvcodec::Codec::Hevc,
        Codec::Av1 => parties_nvcodec::Codec::Av1,
    }
}

/// The decoder of one of the two paths.
enum Engine {
    D3d12(D3d12Decoder),
    Host(HostDecoder),
}

/// An NVDEC decoder. See the [parent module](super).
pub struct NvdecDecoder {
    engine: Engine,
    session: DecodeSession<GpuFrame>,
    codec: Codec,
    stop: Option<StopToken>,
    flushed: bool,
    /// Pictures of the system-memory path that could not be copied into a
    /// frame (a size outside the crate's bounds, or every buffer of the
    /// pool out).
    unconvertible: u64,
    /// The buffers of the system-memory path's pictures.
    pool: Nv12Pool,
}

/// The renderer's LUID as `parties-nvcodec` takes it.
fn adapter_luid(device: &ID3D12Device) -> [u8; 8] {
    // SAFETY: a plain getter on a live device.
    #[allow(unsafe_code)]
    let luid = unsafe { device.GetAdapterLuid() };
    let mut adapter = [0u8; 8];
    adapter[..4].copy_from_slice(&luid.LowPart.to_le_bytes());
    adapter[4..].copy_from_slice(&luid.HighPart.to_le_bytes());
    adapter
}

impl NvdecDecoder {
    /// Makes a decoder for `config.codec` (`NvdecDecoder::init`): the
    /// Direct3D 12 path when the configuration has a render device and the
    /// driver can share with it, the system-memory path otherwise.
    ///
    /// # Errors
    ///
    /// [`CreateError::Unavailable`] without the NVIDIA libraries or when the
    /// GPU does not decode the codec in 4:2:0 at 8 bits;
    /// [`CreateError::DeviceLost`]; the driver's error as
    /// [`CreateError::Backend`].
    pub fn new(config: &DecoderConfig) -> Result<Self, CreateError> {
        let codec = config.codec;
        let error = |error: &parties_nvcodec::Error| classify(error).create_error(BACKEND, codec);
        let cuda = Cuda::load().map_err(|e| error(&e))?;
        let cuvid = Cuvid::load(&cuda).map_err(|e| error(&e))?;
        let render = d3d12::device_of(config.device.as_ref());

        let mut engine = None;
        if let (NvdecOutput::D3d12, Some(device)) = (nvdec_output(render.is_some()), &render) {
            let options = D3d12Options {
                presentation_surfaces: NVDEC_PRESENTATION_SURFACES,
                allow_opaque: true,
            };
            match D3d12Decoder::new(&cuvid, device, nv_codec(codec), options) {
                Ok(decoder) => engine = Some(Engine::D3d12(decoder)),
                Err(e) if !falls_back_to_host(classify(&e)) => return Err(error(&e)),
                // The C++ falls back to pinned host memory.
                Err(_) => {}
            }
        }
        let engine = match engine {
            Some(engine) => engine,
            None => {
                // The render device's adapter when there is one, as the C++
                // matches the LUID; the first CUDA device otherwise.
                let device = match &render {
                    Some(render) => match cuda
                        .device_for_adapter(adapter_luid(render))
                        .map_err(|e| error(&e))?
                    {
                        Some(device) => device,
                        None => cuda.device(0).map_err(|e| error(&e))?,
                    },
                    None => cuda.device(0).map_err(|e| error(&e))?,
                };
                // One context for every decoder of the process, made without
                // a reserved stack and gone with the last decoder: see the
                // parent module.
                let context = cuda
                    .shared_context(&device, ContextOptions::DECODER)
                    .map_err(|e| error(&e))?;
                Engine::Host(
                    HostDecoder::new(&cuvid, &context, nv_codec(codec)).map_err(|e| error(&e))?,
                )
            }
        };
        Ok(Self {
            engine,
            session: DecodeSession::new(BACKEND),
            codec,
            stop: None,
            flushed: false,
            unconvertible: 0,
            pool: Nv12Pool::new(NV12_POOL_BUFFERS),
        })
    }

    /// Gives the decoder a stop token (`set_stop_token`). Once its stop is
    /// requested, `decode` returns `Ok(None)` without decoding and pictures
    /// that come out are dropped.
    pub fn set_stop_token(&mut self, token: StopToken) {
        self.stop = Some(token);
    }

    /// The output path: Direct3D 12 or system memory.
    #[must_use]
    pub const fn output(&self) -> NvdecOutput {
        match self.engine {
            Engine::D3d12(_) => NvdecOutput::D3d12,
            Engine::Host(_) => NvdecOutput::Host,
        }
    }

    /// On the Direct3D 12 path, how the textures are filled (opaque NV12
    /// planes or converted RGBA); `None` before the first sequence and on
    /// the system-memory path.
    #[must_use]
    pub fn d3d12_path(&self) -> Option<OutputPath> {
        match &self.engine {
            Engine::D3d12(decoder) => decoder.output_path(),
            Engine::Host(_) => None,
        }
    }

    /// The wrapper's counters: pictures, frames, GPU and host copies,
    /// frames skipped because the renderer held every texture.
    #[must_use]
    pub fn stats(&self) -> DecodeStats {
        match &self.engine {
            Engine::D3d12(decoder) => decoder.stats(),
            Engine::Host(decoder) => decoder.stats(),
        }
    }

    /// Pictures dropped because more than the crate's bound were waiting,
    /// plus those of the system-memory path that could not be copied.
    #[must_use]
    pub const fn dropped(&self) -> u64 {
        self.session.dropped().saturating_add(self.unconvertible)
    }

    fn stopped(&self) -> bool {
        self.stop.as_ref().is_some_and(StopToken::stop_requested)
    }

    /// Runs the engine on one access unit (or the end of the stream) and
    /// queues what comes out.
    fn run(&mut self, access_unit: Option<(&[u8], i64)>) -> Result<(), Failure> {
        let stop = self.stop.clone();
        let stopped = move || stop.as_ref().is_some_and(StopToken::stop_requested);
        let session = &mut self.session;
        let unconvertible = &mut self.unconvertible;
        let pool = &self.pool;
        let result = match &mut self.engine {
            Engine::D3d12(decoder) => {
                let mut sink = |frame: D3d12Frame| {
                    if !stopped() {
                        session.picture(d3d12_frame(frame));
                    }
                };
                match access_unit {
                    Some((data, timestamp)) => decoder.decode(data, timestamp, &mut sink),
                    None => decoder.flush(&mut sink),
                }
            }
            Engine::Host(decoder) => {
                let mut sink = |frame: &HostFrame<'_>| {
                    if stopped() {
                        return;
                    }
                    match host_frame(frame, pool) {
                        Some(frame) => session.picture(frame),
                        None => *unconvertible = unconvertible.saturating_add(1),
                    }
                };
                match access_unit {
                    Some((data, timestamp)) => decoder.decode(data, timestamp, &mut sink),
                    None => decoder.flush(&mut sink),
                }
            }
        };
        result.map_err(|error| classify(&error))
    }
}

/// A frame of the Direct3D 12 path: the wrapper's frame goes into the
/// payload, where it keeps its texture leased until the renderer drops the
/// last clone of the handle.
fn d3d12_frame(frame: D3d12Frame) -> GpuFrame {
    let (resources, format) = match frame.planes() {
        D3d12Planes::Nv12 { luma, chroma } => (
            D3d12Resources::Nv12 {
                luma: luma.clone(),
                chroma: chroma.clone(),
            },
            PixelFormat::Nv12Planes,
        ),
        D3d12Planes::Rgba(texture) => (D3d12Resources::Single(texture.clone()), PixelFormat::Rgba8),
    };
    let layout = SurfaceLayout {
        surface_width: frame.texture_width,
        surface_height: frame.texture_height,
        crop_x: frame.crop_x,
        crop_y: frame.crop_y,
        format,
    };
    let fence = Some(frame.fence().clone());
    let (timestamp, width, height, fence_value) = (
        frame.timestamp,
        frame.width,
        frame.height,
        frame.fence_value,
    );
    GpuFrame {
        timestamp,
        width,
        height,
        surface: Surface::D3d12(D3d12Texture {
            texture: NativeHandle::new(D3d12Payload::new(resources, fence, Box::new(frame))),
            layout,
            fence_value,
            resource_state: RESOURCE_STATE_COMMON,
        }),
    }
}

/// A frame of the system-memory path: the NV12 picture of the pinned
/// buffer, copied as it is into a buffer of the pool (the CPU copy of this
/// path; the pinned buffer is the decoder's and is overwritten by the next
/// picture). `None` when the size is outside the crate's bounds or every
/// buffer of the pool is out.
fn host_frame(frame: &HostFrame<'_>, pool: &Nv12Pool) -> Option<GpuFrame> {
    let width = frame.width as usize;
    let stride = frame.chroma_stride;
    let picture = Nv12Frame::copy_rows(
        pool,
        frame.width,
        frame.height,
        |row| {
            let start = (row as usize).checked_mul(width)?;
            frame.luma.get(start..start.checked_add(width)?)
        },
        |row| {
            let start = (row as usize).checked_mul(stride)?;
            frame.chroma.get(start..start.checked_add(stride)?)
        },
    )
    .ok()?;
    Some(GpuFrame::from_nv12(picture, frame.timestamp))
}

impl VideoDecoder for NvdecDecoder {
    fn decode(&mut self, frame: &EncodedFrame) -> Result<Option<GpuFrame>, DecodeError> {
        if frame.codec != self.codec {
            return Err(DecodeError::WrongCodec {
                expected: self.codec,
                got: frame.codec,
            });
        }
        if frame.data.len() > MAX_ENCODED_FRAME_BYTES {
            return Err(DecodeError::FrameTooLarge {
                len: frame.data.len(),
                max: MAX_ENCODED_FRAME_BYTES,
            });
        }
        // NVDEC keeps its parser and decoder across every failure but a lost
        // device, so there is never a session to reopen.
        self.session.begin()?;
        self.session.reopened();
        if self.stopped() {
            return Ok(None);
        }
        self.flushed = false;
        let result = self.run(Some((&frame.data, frame.timestamp)));
        self.session.finish(result)
    }

    fn flush(&mut self) -> Result<Option<GpuFrame>, DecodeError> {
        if let Some(frame) = self.session.take_pending() {
            return Ok(Some(frame));
        }
        self.session.begin()?;
        if self.flushed || self.stopped() {
            return Ok(None);
        }
        self.flushed = true;
        let result = self.run(None);
        self.session.finish(result)
    }

    fn info(&self) -> DecoderInfo {
        DecoderInfo {
            backend: BACKEND,
            codec: self.codec,
        }
    }
}

impl fmt::Debug for NvdecDecoder {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("NvdecDecoder")
            .field("codec", &self.codec)
            .field("output", &self.output())
            .field("state", &self.session.state())
            .finish_non_exhaustive()
    }
}

/// Makes [`NvdecDecoder`]s for the [`Registry`](crate::registry::Registry).
///
/// It reports every codec when the machine has an NVIDIA adapter
/// ([`decoder_codecs`](super::decoder_codecs)); whether the GPU decodes the
/// codec is asked of the driver by `create`.
#[derive(Clone, Debug)]
pub struct NvdecDecoderFactory {
    adapters: Vec<Adapter>,
}

impl NvdecDecoderFactory {
    /// A factory for the adapters of this machine ([`crate::probe::adapters`]).
    #[must_use]
    pub fn probe() -> Self {
        Self::with_adapters(crate::probe::adapters())
    }

    /// A factory for the given adapters.
    #[must_use]
    pub const fn with_adapters(adapters: Vec<Adapter>) -> Self {
        Self { adapters }
    }
}

impl DecoderFactory for NvdecDecoderFactory {
    fn backend(&self) -> Backend {
        BACKEND
    }

    fn codecs(&self) -> Option<CodecSet> {
        decoder_codecs(&self.adapters)
    }

    fn create(&self, config: &DecoderConfig) -> Result<Box<dyn VideoDecoder>, CreateError> {
        Ok(Box::new(NvdecDecoder::new(config)?))
    }
}
