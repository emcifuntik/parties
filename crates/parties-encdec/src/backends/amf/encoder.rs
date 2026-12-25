//! The AMF encoder on Windows. See the [parent module](super) for what it
//! does.

use core::fmt;
use std::time::Instant;

use parties_amf::{
    AmfResult, Context, DxVersion, EncodeOutcome, Error as AmfError, MemoryType, PlaneType, Rate,
    RateControl, Runtime, SurfaceFormat,
};
use windows::Win32::Graphics::Direct3D11::D3D11_RESOURCE_MISC_SHARED;

use super::{AmfParameters, amf_needs_reinit, amf_parameters, encoder_codecs};
use crate::backends::d3d11::{
    self, ID3D11Device, ID3D11DeviceContext, ID3D11Texture2D, create_bgra_texture,
    immediate_context, is_on_device, texture_key,
};
use crate::backends::media_foundation::OutputQueue;
use crate::backends::vendor::{
    AskPace, Failure, InputRegistry, InputRoute, KeyframeLatch, check_memory_input,
    check_texture_input,
};
use crate::codec::{Backend, Codec, CodecSet};
use crate::config::EncoderConfig;
use crate::encoder::{EncoderInfo, VideoEncoder};
use crate::error::{CreateError, EncodeError};
use crate::frame::{EncodedFrame, GpuFrame, I420Frame, Surface};
use crate::probe::Adapter;
use crate::rate_control::make_stream_cbr_rate_control;
use crate::registry::EncoderFactory;

const BACKEND: Backend = Backend::Amf;

/// The codec of `parties-amf` for a codec of this crate.
pub(super) const fn amf_codec(codec: Codec) -> parties_amf::Codec {
    match codec {
        Codec::H264 => parties_amf::Codec::H264,
        Codec::H265 => parties_amf::Codec::Hevc,
        Codec::Av1 => parties_amf::Codec::Av1,
    }
}

/// The configuration of `parties-amf` for the parameters of
/// [`amf_parameters`]. Pure: it makes a value and touches no runtime.
#[must_use]
pub fn amf_config(parameters: &AmfParameters) -> parties_amf::EncoderConfig {
    let mut config = parties_amf::EncoderConfig::low_latency(
        amf_codec(parameters.codec),
        parameters.width,
        parameters.height,
        Rate::new(parameters.fps, 1),
        RateControl {
            target_bitrate: parameters.target_bitrate,
            peak_bitrate: parameters.peak_bitrate,
            vbv_buffer_bits: parameters.vbv_buffer_bits,
            max_frame_bits: parameters.max_frame_bits,
        },
        parameters.keyframe_interval,
    );
    config.query_timeout_ms = parameters.query_timeout_ms;
    config
}

/// What a failure of `parties-amf` means to the pipeline, before the device
/// is asked whether it was removed (which the caller does: a removed device
/// makes every failure a lost device).
#[must_use]
pub fn classify(error: &AmfError) -> Failure {
    let (operation, result) = match error {
        AmfError::NotAvailable(_) => {
            return Failure::Unavailable("the AMF runtime is missing or too old");
        }
        AmfError::Call { call, result } => (*call, *result),
        AmfError::Property { property, result } => (*property, *result),
        other => ("parties-amf", other.result().unwrap_or(AmfResult::Fail)),
    };
    match result {
        AmfResult::NotSupported
        | AmfResult::CodecNotSupported
        | AmfResult::EncoderNotPresent
        | AmfResult::DecoderNotPresent => Failure::UnsupportedCodec,
        AmfResult::InvalidResolution => Failure::UnsupportedFormat("the size is not supported"),
        other => Failure::Failed {
            operation,
            code: i64::from(other.raw()),
        },
    }
}

/// The access unit of an encoded frame.
fn access_unit(codec: Codec, unit: &parties_amf::EncodedFrame) -> EncodedFrame {
    EncodedFrame {
        codec,
        keyframe: unit.is_keyframe(),
        timestamp: unit.pts(),
        data: unit.data().to_vec(),
    }
}

/// A failure, with the device asked first.
fn failure_on(device: &ID3D11Device, failure: Failure) -> Failure {
    if d3d11::is_removed(device) {
        Failure::DeviceLost
    } else {
        failure
    }
}

/// An AMF encoder session. See the [parent module](super).
pub struct AmfEncoder {
    encoder: parties_amf::Encoder,
    context: Context,
    /// The textures wrapped without a copy, held so that their addresses
    /// stay theirs.
    inputs: InputRegistry<usize, ID3D11Texture2D>,
    staging: Option<ID3D11Texture2D>,
    d3d_context: ID3D11DeviceContext,
    device: ID3D11Device,
    outputs: OutputQueue,
    ask_pace: AskPace,
    info: EncoderInfo,
    fps: u32,
    bitrate: u32,
    vbv_sized_for: u32,
    reinit: bool,
    lost: bool,
    keyframe: KeyframeLatch,
    dropped_inputs: u64,
}

impl AmfEncoder {
    /// Makes an AMF context on the configuration's Direct3D 11 device and
    /// an encoder of `codec` on it (`AmfEncoder::init`).
    ///
    /// `config` is normalized ([`EncoderConfig::normalized`]).
    ///
    /// # Errors
    ///
    /// [`CreateError::Unavailable`] without a Direct3D 11 device in the
    /// configuration (checked before anything is loaded), without the AMF
    /// runtime, or on a device AMF cannot use (another vendor's);
    /// [`CreateError::UnsupportedCodec`] when the hardware has no encoder
    /// for the codec; [`CreateError::DeviceLost`]; the runtime's error as
    /// [`CreateError::Backend`].
    pub fn new(config: &EncoderConfig, codec: Codec) -> Result<Self, CreateError> {
        let device = d3d11::device_of(config.device.as_ref()).ok_or(CreateError::Unavailable {
            backend: BACKEND,
            reason: "the configuration has no Direct3D 11 device",
        })?;
        let error = |failure: Failure| failure_on(&device, failure).create_error(BACKEND, codec);
        let parameters = amf_parameters(config, codec);
        let runtime = Runtime::load().map_err(|e| error(classify(&e)))?;
        let context = runtime.create_context().map_err(|e| error(classify(&e)))?;
        if let Err(e) = context.init_dx11(Some(&device), DxVersion::Dx11_0) {
            return Err(match failure_on(&device, classify(&e)) {
                Failure::DeviceLost => CreateError::DeviceLost { backend: BACKEND },
                Failure::Unavailable(reason) => CreateError::Unavailable {
                    backend: BACKEND,
                    reason,
                },
                _ => CreateError::Unavailable {
                    backend: BACKEND,
                    reason: "AMF cannot use the Direct3D 11 device (not an AMD adapter?)",
                },
            });
        }
        let encoder = parties_amf::Encoder::open(&context, &amf_config(&parameters))
            .map_err(|e| error(classify(&e)))?;
        let d3d_context = immediate_context(&device).map_err(|e| {
            error(Failure::Failed {
                operation: "ID3D11Device::GetImmediateContext",
                code: i64::from(e.code().0),
            })
        })?;
        Ok(Self {
            encoder,
            context,
            inputs: InputRegistry::new(),
            staging: None,
            d3d_context,
            device,
            outputs: OutputQueue::new(),
            ask_pace: AskPace::new(Instant::now()),
            info: EncoderInfo {
                backend: BACKEND,
                codec,
                width: parameters.width,
                height: parameters.height,
            },
            fps: parameters.fps,
            bitrate: config.bitrate,
            vbv_sized_for: config.bitrate,
            reinit: false,
            lost: false,
            keyframe: KeyframeLatch::new(),
            dropped_inputs: 0,
        })
    }

    /// How many input textures are wrapped in place.
    #[must_use]
    pub fn registered_inputs(&self) -> usize {
        self.inputs.len()
    }

    /// Whether an input texture has been copied into the encoder's own.
    #[must_use]
    pub const fn copies_inputs(&self) -> bool {
        self.staging.is_some()
    }

    /// How many frames the runtime did not take because its input stayed full.
    #[must_use]
    pub const fn dropped_inputs(&self) -> u64 {
        self.dropped_inputs
    }

    /// The properties the runtime refused when the encoder was opened.
    #[must_use]
    pub fn rejected_properties(&self) -> &[parties_amf::RejectedProperty] {
        self.encoder.rejected_properties()
    }

    fn texture_failure(&self, operation: &'static str, error: &windows::core::Error) -> Failure {
        failure_on(
            &self.device,
            Failure::Failed {
                operation,
                code: i64::from(error.code().0),
            },
        )
    }

    /// The AMF surface of a texture: wrapped in place, or copied first.
    fn texture_surface(
        &mut self,
        texture: &ID3D11Texture2D,
    ) -> Result<parties_amf::Surface, Failure> {
        let key = texture_key(texture);
        let route = self.inputs.route(&key);
        // A registered texture was checked when it was registered.
        if !matches!(route, InputRoute::Registered(_)) && !is_on_device(texture, &self.device) {
            return Err(Failure::Failed {
                operation: "the texture is not on the encoder's Direct3D 11 device",
                code: -1,
            });
        }
        let wrap = |context: &Context, texture: &ID3D11Texture2D| {
            context
                .surface_from_dx11_texture(texture)
                .map_err(|e| classify(&e))
        };
        match route {
            InputRoute::Registered(_) => wrap(&self.context, texture),
            InputRoute::Register => {
                let _ = self.inputs.insert(key, texture.clone());
                wrap(&self.context, texture)
            }
            InputRoute::Copy => {
                if self.staging.is_none() {
                    let staging = create_bgra_texture(
                        &self.device,
                        self.info.width,
                        self.info.height,
                        D3D11_RESOURCE_MISC_SHARED.0 as u32,
                    )
                    .map_err(|e| self.texture_failure("CreateTexture2D", &e))?;
                    self.staging = Some(staging);
                }
                let Some(staging) = self.staging.as_ref() else {
                    return Err(Failure::Failed {
                        operation: "CreateTexture2D",
                        code: -1,
                    });
                };
                d3d11::copy_texture(&self.d3d_context, staging, texture, true);
                wrap(&self.context, staging)
            }
        }
    }

    /// An NV12 surface in system memory with the picture.
    fn memory_surface(&self, picture: &I420Frame) -> Result<parties_amf::Surface, Failure> {
        let (width, height) = (self.info.width, self.info.height);
        let mut surface = self
            .context
            .alloc_surface(MemoryType::Host, SurfaceFormat::Nv12, width, height)
            .map_err(|e| classify(&e))?;
        let short = Failure::Failed {
            operation: "AMFPlane: a row is missing",
            code: -1,
        };
        {
            let mut luma = surface.plane_mut(PlaneType::Y).ok_or(short)?;
            for (row, source) in picture.y().chunks_exact(width as usize).enumerate() {
                let target = luma.row_mut(row as u32).ok_or(short)?;
                target
                    .get_mut(..source.len())
                    .ok_or(short)?
                    .copy_from_slice(source);
            }
        }
        {
            let chroma_width = picture.chroma_width() as usize;
            let mut chroma = surface.plane_mut(PlaneType::Uv).ok_or(short)?;
            let rows = picture
                .u()
                .chunks_exact(chroma_width)
                .zip(picture.v().chunks_exact(chroma_width));
            for (row, (u, v)) in rows.enumerate() {
                let target = chroma.row_mut(row as u32).ok_or(short)?;
                let target = target.get_mut(..chroma_width * 2).ok_or(short)?;
                for ((pair, u), v) in target.chunks_exact_mut(2).zip(u).zip(v) {
                    pair[0] = *u;
                    pair[1] = *v;
                }
            }
        }
        Ok(surface)
    }

    fn submit(&mut self, frame: &GpuFrame, keyframe: bool) -> Result<(), Failure> {
        let mut surface = match &frame.surface {
            Surface::D3d11(texture) => {
                let Some(source) = d3d11::texture_of(&texture.texture) else {
                    return Err(Failure::UnsupportedFormat("not an ID3D11Texture2D"));
                };
                self.texture_surface(&source)?
            }
            Surface::I420(picture) => self.memory_surface(picture)?,
            _ => return Err(Failure::UnsupportedFormat("not a texture or a picture")),
        };
        surface.set_pts(frame.timestamp);
        let codec = self.info.codec;
        let outputs = &mut self.outputs;
        let outcome = self.encoder.encode(&surface, keyframe, |unit| {
            outputs.push(access_unit(codec, &unit));
        });
        self.ask_pace.moved(Instant::now());
        match outcome {
            Ok(EncodeOutcome::Submitted { output_failure }) => {
                if output_failure.is_some() {
                    if d3d11::is_removed(&self.device) {
                        return Err(Failure::DeviceLost);
                    }
                    // What was inside will not come: the frames after it
                    // need it.
                    self.keyframe.request();
                }
                Ok(())
            }
            Ok(EncodeOutcome::Dropped) => {
                self.dropped_inputs = self.dropped_inputs.saturating_add(1);
                // Not taken: a keyframe asked for with it is still owed.
                self.keyframe.missed(keyframe);
                Ok(())
            }
            Err(e) => Err(failure_on(&self.device, classify(&e))),
        }
    }

    /// The error of a failure. A lost device ends the encoder.
    fn fail(&mut self, failure: Failure) -> EncodeError {
        let error = failure.encode_error(BACKEND);
        if error.is_device_lost() {
            self.lost = true;
            self.context.abandon();
        }
        error
    }

    /// An access unit dropped from a full queue breaks the stream until the
    /// next keyframe.
    fn note_dropped_output(&mut self) {
        if self.outputs.take_keyframe_needed() {
            self.keyframe.request();
        }
    }
}

impl VideoEncoder for AmfEncoder {
    fn encode(
        &mut self,
        frame: &GpuFrame,
        force_keyframe: bool,
    ) -> Result<Option<EncodedFrame>, EncodeError> {
        if self.lost {
            return Err(EncodeError::DeviceLost { backend: BACKEND });
        }
        let (width, height) = (self.info.width, self.info.height);
        match &frame.surface {
            Surface::D3d11(texture) => {
                check_texture_input(BACKEND, &texture.layout, width, height)?;
                if d3d11::texture_of(&texture.texture).is_none() {
                    return Err(EncodeError::UnsupportedSurface {
                        backend: BACKEND,
                        kind: frame.surface.kind(),
                    });
                }
            }
            Surface::I420(picture) => check_memory_input(BACKEND, picture, width, height)?,
            other => {
                return Err(EncodeError::UnsupportedSurface {
                    backend: BACKEND,
                    kind: other.kind(),
                });
            }
        }
        let keyframe = self.keyframe.take(force_keyframe);
        if let Err(failure) = self.submit(frame, keyframe) {
            self.keyframe.missed(keyframe);
            return Err(self.fail(failure));
        }
        self.note_dropped_output();
        Ok(self.outputs.pop())
    }

    fn take_finished(&mut self) -> Option<EncodedFrame> {
        self.outputs.pop()
    }

    fn ask_finished(&mut self) -> Result<(), EncodeError> {
        if self.lost {
            return Err(EncodeError::DeviceLost { backend: BACKEND });
        }
        let inside = self.encoder.outstanding();
        if inside == 0 || !self.ask_pace.is_due(Instant::now()) {
            return Ok(());
        }
        let codec = self.info.codec;
        let outputs = &mut self.outputs;
        let failure = self
            .encoder
            .poll(|unit| outputs.push(access_unit(codec, &unit)));
        self.note_dropped_output();
        if self.encoder.outstanding() < inside {
            self.ask_pace.moved(Instant::now());
        }
        if failure.is_some() {
            if d3d11::is_removed(&self.device) {
                return Err(self.fail(Failure::DeviceLost));
            }
            // As after a query with a frame (`submit`).
            self.keyframe.request();
        }
        Ok(())
    }

    fn owes_keyframe(&self) -> bool {
        self.keyframe.is_owed()
    }

    fn set_bitrate(&mut self, bits_per_second: u32) {
        if self.lost || bits_per_second == self.bitrate {
            return;
        }
        let rate = make_stream_cbr_rate_control(bits_per_second, self.fps);
        let update = self.encoder.set_rate_control(RateControl {
            target_bitrate: rate.average_bitrate,
            peak_bitrate: rate.peak_bitrate,
            vbv_buffer_bits: rate.vbv_buffer_size,
            max_frame_bits: rate.max_frame_bits,
        });
        if update.target_bitrate.is_ok() {
            self.bitrate = bits_per_second;
        }
        let (reinit, sized_for) = amf_needs_reinit(
            self.info.codec == Codec::H265,
            update.vbv_buffer.is_ok(),
            bits_per_second,
            self.vbv_sized_for,
        );
        self.reinit |= reinit;
        self.vbv_sized_for = sized_for;
    }

    fn needs_reinit(&self) -> bool {
        self.reinit
    }

    fn info(&self) -> EncoderInfo {
        self.info
    }
}

impl fmt::Debug for AmfEncoder {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AmfEncoder")
            .field("info", &self.info)
            .field("bitrate", &self.bitrate)
            .field("registered_inputs", &self.inputs.len())
            .field("lost", &self.lost)
            .finish_non_exhaustive()
    }
}

/// Makes [`AmfEncoder`]s for the [`Registry`](crate::registry::Registry).
///
/// It reports every codec when the machine has an AMD adapter
/// ([`encoder_codecs`](super::encoder_codecs)); which codecs the GPU
/// encodes is found by `create`, so that listing the backends loads no
/// runtime and touches no GPU.
#[derive(Clone, Debug)]
pub struct AmfEncoderFactory {
    adapters: Vec<Adapter>,
}

impl AmfEncoderFactory {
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

impl EncoderFactory for AmfEncoderFactory {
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
        Ok(Box::new(AmfEncoder::new(config, codec)?))
    }
}
