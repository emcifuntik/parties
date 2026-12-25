//! Codec test doubles, registered under the names of vendor backends so
//! that the selection tries them first:
//!
//! - [`FailingEncoderFactory`] (as NVENC): OpenH264 that fails mid-stream;
//! - [`RelabelledEncoderFactory`] (as NVENC): OpenH264 that says it makes
//!   whatever codec it is asked for, for an "H.265" stream;
//! - [`FailingDecoderFactory`] (as NVDEC): OpenH264 that fails mid-stream;
//! - [`ScriptedDecoderFactory`] (as any backend): a decoder that cannot be
//!   made, one that fails on every frame, one that hands out NV12 from a
//!   pool as the hardware decoders' system-memory paths do, or one that
//!   cannot leave its pictures on a card;
//! - [`Rav1eEncoderFactory`] (as AMF): a software AV1 encoder made of the
//!   `rav1e` dev-dependency, since `parties-encdec` registers none.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use parties_encdec::backends::openh264::{OpenH264DecoderFactory, OpenH264EncoderFactory};
use parties_encdec::limits::NV12_POOL_BUFFERS;
use parties_encdec::{
    Backend, BackendFailure, Codec, CodecSet, CreateError, DecodeError, DecoderConfig,
    DecoderFactory, DecoderInfo, DrawingCard, EncodeError, EncodedFrame, EncoderConfig,
    EncoderFactory, EncoderInfo, FrameError, GpuFrame, Nv12Frame, Nv12Pool, VideoDecoder,
    VideoEncoder,
};
use rav1e::prelude::{
    ChromaSampling, Config, Context, EncoderStatus, FrameParameters, FrameType, FrameTypeOverride,
    SceneDetectionSpeed,
};

/// How a double fails, and when.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Failure {
    /// The device is lost after this many frames, for good.
    DeviceLostAfter(u64),
    /// Every call fails with a backend error after this many frames.
    BackendErrorsAfter(u64),
}

/// What a double did, shared with the test.
#[derive(Debug, Default)]
pub struct DoubleCounters {
    /// Times the factory was asked, made or not.
    pub attempts: AtomicU64,
    pub created: AtomicU64,
    pub calls: AtomicU64,
    pub failures: AtomicU64,
    /// Pictures dropped because every buffer of the pool was out.
    pub exhausted: AtomicU64,
    /// The card each decoder was told to leave its pictures on.
    pub cards: Mutex<Vec<Option<DrawingCard>>>,
}

impl DoubleCounters {
    pub fn created(&self) -> u64 {
        self.created.load(Ordering::Acquire)
    }
    pub fn failures(&self) -> u64 {
        self.failures.load(Ordering::Acquire)
    }
    pub fn cards(&self) -> Vec<Option<DrawingCard>> {
        self.cards.lock().unwrap().clone()
    }
    pub fn attempts(&self) -> u64 {
        self.attempts.load(Ordering::Acquire)
    }
}

// --- Encoder -----------------------------------------------------------------

pub struct FailingEncoderFactory {
    pub failure: Failure,
    pub counters: Arc<DoubleCounters>,
}

impl EncoderFactory for FailingEncoderFactory {
    fn backend(&self) -> Backend {
        Backend::Nvenc
    }

    fn codecs(&self) -> Option<CodecSet> {
        Some(CodecSet::of(Codec::H264))
    }

    fn create(
        &self,
        config: &EncoderConfig,
        codec: Codec,
    ) -> Result<Box<dyn VideoEncoder>, CreateError> {
        let inner = OpenH264EncoderFactory.create(config, codec)?;
        self.counters.created.fetch_add(1, Ordering::AcqRel);
        Ok(Box::new(FailingEncoder {
            inner,
            failure: self.failure,
            frames: 0,
            counters: Arc::clone(&self.counters),
        }))
    }
}

struct FailingEncoder {
    inner: Box<dyn VideoEncoder>,
    failure: Failure,
    frames: u64,
    counters: Arc<DoubleCounters>,
}

impl VideoEncoder for FailingEncoder {
    fn encode(
        &mut self,
        frame: &GpuFrame,
        force_keyframe: bool,
    ) -> Result<Option<EncodedFrame>, EncodeError> {
        self.counters.calls.fetch_add(1, Ordering::AcqRel);
        self.frames += 1;
        let error = match self.failure {
            Failure::DeviceLostAfter(n) if self.frames > n => Some(EncodeError::DeviceLost {
                backend: Backend::Nvenc,
            }),
            Failure::BackendErrorsAfter(n) if self.frames > n => {
                Some(EncodeError::Backend(BackendFailure {
                    backend: Backend::Nvenc,
                    operation: "nvEncEncodePicture",
                    code: 8,
                }))
            }
            _ => None,
        };
        if let Some(error) = error {
            self.counters.failures.fetch_add(1, Ordering::AcqRel);
            return Err(error);
        }
        self.inner.encode(frame, force_keyframe)
    }

    fn set_bitrate(&mut self, bits_per_second: u32) {
        self.inner.set_bitrate(bits_per_second);
    }

    fn info(&self) -> EncoderInfo {
        EncoderInfo {
            backend: Backend::Nvenc,
            ..self.inner.info()
        }
    }
}

/// OpenH264 under the label of the codec it is asked for (as NVENC): an
/// "H.265" stream without a GPU. Its frames are H.264 inside; a receiver
/// sees the codec of the label.
pub struct RelabelledEncoderFactory {
    pub counters: Arc<DoubleCounters>,
}

impl EncoderFactory for RelabelledEncoderFactory {
    fn backend(&self) -> Backend {
        Backend::Nvenc
    }

    fn codecs(&self) -> Option<CodecSet> {
        Some(CodecSet::of(Codec::H264).with(Codec::H265))
    }

    fn create(
        &self,
        config: &EncoderConfig,
        codec: Codec,
    ) -> Result<Box<dyn VideoEncoder>, CreateError> {
        let inner = OpenH264EncoderFactory.create(config, Codec::H264)?;
        self.counters.created.fetch_add(1, Ordering::AcqRel);
        Ok(Box::new(RelabelledEncoder { inner, codec }))
    }
}

struct RelabelledEncoder {
    inner: Box<dyn VideoEncoder>,
    codec: Codec,
}

impl VideoEncoder for RelabelledEncoder {
    fn encode(
        &mut self,
        frame: &GpuFrame,
        force_keyframe: bool,
    ) -> Result<Option<EncodedFrame>, EncodeError> {
        let mut encoded = self.inner.encode(frame, force_keyframe)?;
        if let Some(encoded) = &mut encoded {
            encoded.codec = self.codec;
        }
        Ok(encoded)
    }

    fn set_bitrate(&mut self, bits_per_second: u32) {
        self.inner.set_bitrate(bits_per_second);
    }

    fn info(&self) -> EncoderInfo {
        EncoderInfo {
            backend: Backend::Nvenc,
            codec: self.codec,
            ..self.inner.info()
        }
    }
}

// --- Decoder -----------------------------------------------------------------

pub struct FailingDecoderFactory {
    pub failure: Failure,
    pub counters: Arc<DoubleCounters>,
}

impl DecoderFactory for FailingDecoderFactory {
    fn backend(&self) -> Backend {
        Backend::Nvdec
    }

    fn codecs(&self) -> Option<CodecSet> {
        Some(CodecSet::of(Codec::H264))
    }

    fn create(&self, config: &DecoderConfig) -> Result<Box<dyn VideoDecoder>, CreateError> {
        let inner = OpenH264DecoderFactory.create(config)?;
        self.counters.created.fetch_add(1, Ordering::AcqRel);
        Ok(Box::new(FailingDecoder {
            inner,
            failure: self.failure,
            frames: 0,
            counters: Arc::clone(&self.counters),
        }))
    }
}

struct FailingDecoder {
    inner: Box<dyn VideoDecoder>,
    failure: Failure,
    frames: u64,
    counters: Arc<DoubleCounters>,
}

impl VideoDecoder for FailingDecoder {
    fn decode(&mut self, frame: &EncodedFrame) -> Result<Option<GpuFrame>, DecodeError> {
        self.counters.calls.fetch_add(1, Ordering::AcqRel);
        self.frames += 1;
        let error = match self.failure {
            Failure::DeviceLostAfter(n) if self.frames > n => Some(DecodeError::DeviceLost {
                backend: Backend::Nvdec,
            }),
            Failure::BackendErrorsAfter(n) if self.frames > n => {
                Some(DecodeError::Corrupt(BackendFailure {
                    backend: Backend::Nvdec,
                    operation: "cuvidParseVideoData",
                    code: 1,
                }))
            }
            _ => None,
        };
        if let Some(error) = error {
            self.counters.failures.fetch_add(1, Ordering::AcqRel);
            return Err(error);
        }
        self.inner.decode(frame)
    }

    fn info(&self) -> DecoderInfo {
        DecoderInfo {
            backend: Backend::Nvdec,
            ..self.inner.info()
        }
    }
}

// --- Scripted decoder --------------------------------------------------------

/// How a [`ScriptedDecoderFactory`] behaves.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Script {
    /// Every creation fails, as a hardware decoder without its device.
    CannotBeMade,
    /// Made, and every decode fails with a corrupt-stream error.
    FailsEveryFrame,
    /// Works, and hands its pictures out as NV12 from a bounded pool, as
    /// the system-memory paths of the hardware decoders do.
    Nv12,
    /// As [`Self::Nv12`], but as long as it is told of a card every decode
    /// fails because the pictures cannot be left there. It takes H.265 too,
    /// as [`RelabelledEncoderFactory`] makes it.
    NotOnTheCard,
    /// Says that its pictures cannot be left on the card, told of one or not.
    NeverOnACard,
}

/// OpenH264 under the name of `backend`, behaving as [`Script`] says.
pub struct ScriptedDecoderFactory {
    pub backend: Backend,
    pub script: Script,
    pub counters: Arc<DoubleCounters>,
}

impl DecoderFactory for ScriptedDecoderFactory {
    fn backend(&self) -> Backend {
        self.backend
    }

    fn codecs(&self) -> Option<CodecSet> {
        let codecs = CodecSet::of(Codec::H264);
        Some(match self.script {
            Script::NotOnTheCard => codecs.with(Codec::H265),
            _ => codecs,
        })
    }

    fn create(&self, config: &DecoderConfig) -> Result<Box<dyn VideoDecoder>, CreateError> {
        self.counters.attempts.fetch_add(1, Ordering::AcqRel);
        if self.script == Script::CannotBeMade {
            return Err(CreateError::Backend(BackendFailure {
                backend: self.backend,
                operation: "cuvidCreateDecoder",
                code: 2,
            }));
        }
        let inner = OpenH264DecoderFactory.create(&DecoderConfig {
            codec: Codec::H264,
            ..*config
        })?;
        self.counters.created.fetch_add(1, Ordering::AcqRel);
        self.counters.cards.lock().unwrap().push(config.card);
        Ok(Box::new(ScriptedDecoder {
            inner,
            backend: self.backend,
            codec: config.codec,
            on_card: config.card.is_some(),
            script: self.script,
            pool: Nv12Pool::new(NV12_POOL_BUFFERS),
            counters: Arc::clone(&self.counters),
        }))
    }
}

struct ScriptedDecoder {
    inner: Box<dyn VideoDecoder>,
    backend: Backend,
    /// The codec of the label: inside it is H.264.
    codec: Codec,
    on_card: bool,
    script: Script,
    pool: Nv12Pool,
    counters: Arc<DoubleCounters>,
}

impl VideoDecoder for ScriptedDecoder {
    fn decode(&mut self, frame: &EncodedFrame) -> Result<Option<GpuFrame>, DecodeError> {
        self.counters.calls.fetch_add(1, Ordering::AcqRel);
        let failure = BackendFailure {
            backend: self.backend,
            operation: "decode",
            code: 1,
        };
        let error = match self.script {
            Script::FailsEveryFrame => Some(DecodeError::Corrupt(failure)),
            Script::NotOnTheCard if self.on_card => Some(DecodeError::NotOnTheCard(failure)),
            Script::NeverOnACard => Some(DecodeError::NotOnTheCard(failure)),
            _ => None,
        };
        if let Some(error) = error {
            self.counters.failures.fetch_add(1, Ordering::AcqRel);
            return Err(error);
        }
        let frame = EncodedFrame {
            codec: Codec::H264,
            ..frame.clone()
        };
        let Some(picture) = self.inner.decode(&frame)? else {
            return Ok(None);
        };
        let Some(planes) = picture.as_i420() else {
            return Ok(Some(picture));
        };
        // Interleaves the chroma as a hardware decoder's surface has it.
        let chroma_width = planes.chroma_width() as usize;
        let uv: Vec<u8> = planes
            .u()
            .iter()
            .zip(planes.v())
            .flat_map(|(u, v)| [*u, *v])
            .collect();
        let width = planes.width() as usize;
        let nv12 = Nv12Frame::copy_rows(
            &self.pool,
            planes.width(),
            planes.height(),
            |row| planes.y().get(row as usize * width..),
            |row| uv.get(row as usize * 2 * chroma_width..),
        );
        match nv12 {
            Ok(nv12) => Ok(Some(GpuFrame::from_nv12(nv12, picture.timestamp))),
            // As the vendor decoders do: the picture is dropped.
            Err(FrameError::PoolExhausted) => {
                self.counters.exhausted.fetch_add(1, Ordering::AcqRel);
                Ok(None)
            }
            Err(_) => Err(DecodeError::Corrupt(failure)),
        }
    }

    fn info(&self) -> DecoderInfo {
        DecoderInfo {
            backend: self.backend,
            codec: self.codec,
        }
    }
}

// --- AV1 encoder -------------------------------------------------------------

pub struct Rav1eEncoderFactory;

impl EncoderFactory for Rav1eEncoderFactory {
    fn backend(&self) -> Backend {
        Backend::Amf
    }

    fn codecs(&self) -> Option<CodecSet> {
        Some(CodecSet::of(Codec::Av1))
    }

    fn create(
        &self,
        config: &EncoderConfig,
        codec: Codec,
    ) -> Result<Box<dyn VideoEncoder>, CreateError> {
        if codec != Codec::Av1 {
            return Err(CreateError::UnsupportedCodec {
                backend: Backend::Amf,
                codec,
            });
        }
        let mut encoder = rav1e::prelude::EncoderConfig::with_speed_preset(10);
        encoder.width = config.width as usize;
        encoder.height = config.height as usize;
        encoder.bit_depth = 8;
        encoder.chroma_sampling = ChromaSampling::Cs420;
        encoder.low_latency = true;
        encoder.speed_settings.scene_detection_mode = SceneDetectionSpeed::None;
        encoder.speed_settings.rdo_lookahead_frames = 1;
        encoder.min_key_frame_interval = 0;
        encoder.max_key_frame_interval = 10_000;
        encoder.quantizer = 90;
        let context = Config::new()
            .with_encoder_config(encoder)
            .with_threads(1)
            .new_context()
            .map_err(|_| {
                CreateError::Backend(BackendFailure {
                    backend: Backend::Amf,
                    operation: "rav1e::Config::new_context",
                    code: -1,
                })
            })?;
        Ok(Box::new(Rav1eEncoder {
            context,
            width: config.width,
            height: config.height,
            next_frameno: 0,
            timestamps: HashMap::new(),
        }))
    }
}

struct Rav1eEncoder {
    context: Context<u8>,
    width: u32,
    height: u32,
    next_frameno: u64,
    /// Input frame number to timestamp, for the frames inside the encoder.
    timestamps: HashMap<u64, i64>,
}

fn rav1e_failure(operation: &'static str) -> EncodeError {
    EncodeError::Backend(BackendFailure {
        backend: Backend::Amf,
        operation,
        code: -1,
    })
}

impl VideoEncoder for Rav1eEncoder {
    fn encode(
        &mut self,
        frame: &GpuFrame,
        force_keyframe: bool,
    ) -> Result<Option<EncodedFrame>, EncodeError> {
        let Some(planes) = frame.as_i420() else {
            return Err(EncodeError::UnsupportedSurface {
                backend: Backend::Amf,
                kind: frame.surface.kind(),
            });
        };
        if (planes.width(), planes.height()) != (self.width, self.height) {
            return Err(rav1e_failure("size"));
        }
        let mut picture = self.context.new_frame();
        picture.planes[0].copy_from_raw_u8(planes.y(), planes.width() as usize, 1);
        picture.planes[1].copy_from_raw_u8(planes.u(), planes.chroma_width() as usize, 1);
        picture.planes[2].copy_from_raw_u8(planes.v(), planes.chroma_width() as usize, 1);
        let parameters = FrameParameters {
            frame_type_override: if force_keyframe {
                FrameTypeOverride::Key
            } else {
                FrameTypeOverride::No
            },
            ..FrameParameters::default()
        };
        self.context
            .send_frame((picture, Some(parameters)))
            .map_err(|_| rav1e_failure("send_frame"))?;
        self.timestamps.insert(self.next_frameno, frame.timestamp);
        self.next_frameno += 1;
        loop {
            match self.context.receive_packet() {
                Ok(packet) => {
                    let timestamp = self
                        .timestamps
                        .remove(&packet.input_frameno)
                        .unwrap_or(frame.timestamp);
                    return Ok(Some(EncodedFrame {
                        codec: Codec::Av1,
                        keyframe: packet.frame_type == FrameType::KEY,
                        timestamp,
                        data: packet.data,
                    }));
                }
                Err(EncoderStatus::Encoded) => {}
                Err(EncoderStatus::NeedMoreData) => return Ok(None),
                Err(_) => return Err(rav1e_failure("receive_packet")),
            }
        }
    }

    fn set_bitrate(&mut self, _bits_per_second: u32) {
        // Constant quantizer: the double ignores the rate.
    }

    fn info(&self) -> EncoderInfo {
        EncoderInfo {
            backend: Backend::Amf,
            codec: Codec::Av1,
            width: self.width,
            height: self.height,
        }
    }
}
