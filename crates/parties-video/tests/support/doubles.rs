//! Codec test doubles, registered under the names of vendor backends so
//! that the selection tries them first:
//!
//! - [`FailingEncoderFactory`] (as NVENC): OpenH264 that fails mid-stream;
//! - [`FailingDecoderFactory`] (as NVDEC): OpenH264 that fails mid-stream;
//! - [`Rav1eEncoderFactory`] (as AMF): a software AV1 encoder made of the
//!   `rav1e` dev-dependency, since `parties-encdec` registers none.

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use parties_encdec::backends::openh264::{OpenH264DecoderFactory, OpenH264EncoderFactory};
use parties_encdec::{
    Backend, BackendFailure, Codec, CodecSet, CreateError, DecodeError, DecoderConfig,
    DecoderFactory, DecoderInfo, EncodeError, EncodedFrame, EncoderConfig, EncoderFactory,
    EncoderInfo, GpuFrame, VideoDecoder, VideoEncoder,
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
    pub created: AtomicU64,
    pub calls: AtomicU64,
    pub failures: AtomicU64,
}

impl DoubleCounters {
    pub fn created(&self) -> u64 {
        self.created.load(Ordering::Acquire)
    }
    pub fn failures(&self) -> u64 {
        self.failures.load(Ordering::Acquire)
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
