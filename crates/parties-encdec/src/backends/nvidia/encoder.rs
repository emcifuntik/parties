//! The NVENC encoder on Windows. See the [parent module](super) for what it
//! does and where it differs from the C++.

use core::fmt;

use parties_nvcodec::Error as NvError;
use parties_nvcodec::nvenc::{
    self, BitstreamBuffer, BufferFormat, ConstantBitrate, FrameRate, Input, InputBuffer, MultiPass,
    Nvenc, Picture, PictureType, Preset, RegisteredResource, Tuning,
};

use super::{
    NvencMultiPass, NvencParameters, NvencPreset, NvencTuning, encoder_codecs, frame_timestamp,
    nvenc_parameters, nvenc_rate, nvenc_timestamp,
};
use crate::backends::d3d11::{
    self, ID3D11Device, ID3D11DeviceContext, ID3D11Texture2D, create_bgra_texture,
    immediate_context, is_on_device, texture_key,
};
use crate::backends::vendor::{
    Failure, InputRegistry, InputRoute, KeyframeLatch, check_memory_input, check_texture_input,
    needs_reinit_after_refusal,
};
use crate::codec::{Backend, Codec, CodecSet};
use crate::config::EncoderConfig;
use crate::convert::{i420_to_nv12, nv12_len};
use crate::encoder::{EncoderInfo, VideoEncoder};
use crate::error::{CreateError, EncodeError};
use crate::frame::{EncodedFrame, GpuFrame, Surface};
use crate::probe::Adapter;
use crate::registry::EncoderFactory;

const BACKEND: Backend = Backend::Nvenc;

/// The codec of `parties-nvcodec` for a codec of this crate.
const fn nv_codec(codec: Codec) -> parties_nvcodec::Codec {
    match codec {
        Codec::H264 => parties_nvcodec::Codec::H264,
        Codec::H265 => parties_nvcodec::Codec::Hevc,
        Codec::Av1 => parties_nvcodec::Codec::Av1,
    }
}

/// The configuration of `parties-nvcodec` for the parameters of
/// [`nvenc_parameters`]. Pure: it makes a value and touches no driver.
#[must_use]
pub fn nvenc_config(parameters: &NvencParameters) -> nvenc::EncoderConfig {
    let tuning = |tuning: NvencTuning| match tuning {
        NvencTuning::UltraLowLatency => Tuning::UltraLowLatency,
        NvencTuning::LowLatency => Tuning::LowLatency,
    };
    let mut config = nvenc::EncoderConfig::low_latency(
        nv_codec(parameters.codec),
        parameters.width,
        parameters.height,
        FrameRate::fps(parameters.fps),
        ConstantBitrate {
            bitrate: parameters.average_bitrate,
            buffer_bits: parameters.vbv_buffer_size,
            initial_bits: parameters.vbv_initial_delay,
        },
        parameters.gop_length,
    );
    config.preset = match parameters.preset {
        NvencPreset::P4 => Preset::P4,
    };
    config.tuning = tuning(parameters.tuning);
    config.fallback_tuning = Some(tuning(parameters.fallback_tuning));
    config.multi_pass = match parameters.multi_pass {
        NvencMultiPass::QuarterResolution => MultiPass::QuarterResolution,
    };
    config.repeat_headers = parameters.repeat_headers;
    config
}

/// Whether NVENC coded a picture a viewer can start at: an IDR picture, or
/// an I picture, as the C++ reads `pictureType` (the wrapper's own
/// `is_keyframe` counts IDR only).
#[must_use]
pub const fn picture_is_keyframe(picture: PictureType) -> bool {
    matches!(picture, PictureType::Idr | PictureType::Intra)
}

/// What a failure of `parties-nvcodec` means to the pipeline.
#[must_use]
pub fn classify(error: &NvError) -> Failure {
    if error.is_device_lost() {
        return Failure::DeviceLost;
    }
    match error {
        NvError::NotAvailable(_) => {
            Failure::Unavailable("the NVIDIA driver libraries are missing or too old")
        }
        NvError::Unsupported(_) => {
            Failure::Unavailable("the NVIDIA GPU or driver does not support this")
        }
        NvError::Nvenc { call, status, .. } => Failure::Failed {
            operation: call,
            code: i64::from(status.0),
        },
        NvError::Cuda { call, error } => Failure::Failed {
            operation: call,
            code: i64::from(error.code()),
        },
        NvError::Direct3D { call, hresult } => Failure::Failed {
            operation: call,
            code: i64::from(hresult.cast_signed()),
        },
        NvError::InvalidArgument(what) => Failure::Failed {
            operation: what,
            code: -1,
        },
        NvError::EncoderReordered => Failure::SessionLost {
            operation: "NvEncEncodePicture",
            code: -1,
        },
        NvError::UnsupportedStream(reason) => Failure::UnsupportedFormat(reason),
        _ => Failure::Failed {
            operation: "parties-nvcodec",
            code: -1,
        },
    }
}

fn create_error(error: &NvError, codec: Codec) -> CreateError {
    classify(error).create_error(BACKEND, codec)
}

/// The texture the encoder copies an unregistered input into, registered
/// once.
struct Staging {
    // Declared first, so the registration goes before the texture it
    // refers to (it holds its own reference too).
    registered: RegisteredResource,
    texture: ID3D11Texture2D,
}

/// An NVENC session. See the [parent module](super).
pub struct NvencEncoder {
    // The registrations and buffers are dropped before the encoder; the
    // wrapper allows either order.
    inputs: InputRegistry<usize, RegisteredResource>,
    staging: Option<Staging>,
    memory: Option<InputBuffer>,
    bitstream: BitstreamBuffer,
    encoder: nvenc::Encoder,
    context: ID3D11DeviceContext,
    device: ID3D11Device,
    info: EncoderInfo,
    fps: u32,
    bitrate: u32,
    vbv_sized_for: u32,
    reinit: bool,
    lost: bool,
    keyframe: KeyframeLatch,
    nv12: Vec<u8>,
}

impl NvencEncoder {
    /// Opens a session on the configuration's Direct3D 11 device and
    /// configures it for `codec` (`NvencEncoder::init`).
    ///
    /// `config` is normalized ([`EncoderConfig::normalized`]).
    ///
    /// # Errors
    ///
    /// [`CreateError::Unavailable`] without a Direct3D 11 device in the
    /// configuration (checked before anything is loaded), without the
    /// NVIDIA libraries, or on a device of another vendor;
    /// [`CreateError::UnsupportedCodec`] when the driver does not list the
    /// codec or its ARGB input; [`CreateError::UnsupportedSize`] beyond the
    /// driver's limits; [`CreateError::DeviceLost`]; and the driver's error
    /// as [`CreateError::Backend`].
    pub fn new(config: &EncoderConfig, codec: Codec) -> Result<Self, CreateError> {
        let device = d3d11::device_of(config.device.as_ref()).ok_or(CreateError::Unavailable {
            backend: BACKEND,
            reason: "the configuration has no Direct3D 11 device",
        })?;
        let parameters = nvenc_parameters(config, codec);
        let nvenc = Nvenc::load().map_err(|error| create_error(&error, codec))?;
        let session = nvenc
            .open_session_d3d11(&device)
            .map_err(|error| create_error(&error, codec))?;

        let wanted = nv_codec(codec);
        let listed = session
            .codecs()
            .map_err(|error| create_error(&error, codec))?;
        if !listed.contains(&wanted) {
            return Err(CreateError::UnsupportedCodec {
                backend: BACKEND,
                codec,
            });
        }
        let formats = session
            .input_formats(wanted)
            .map_err(|error| create_error(&error, codec))?;
        if !formats.contains(&BufferFormat::Argb) {
            return Err(CreateError::UnsupportedCodec {
                backend: BACKEND,
                codec,
            });
        }
        let capabilities = session
            .capabilities(wanted)
            .map_err(|error| create_error(&error, codec))?;
        let (width, height) = (parameters.width, parameters.height);
        if width > capabilities.max_width
            || height > capabilities.max_height
            || width < capabilities.min_width
            || height < capabilities.min_height
        {
            return Err(CreateError::UnsupportedSize {
                backend: BACKEND,
                width,
                height,
            });
        }

        let encoder = session
            .into_encoder(&nvenc_config(&parameters))
            .map_err(|error| create_error(&error, codec))?;
        let bitstream = encoder
            .create_bitstream_buffer()
            .map_err(|error| create_error(&error, codec))?;
        let context = immediate_context(&device).map_err(|error| {
            Failure::Failed {
                operation: "ID3D11Device::GetImmediateContext",
                code: i64::from(error.code().0),
            }
            .create_error(BACKEND, codec)
        })?;
        Ok(Self {
            inputs: InputRegistry::new(),
            staging: None,
            memory: None,
            bitstream,
            encoder,
            context,
            device,
            info: EncoderInfo {
                backend: BACKEND,
                codec,
                width,
                height,
            },
            fps: parameters.fps,
            bitrate: config.bitrate,
            vbv_sized_for: config.bitrate,
            reinit: false,
            lost: false,
            keyframe: KeyframeLatch::new(),
            nv12: Vec::new(),
        })
    }

    /// How many input textures are registered and read in place.
    #[must_use]
    pub fn registered_inputs(&self) -> usize {
        self.inputs.len()
    }

    /// Whether an unregistered texture has been copied: the encoder made
    /// its own copy target.
    #[must_use]
    pub const fn copies_inputs(&self) -> bool {
        self.staging.is_some()
    }

    /// The tuning the driver took: ultra-low latency, or low latency when it
    /// refused that one.
    #[must_use]
    pub fn tuning_is_ultra_low_latency(&self) -> bool {
        self.encoder.tuning() == Tuning::UltraLowLatency
    }

    fn fail(&mut self, failure: Failure) -> EncodeError {
        let error = failure.encode_error(BACKEND);
        if error.is_device_lost() {
            self.lost = true;
        }
        error
    }

    fn texture_failure(operation: &'static str, error: &windows::core::Error) -> Failure {
        let code = error.code().0;
        if crate::backends::hresult::is_device_lost(code) {
            Failure::DeviceLost
        } else {
            Failure::Failed {
                operation,
                code: i64::from(code),
            }
        }
    }

    /// Encodes `input` with the session; the bitstream becomes the access
    /// unit of the frame.
    fn encode_input(
        encoder: &mut nvenc::Encoder,
        bitstream: &mut BitstreamBuffer,
        input: Input<'_>,
        codec: Codec,
        timestamp: i64,
        keyframe: bool,
    ) -> Result<EncodedFrame, Failure> {
        let picture = Picture {
            timestamp: nvenc_timestamp(timestamp),
            force_keyframe: keyframe,
        };
        let coded = encoder
            .encode(input, bitstream, &picture)
            .map_err(|error| classify(&error))?;
        Ok(EncodedFrame {
            codec,
            keyframe: picture_is_keyframe(coded.picture_type()),
            timestamp: frame_timestamp(coded.timestamp()),
            data: coded.to_vec(),
        })
    }

    fn encode_texture(
        &mut self,
        texture: &ID3D11Texture2D,
        timestamp: i64,
        keyframe: bool,
    ) -> Result<EncodedFrame, Failure> {
        let key = texture_key(texture);
        let route = self.inputs.route(&key);
        // A registered texture was checked when it was registered.
        if !matches!(route, InputRoute::Registered(_)) && !is_on_device(texture, &self.device) {
            return Err(Failure::Failed {
                operation: "the texture is not on the encoder's Direct3D 11 device",
                code: -1,
            });
        }
        let codec = self.info.codec;
        match route {
            InputRoute::Registered(index) => {
                let registered = self.inputs.get(index).ok_or(Failure::Failed {
                    operation: "the registration table",
                    code: -1,
                })?;
                Self::encode_input(
                    &mut self.encoder,
                    &mut self.bitstream,
                    Input::Resource(registered),
                    codec,
                    timestamp,
                    keyframe,
                )
            }
            InputRoute::Register => {
                let registered = self
                    .encoder
                    .register_d3d11_texture(texture, BufferFormat::Argb)
                    .map_err(|error| classify(&error))?;
                let index = self
                    .inputs
                    .insert(key, registered)
                    .map_err(|_| Failure::Failed {
                        operation: "the registration table",
                        code: -1,
                    })?;
                let registered = self.inputs.get(index).ok_or(Failure::Failed {
                    operation: "the registration table",
                    code: -1,
                })?;
                Self::encode_input(
                    &mut self.encoder,
                    &mut self.bitstream,
                    Input::Resource(registered),
                    codec,
                    timestamp,
                    keyframe,
                )
            }
            InputRoute::Copy => {
                if self.staging.is_none() {
                    let (width, height) = (self.info.width, self.info.height);
                    let staging = create_bgra_texture(&self.device, width, height, 0)
                        .map_err(|error| Self::texture_failure("CreateTexture2D", &error))?;
                    let registered = self
                        .encoder
                        .register_d3d11_texture(&staging, BufferFormat::Argb)
                        .map_err(|error| classify(&error))?;
                    self.staging = Some(Staging {
                        registered,
                        texture: staging,
                    });
                }
                let Some(staging) = self.staging.as_ref() else {
                    return Err(Failure::Failed {
                        operation: "CreateTexture2D",
                        code: -1,
                    });
                };
                d3d11::copy_texture(&self.context, &staging.texture, texture, false);
                Self::encode_input(
                    &mut self.encoder,
                    &mut self.bitstream,
                    Input::Resource(&staging.registered),
                    codec,
                    timestamp,
                    keyframe,
                )
            }
        }
    }

    fn encode_memory(
        &mut self,
        picture: &crate::frame::I420Frame,
        timestamp: i64,
        keyframe: bool,
    ) -> Result<EncodedFrame, Failure> {
        let (width, height) = (self.info.width, self.info.height);
        if self.memory.is_none() {
            self.memory = Some(
                self.encoder
                    .create_input_buffer(BufferFormat::Nv12)
                    .map_err(|error| classify(&error))?,
            );
        }
        self.nv12.resize(nv12_len(width, height), 0);
        i420_to_nv12(picture, &mut self.nv12).ok_or(Failure::Failed {
            operation: "i420_to_nv12",
            code: -1,
        })?;
        let luma_len = width as usize * height as usize;
        let (luma, chroma) = self.nv12.split_at(luma_len);
        let row = width as usize;
        let Some(memory) = self.memory.as_mut() else {
            return Err(Failure::Failed {
                operation: "NvEncCreateInputBuffer",
                code: -1,
            });
        };
        memory
            .write_nv12(luma, row, chroma, row)
            .map_err(|error| classify(&error))?;
        let codec = self.info.codec;
        Self::encode_input(
            &mut self.encoder,
            &mut self.bitstream,
            Input::Buffer(memory),
            codec,
            timestamp,
            keyframe,
        )
    }
}

impl VideoEncoder for NvencEncoder {
    fn encode(
        &mut self,
        frame: &GpuFrame,
        force_keyframe: bool,
    ) -> Result<Option<EncodedFrame>, EncodeError> {
        if self.lost {
            return Err(EncodeError::DeviceLost { backend: BACKEND });
        }
        let (width, height) = (self.info.width, self.info.height);
        let result = match &frame.surface {
            Surface::D3d11(texture) => {
                check_texture_input(BACKEND, &texture.layout, width, height)?;
                let Some(source) = d3d11::texture_of(&texture.texture) else {
                    return Err(EncodeError::UnsupportedSurface {
                        backend: BACKEND,
                        kind: frame.surface.kind(),
                    });
                };
                let keyframe = self.keyframe.take(force_keyframe);
                self.encode_texture(&source, frame.timestamp, keyframe)
                    .map_err(|failure| (failure, keyframe))
            }
            Surface::I420(picture) => {
                check_memory_input(BACKEND, picture, width, height)?;
                let keyframe = self.keyframe.take(force_keyframe);
                self.encode_memory(picture, frame.timestamp, keyframe)
                    .map_err(|failure| (failure, keyframe))
            }
            other => {
                return Err(EncodeError::UnsupportedSurface {
                    backend: BACKEND,
                    kind: other.kind(),
                });
            }
        };
        match result {
            Ok(unit) => Ok(Some(unit)),
            Err((failure, keyframe)) => {
                self.keyframe.missed(keyframe);
                Err(self.fail(failure))
            }
        }
    }

    fn set_bitrate(&mut self, bits_per_second: u32) {
        if self.lost || bits_per_second == self.bitrate {
            return;
        }
        let (bitrate, buffer_bits, initial_bits) = nvenc_rate(bits_per_second, self.fps);
        let rate = ConstantBitrate {
            bitrate,
            buffer_bits,
            initial_bits,
        };
        match self.encoder.set_bitrate(rate) {
            Ok(()) => {
                self.bitrate = bits_per_second;
                self.vbv_sized_for = bits_per_second;
            }
            Err(error) => {
                if classify(&error) == Failure::DeviceLost {
                    self.lost = true;
                } else {
                    // The wrapper kept the old rate, as the C++ rolls back.
                    self.reinit |=
                        needs_reinit_after_refusal(false, bits_per_second, self.vbv_sized_for);
                }
            }
        }
    }

    fn needs_reinit(&self) -> bool {
        self.reinit
    }

    fn info(&self) -> EncoderInfo {
        self.info
    }
}

impl fmt::Debug for NvencEncoder {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("NvencEncoder")
            .field("info", &self.info)
            .field("bitrate", &self.bitrate)
            .field("registered_inputs", &self.inputs.len())
            .field("lost", &self.lost)
            .finish_non_exhaustive()
    }
}

/// Makes [`NvencEncoder`]s for the [`Registry`](crate::registry::Registry).
///
/// It reports every codec when the machine has an NVIDIA adapter
/// ([`encoder_codecs`](super::encoder_codecs)); which codecs the GPU
/// encodes is asked of the driver by `create`, so that listing the backends
/// loads no library and touches no GPU.
#[derive(Clone, Debug)]
pub struct NvencEncoderFactory {
    adapters: Vec<Adapter>,
}

impl NvencEncoderFactory {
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

impl EncoderFactory for NvencEncoderFactory {
    fn backend(&self) -> Backend {
        BACKEND
    }

    fn codecs(&self) -> Option<CodecSet> {
        encoder_codecs(&self.adapters)
    }

    fn create(
        &self,
        config: &EncoderConfig,
        codec: Codec,
    ) -> Result<Box<dyn VideoEncoder>, CreateError> {
        Ok(Box::new(NvencEncoder::new(config, codec)?))
    }
}
