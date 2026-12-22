//! The NVDEC decoder on Windows. See the [parent module](super) for its two
//! output paths and where it differs from the C++.

use core::fmt;
use std::sync::Arc;

use parties_nvcodec::cuda::{ContextOptions, Cuda};
use parties_nvcodec::nvdec::{
    Cuvid, D3d12Decoder, D3d12Frame, DecodeStats, HostDecoder, HostFrame,
};

use super::encoder::classify;
use super::{NvdecOutput, decoder_codecs, falls_back_to_host};
use crate::backends::vendor::{DecodeSession, Failure};
use crate::card::{CardPicture, CardTexture, CardTextures};
use crate::codec::{Backend, Codec, CodecSet};
use crate::config::{DecoderConfig, DrawingCard};
use crate::decoder::{DecoderInfo, StopToken, VideoDecoder};
use crate::error::{CreateError, DecodeError};
use crate::frame::{
    EncodedFrame, GpuFrame, Nv12Frame, Nv12Pool, PixelFormat, Surface, SurfaceLayout,
};
use crate::limits::{CARD_TEXTURES, MAX_ENCODED_FRAME_BYTES, NV12_POOL_BUFFERS};
use crate::probe::Adapter;
use crate::registry::DecoderFactory;

const BACKEND: Backend = Backend::Nvdec;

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
    Card(D3d12Decoder),
    Host(HostDecoder),
}

/// An NVDEC decoder. See the [parent module](super).
pub struct NvdecDecoder {
    engine: Engine,
    cuvid: Cuvid,
    /// The card that draws.
    card: Option<DrawingCard>,
    /// The textures of the last picture that stayed on the card, with the
    /// wrapper's number of the set.
    card_textures: Option<(u64, CardTextures)>,
    session: DecodeSession<GpuFrame>,
    codec: Codec,
    stop: Option<StopToken>,
    flushed: bool,
    /// Pictures that could not be made into a frame (in system memory: a
    /// size outside the crate's bounds, or every buffer of the pool out).
    unconvertible: u64,
    /// The buffers of the system-memory path's pictures.
    pool: Nv12Pool,
}

impl NvdecDecoder {
    /// Makes a decoder for `config.codec` (`NvdecDecoder::init`): one that
    /// leaves its pictures on the card when the card that draws
    /// ([`DecoderConfig::card`]) is an NVIDIA one and its driver shares
    /// textures, one that hands them out in system memory otherwise.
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

        let mut engine = None;
        if let Some(card) = config.card {
            match D3d12Decoder::new(
                &cuvid,
                card.adapter.to_le_bytes(),
                nv_codec(codec),
                CARD_TEXTURES as u32,
            ) {
                Ok(decoder) => engine = Some(Engine::Card(decoder)),
                Err(e) if !falls_back_to_host(classify(&e)) => return Err(error(&e)),
                Err(_) => {}
            }
        }
        let engine = match engine {
            Some(engine) => engine,
            None => host_engine(&cuvid, codec, config.card).map_err(|e| error(&e))?,
        };
        Ok(Self {
            engine,
            cuvid,
            card: config.card,
            card_textures: None,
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

    /// Where the pictures go: the card, or system memory.
    #[must_use]
    pub const fn output(&self) -> NvdecOutput {
        match self.engine {
            Engine::Card(_) => NvdecOutput::Card,
            Engine::Host(_) => NvdecOutput::Host,
        }
    }

    /// The wrapper's counters: pictures, frames, GPU and host copies,
    /// frames skipped because the renderer held every texture.
    #[must_use]
    pub fn stats(&self) -> DecodeStats {
        match &self.engine {
            Engine::Card(decoder) => decoder.stats(),
            Engine::Host(decoder) => decoder.stats(),
        }
    }

    /// Pictures dropped because more than the crate's bound were waiting,
    /// plus those that could not be made into a frame.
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
        let card_textures = &mut self.card_textures;
        let result = match &mut self.engine {
            Engine::Card(decoder) => {
                let mut sink = |frame: D3d12Frame| {
                    if stopped() {
                        return;
                    }
                    match card_frame(frame, card_textures) {
                        Some(frame) => session.picture(frame),
                        None => *unconvertible = unconvertible.saturating_add(1),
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

/// The engine of the system-memory path, on the card that draws when it is
/// an NVIDIA one, else on the first CUDA device.
fn host_engine(
    cuvid: &Cuvid,
    codec: Codec,
    card: Option<DrawingCard>,
) -> parties_nvcodec::Result<Engine> {
    let cuda = cuvid.cuda();
    let own = match card {
        Some(card) => cuda.device_for_adapter(card.adapter.to_le_bytes())?,
        None => None,
    };
    let device = match own {
        Some(device) => device,
        None => cuda.device(0)?,
    };
    // One context for every decoder of the process, made without a reserved
    // stack and gone with the last decoder: see the parent module.
    let context = cuda.shared_context(&device, ContextOptions::DECODER)?;
    Ok(Engine::Host(HostDecoder::new(
        cuvid,
        &context,
        nv_codec(codec),
    )?))
}

/// A frame that stays on the card. The wrapper's frame is the lease of the
/// picture: it holds the textures until the renderer lets go of it. `known`
/// keeps the handles of the current set, duplicated once per set. `None`
/// when they cannot be duplicated.
fn card_frame(frame: D3d12Frame, known: &mut Option<(u64, CardTextures)>) -> Option<GpuFrame> {
    let set = frame.texture_set();
    let textures = match known {
        Some((known_set, textures)) if *known_set == set => textures.clone(),
        _ => {
            let textures = frame
                .textures()
                .map(|(luma, chroma)| {
                    Ok(CardTexture::Planes {
                        luma: luma.try_clone_to_owned()?,
                        chroma: chroma.try_clone_to_owned()?,
                    })
                })
                .collect::<std::io::Result<Vec<_>>>()
                .ok()?;
            let textures = CardTextures::new(textures);
            *known = Some((set, textures.clone()));
            textures
        }
    };
    let (timestamp, width, height) = (frame.timestamp, frame.width, frame.height);
    Some(GpuFrame {
        timestamp,
        width,
        height,
        surface: Surface::Card(CardPicture::new(
            textures,
            frame.index(),
            SurfaceLayout::uncropped(width, height, PixelFormat::Nv12Planes),
            Arc::new(frame),
        )),
    })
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
        let mut result = self.run(Some((&frame.data, frame.timestamp)));
        // The stream decodes but its textures cannot be made (no graphics
        // memory left, a driver that does not share them): from this access
        // unit on, which starts a sequence, the pictures go through memory.
        if let (Err(failure), Engine::Card(decoder)) = (&result, &self.engine)
            && decoder.textures_failed()
            && falls_back_to_host(*failure)
        {
            result = match host_engine(&self.cuvid, self.codec, self.card) {
                Ok(engine) => {
                    self.engine = engine;
                    self.card_textures = None;
                    self.run(Some((&frame.data, frame.timestamp)))
                }
                Err(error) => Err(classify(&error)),
            };
        }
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
