//! The Media Foundation encoder (`MftEncoder`). See the
//! [module documentation](super).

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread::JoinHandle;
use std::time::Instant;

use windows::Win32::Graphics::Direct3D11::{ID3D11Device, ID3D11Multithread, ID3D11Texture2D};
use windows::Win32::Media::MediaFoundation::{
    CLSID_VideoProcessorMFT, CODECAPI_AVEncCommonBufferSize, CODECAPI_AVEncCommonMeanBitRate,
    CODECAPI_AVEncCommonQualityVsSpeed, CODECAPI_AVEncCommonRateControlMode,
    CODECAPI_AVEncMPVDefaultBPictureCount, CODECAPI_AVEncMPVGOPSize,
    CODECAPI_AVEncVideoForceKeyFrame, CODECAPI_AVLowLatencyMode,
    CODECAPI_VideoEncoderDisplayContentType, ICodecAPI, IMFDXGIDeviceManager,
    IMFMediaEventGenerator, IMFSample, IMFShutdown, IMFTransform,
    MEDIA_EVENT_GENERATOR_GET_EVENT_FLAGS, METransformDrainComplete, METransformHaveOutput,
    METransformNeedInput, MF_E_NOTACCEPTING, MF_MT_AVG_BITRATE, MF_TRANSFORM_ASYNC,
    MF_TRANSFORM_ASYNC_UNLOCK, MFCreateDXGIDeviceManager, MFCreateDXGISurfaceBuffer,
    MFCreateMemoryBuffer, MFCreateSample, MFSampleExtension_CleanPoint, MFT_CATEGORY_VIDEO_ENCODER,
    MFT_ENUM_FLAG_HARDWARE, MFT_ENUM_FLAG_SORTANDFILTER, MFT_MESSAGE_COMMAND_DRAIN,
    MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, MFT_MESSAGE_NOTIFY_END_OF_STREAM,
    MFT_MESSAGE_NOTIFY_START_OF_STREAM, MFT_MESSAGE_SET_D3D_MANAGER, MFT_OUTPUT_DATA_BUFFER,
    MFVideoFormat_ARGB32, MFVideoFormat_NV12, eAVEncCommonRateControlMode_CBR,
};
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance};
use windows::core::Interface;

use super::com::{self, MfRuntime, Shared, failure};
use super::{
    AsyncFeed, ENCODER_LOOP_EXIT_TIMEOUT, MAX_QUEUED_OUTPUTS, OutputQueue, frame_duration_100ns,
    needs_reinit_after_rate_update, output_wait, vbv_bytes,
};
use crate::backends::d3d11;
use crate::bitstream::annexb::strip_filler_nal_units;
use crate::codec::{Backend, Codec, CodecSet};
use crate::config::{EncoderConfig, keyframe_interval_frames};
use crate::convert::{i420_to_nv12, nv12_len};
use crate::encoder::{EncoderInfo, VideoEncoder};
use crate::error::{BackendFailure, CreateError, EncodeError};
use crate::frame::{EncodedFrame, GpuFrame, I420Frame, PixelFormat, Surface, SurfaceKind};
use crate::limits::MAX_ENCODED_FRAME_BYTES;
use crate::probe::Adapter;
use crate::rate_control::make_stream_cbr_rate_control;
use crate::registry::EncoderFactory;

/// The state the event loop and `encode` share, under one lock.
struct State {
    feed: AsyncFeed<Shared<IMFSample>>,
    outputs: OutputQueue,
    /// The event loop runs (always false for a synchronous transform).
    running: bool,
    /// The event loop has left.
    loop_exited: bool,
    /// A call into the transform reported a lost device.
    device_lost: bool,
}

/// What the encoder and its event thread share.
struct Inner {
    codec: Codec,
    transform: Shared<IMFTransform>,
    codec_api: Option<Shared<ICodecAPI>>,
    state: Mutex<State>,
    /// Signalled when an access unit is queued and when the loop leaves.
    changed: Condvar,
    force_keyframe: AtomicBool,
    /// Declared last: Media Foundation stops after every object above is
    /// released.
    _runtime: MfRuntime,
}

impl Inner {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Feeds the frames that meet a request (`feed_pending_input`).
    fn feed<'a>(&'a self, mut state: MutexGuard<'a, State>) {
        if !state.feed.begin_feeding() {
            return;
        }
        loop {
            if !state.running {
                break;
            }
            let Some(sample) = state.feed.take_next() else {
                break;
            };
            drop(state);
            let lost = self.submit(&sample.0);
            state = self.lock();
            state.device_lost |= lost;
        }
        state.feed.end_feeding();
    }

    /// Forces a keyframe when one is owed, then `ProcessInput`
    /// (`submit_input`). Returns whether the device is lost.
    fn submit(&self, sample: &IMFSample) -> bool {
        self.apply_forced_keyframe();
        // SAFETY: a live transform and sample.
        #[allow(unsafe_code)]
        let result = unsafe { self.transform.0.ProcessInput(0, sample, 0) };
        result.is_err_and(|error| com::device_lost(&error))
    }

    fn apply_forced_keyframe(&self) {
        if self.force_keyframe.swap(false, Ordering::AcqRel)
            && let Some(api) = &self.codec_api
        {
            // A refusal is what the C++ logs; the frame goes out as a
            // delta frame.
            let _ = com::set_u32(&api.0, &CODECAPI_AVEncVideoForceKeyFrame, 1);
        }
    }

    /// Up to `max` calls of `ProcessOutput` (`collect_output`); `None`
    /// collects until the transform needs more input, at most
    /// [`MAX_QUEUED_OUTPUTS`] calls.
    fn collect(&self, max: Option<usize>) {
        let mut data = Vec::new();
        let mut filtered = Vec::new();
        let mut calls = 0_usize;
        // Bounded even when the transform never says it needs input.
        let max = max.unwrap_or(MAX_QUEUED_OUTPUTS);
        while calls < max {
            calls += 1;
            let mut buffers = [MFT_OUTPUT_DATA_BUFFER::default()];
            let mut status = 0_u32;
            // SAFETY: a live transform; the buffer array and status are
            // valid for the call. The transform provides the sample (the
            // C++ passes none in either).
            #[allow(unsafe_code)]
            let result = unsafe {
                self.transform
                    .0
                    .ProcessOutput(0, &mut buffers, &raw mut status)
            };
            let [buffer] = &mut buffers;
            // Ours to release, whatever the result.
            let sample = core::mem::ManuallyDrop::into_inner(core::mem::take(&mut buffer.pSample));
            drop(core::mem::ManuallyDrop::into_inner(core::mem::take(
                &mut buffer.pEvents,
            )));
            if let Err(error) = result {
                if com::device_lost(&error) {
                    self.lock().device_lost = true;
                }
                // `MF_E_TRANSFORM_NEED_MORE_INPUT` or a failure: stop.
                break;
            }
            let Some(sample) = sample else {
                continue;
            };
            match com::copy_sample(&sample, MAX_ENCODED_FRAME_BYTES, &mut data) {
                Ok(true) if !data.is_empty() => {}
                // Empty, too large or unreadable: nothing to send. A
                // dropped access unit breaks the stream after it, so the
                // next frame is a keyframe.
                _ => {
                    self.force_keyframe.store(true, Ordering::Release);
                    continue;
                }
            }
            // SAFETY: plain attribute reads on a live sample.
            #[allow(unsafe_code)]
            let (keyframe, timestamp) = unsafe {
                (
                    sample
                        .GetUINT32(&MFSampleExtension_CleanPoint)
                        .is_ok_and(|clean| clean != 0),
                    sample.GetSampleTime().unwrap_or(0),
                )
            };
            let bytes = if strip_filler_nal_units(self.codec, &data, &mut filtered) {
                core::mem::take(&mut filtered)
            } else {
                core::mem::take(&mut data)
            };
            let mut state = self.lock();
            state.outputs.push(EncodedFrame {
                codec: self.codec,
                keyframe,
                timestamp,
                data: bytes,
            });
            if state.outputs.take_keyframe_needed() {
                self.force_keyframe.store(true, Ordering::Release);
            }
            drop(state);
            self.changed.notify_all();
        }
    }
}

/// The loop of the asynchronous transform's events (`encoder_loop`).
fn event_loop(inner: &Inner, events: &IMFMediaEventGenerator) {
    loop {
        // SAFETY: a live event generator; a blocking wait, ended by an
        // event or by `IMFShutdown` (see `Drop for MftEncoder`).
        #[allow(unsafe_code)]
        let event = unsafe { events.GetEvent(MEDIA_EVENT_GENERATOR_GET_EVENT_FLAGS(0)) };
        let Ok(event) = event else {
            break;
        };
        // SAFETY: a live event.
        #[allow(unsafe_code)]
        let Ok(kind) = (unsafe { event.GetType() }) else {
            continue;
        };
        if kind == METransformNeedInput.0 as u32 {
            let mut state = inner.lock();
            state.feed.request();
            inner.feed(state);
        } else if kind == METransformHaveOutput.0 as u32 {
            // Exactly one `ProcessOutput` per `METransformHaveOutput`.
            inner.collect(Some(1));
        } else if kind == METransformDrainComplete.0 as u32 {
            break;
        }
    }
    let mut state = inner.lock();
    state.loop_exited = true;
    // A dead loop takes no more input; `encode` reports it.
    state.running = false;
    drop(state);
    inner.changed.notify_all();
}

/// The video processor that turns the caller's BGRA textures into NV12
/// of the encoded size (`create_color_converter`).
struct Converter {
    transform: Shared<IMFTransform>,
}

impl Converter {
    fn new(
        manager: &IMFDXGIDeviceManager,
        input: (u32, u32),
        output: (u32, u32),
    ) -> Result<Self, BackendFailure> {
        // SAFETY: plain COM creation.
        #[allow(unsafe_code)]
        let transform: IMFTransform =
            unsafe { CoCreateInstance(&CLSID_VideoProcessorMFT, None, CLSCTX_INPROC_SERVER) }
                .map_err(|error| failure("CoCreateInstance(VideoProcessorMFT)", &error))?;
        let input_type = com::video_type(MFVideoFormat_ARGB32, input.0, input.1, None)?;
        let output_type = com::video_type(MFVideoFormat_NV12, output.0, output.1, None)?;
        // SAFETY: the manager outlives the transform's use of it (it is
        // held by the encoder, which drops the converter first); the media
        // types are live.
        #[allow(unsafe_code)]
        unsafe {
            // The C++ does not check this one either: a converter without
            // the manager fails at the first frame.
            let _ =
                transform.ProcessMessage(MFT_MESSAGE_SET_D3D_MANAGER, manager.as_raw() as usize);
            transform
                .SetInputType(0, &input_type, 0)
                .map_err(|error| failure("SetInputType(converter)", &error))?;
            transform
                .SetOutputType(0, &output_type, 0)
                .map_err(|error| failure("SetOutputType(converter)", &error))?;
        }
        Ok(Self {
            transform: Shared(transform),
        })
    }

    /// One BGRA texture in, one NV12 sample out.
    fn convert(&self, texture: &ID3D11Texture2D) -> windows::core::Result<Option<IMFSample>> {
        // SAFETY: a live texture of the device the manager shares, and a
        // live transform; the output buffer is released below whatever the
        // result.
        #[allow(unsafe_code)]
        unsafe {
            let buffer = MFCreateDXGISurfaceBuffer(&ID3D11Texture2D::IID, texture, 0, false)?;
            let sample = MFCreateSample()?;
            sample.AddBuffer(&buffer)?;
            self.transform.0.ProcessInput(0, &sample, 0)?;
            let mut buffers = [MFT_OUTPUT_DATA_BUFFER::default()];
            let mut status = 0_u32;
            let result = self
                .transform
                .0
                .ProcessOutput(0, &mut buffers, &raw mut status);
            let [out] = &mut buffers;
            let sample = core::mem::ManuallyDrop::into_inner(core::mem::take(&mut out.pSample));
            drop(core::mem::ManuallyDrop::into_inner(core::mem::take(
                &mut out.pEvents,
            )));
            result?;
            Ok(sample)
        }
    }
}

/// The Media Foundation hardware encoder (`MftEncoder`). See the
/// [module documentation](super).
pub struct MftEncoder {
    thread: Option<JoinHandle<()>>,
    asynchronous: bool,
    converter: Option<Converter>,
    _manager: Shared<IMFDXGIDeviceManager>,
    width: u32,
    height: u32,
    input_width: u32,
    input_height: u32,
    fps: u32,
    /// The bitrate the VBV was last sized for.
    vbv_sized_for: u32,
    reinit: bool,
    nv12: Vec<u8>,
    /// Last: it holds the Media Foundation runtime, which stops after the
    /// converter and the device manager above are released.
    inner: Arc<Inner>,
}

impl MftEncoder {
    /// Makes the first hardware encoder of `codec` on the device of
    /// `config` (`MftEncoder::init` with one codec).
    ///
    /// # Errors
    ///
    /// [`CreateError::Unavailable`] without a Direct3D 11 device or without
    /// a hardware encoder of the codec; [`CreateError::DeviceLost`] when the
    /// device is gone; [`CreateError::Backend`] when a Media Foundation call
    /// fails.
    pub fn new(config: &EncoderConfig, codec: Codec) -> Result<Self, CreateError> {
        let config = config.normalized()?;
        let Some(device) = d3d11::device_of(config.device.as_ref()) else {
            return Err(CreateError::Unavailable {
                backend: Backend::MediaFoundation,
                reason: "the encoder needs a Direct3D 11 device",
            });
        };
        let runtime = MfRuntime::start()?;
        let manager = device_manager(&device)?;
        let Some(transform) = com::first_transform(
            MFT_CATEGORY_VIDEO_ENCODER,
            MFT_ENUM_FLAG_HARDWARE | MFT_ENUM_FLAG_SORTANDFILTER,
            None,
            Some(com::subtype(codec)),
        )?
        else {
            return Err(CreateError::Unavailable {
                backend: Backend::MediaFoundation,
                reason: "no hardware encoder of the codec",
            });
        };
        let asynchronous = unlock_async(&transform);
        let codec_api = transform.cast::<ICodecAPI>().ok();
        configure(&transform, &manager, codec_api.as_ref(), codec, &config)?;
        let converter = Converter::new(
            &manager,
            (config.input_width, config.input_height),
            (config.width, config.height),
        )?;
        // SAFETY: a configured, live transform.
        #[allow(unsafe_code)]
        unsafe {
            transform
                .ProcessMessage(MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, 0)
                .map_err(|error| failure("BEGIN_STREAMING", &error))?;
            transform
                .ProcessMessage(MFT_MESSAGE_NOTIFY_START_OF_STREAM, 0)
                .map_err(|error| failure("START_OF_STREAM", &error))?;
        }
        let events = if asynchronous {
            transform.cast::<IMFMediaEventGenerator>().ok()
        } else {
            None
        };
        let asynchronous = events.is_some();
        let inner = Arc::new(Inner {
            codec,
            transform: Shared(transform),
            codec_api: codec_api.map(Shared),
            state: Mutex::new(State {
                feed: AsyncFeed::new(),
                outputs: OutputQueue::new(),
                running: asynchronous,
                loop_exited: !asynchronous,
                device_lost: false,
            }),
            changed: Condvar::new(),
            force_keyframe: AtomicBool::new(false),
            _runtime: runtime,
        });
        let thread = match events {
            Some(events) => {
                let events = Shared(events);
                let loop_inner = Arc::clone(&inner);
                let spawned = std::thread::Builder::new()
                    .name("mft-encoder".into())
                    .spawn(move || {
                        // The whole wrapper moves in, not just its field.
                        let events = events;
                        event_loop(&loop_inner, &events.0);
                    });
                match spawned {
                    Ok(handle) => Some(handle),
                    Err(_) => {
                        return Err(BackendFailure {
                            backend: Backend::MediaFoundation,
                            operation: "spawn the event thread",
                            code: -1,
                        }
                        .into());
                    }
                }
            }
            None => None,
        };
        let bitrate = make_stream_cbr_rate_control(config.bitrate, config.fps).average_bitrate;
        Ok(Self {
            inner,
            thread,
            asynchronous,
            converter: Some(converter),
            _manager: Shared(manager),
            width: config.width,
            height: config.height,
            input_width: config.input_width,
            input_height: config.input_height,
            fps: config.fps,
            vbv_sized_for: bitrate,
            reinit: false,
            nv12: Vec::new(),
        })
    }

    const fn wrong_size(&self, width: u32, height: u32) -> EncodeError {
        EncodeError::FrameSize {
            backend: Backend::MediaFoundation,
            expected_width: self.input_width,
            expected_height: self.input_height,
            width,
            height,
        }
    }

    /// The NV12 sample of a frame: through the converter for a texture,
    /// converted on the CPU for an I420 picture of the encoded size.
    fn sample_of(&mut self, frame: &GpuFrame) -> Result<IMFSample, EncodeError> {
        let mf_error = |operation: &'static str, error: windows::core::Error| {
            if com::device_lost(&error) {
                EncodeError::DeviceLost {
                    backend: Backend::MediaFoundation,
                }
            } else {
                EncodeError::Backend(failure(operation, &error))
            }
        };
        match &frame.surface {
            Surface::D3d11(texture) => {
                let layout = texture.layout;
                let unsupported = EncodeError::UnsupportedSurface {
                    backend: Backend::MediaFoundation,
                    kind: SurfaceKind::D3d11,
                };
                if layout.format != PixelFormat::Bgra8 {
                    return Err(unsupported);
                }
                if (layout.surface_width, layout.surface_height)
                    != (self.input_width, self.input_height)
                    || layout.crop_x != 0
                    || layout.crop_y != 0
                {
                    return Err(self.wrong_size(layout.surface_width, layout.surface_height));
                }
                let (Some(converter), Some(source)) =
                    (self.converter.as_ref(), d3d11::texture_of(&texture.texture))
                else {
                    return Err(unsupported);
                };
                converter
                    .convert(&source)
                    .map_err(|error| mf_error("convert", error))?
                    .ok_or(EncodeError::Backend(BackendFailure {
                        backend: Backend::MediaFoundation,
                        operation: "convert",
                        code: -1,
                    }))
            }
            Surface::I420(picture) => self.memory_sample(picture),
            other => Err(EncodeError::UnsupportedSurface {
                backend: Backend::MediaFoundation,
                kind: other.kind(),
            }),
        }
    }

    fn memory_sample(&mut self, picture: &I420Frame) -> Result<IMFSample, EncodeError> {
        if (picture.width(), picture.height()) != (self.width, self.height) {
            return Err(EncodeError::FrameSize {
                backend: Backend::MediaFoundation,
                expected_width: self.width,
                expected_height: self.height,
                width: picture.width(),
                height: picture.height(),
            });
        }
        let len = nv12_len(self.width, self.height);
        self.nv12.resize(len, 0);
        let failed = |operation| {
            EncodeError::Backend(BackendFailure {
                backend: Backend::MediaFoundation,
                operation,
                code: -1,
            })
        };
        i420_to_nv12(picture, &mut self.nv12).ok_or_else(|| failed("i420_to_nv12"))?;
        let Ok(len32) = u32::try_from(len) else {
            return Err(failed("MFCreateMemoryBuffer"));
        };
        let nv12 = &self.nv12;
        let build = || -> windows::core::Result<Option<IMFSample>> {
            // SAFETY: plain creation calls.
            #[allow(unsafe_code)]
            let buffer = unsafe { MFCreateMemoryBuffer(len32) }?;
            let written = com::with_locked_mut(&buffer, |bytes| {
                let target = bytes.get_mut(..nv12.len())?;
                target.copy_from_slice(nv12);
                Some(len32)
            })?;
            if written.is_none() {
                return Ok(None);
            }
            // SAFETY: plain creation and attribute calls.
            #[allow(unsafe_code)]
            unsafe {
                let sample = MFCreateSample()?;
                sample.AddBuffer(&buffer)?;
                Ok(Some(sample))
            }
        };
        build()
            .map_err(|error| EncodeError::Backend(failure("MFCreateMemoryBuffer", &error)))?
            .ok_or_else(|| failed("MFCreateMemoryBuffer"))
    }

    /// The oldest access unit, waiting up to one frame interval for one
    /// in asynchronous mode.
    fn next_output(&self) -> Result<Option<EncodedFrame>, EncodeError> {
        let deadline = Instant::now() + output_wait(self.fps);
        let mut state = self.inner.lock();
        loop {
            if state.device_lost {
                return Err(EncodeError::DeviceLost {
                    backend: Backend::MediaFoundation,
                });
            }
            if let Some(frame) = state.outputs.pop() {
                return Ok(Some(frame));
            }
            if !self.asynchronous || !state.running {
                return Ok(None);
            }
            let now = Instant::now();
            if now >= deadline {
                return Ok(None);
            }
            state = self
                .inner
                .changed
                .wait_timeout(state, deadline - now)
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
    }
}

/// `MFCreateDXGIDeviceManager` and `ResetDevice` with the caller's device.
fn device_manager(device: &ID3D11Device) -> Result<IMFDXGIDeviceManager, CreateError> {
    // The device is used from the caller's thread, the event thread and
    // Media Foundation's own: Microsoft asks for multithread protection on
    // a device shared through the manager.
    if let Ok(multithread) = device.cast::<ID3D11Multithread>() {
        // SAFETY: a live interface of a live device.
        #[allow(unsafe_code)]
        let _ = unsafe { multithread.SetMultithreadProtected(true) };
    }
    let mut token = 0_u32;
    let mut manager = None;
    // SAFETY: the out pointers are valid to write to.
    #[allow(unsafe_code)]
    unsafe { MFCreateDXGIDeviceManager(&raw mut token, &raw mut manager) }
        .map_err(|error| failure("MFCreateDXGIDeviceManager", &error))?;
    let Some(manager) = manager else {
        return Err(BackendFailure {
            backend: Backend::MediaFoundation,
            operation: "MFCreateDXGIDeviceManager",
            code: -1,
        }
        .into());
    };
    // SAFETY: a live manager and device; the token is the manager's.
    #[allow(unsafe_code)]
    unsafe { manager.ResetDevice(device, token) }.map_err(|error| {
        if com::device_lost(&error) {
            CreateError::DeviceLost {
                backend: Backend::MediaFoundation,
            }
        } else {
            failure("ResetDevice", &error).into()
        }
    })?;
    Ok(manager)
}

/// Unlocks an asynchronous transform; whether it is one.
fn unlock_async(transform: &IMFTransform) -> bool {
    // SAFETY: plain attribute calls on a live transform.
    #[allow(unsafe_code)]
    unsafe {
        let Ok(attributes) = transform.GetAttributes() else {
            return false;
        };
        attributes
            .GetUINT32(&MF_TRANSFORM_ASYNC)
            .is_ok_and(|value| value != 0)
            && attributes.SetUINT32(&MF_TRANSFORM_ASYNC_UNLOCK, 1).is_ok()
    }
}

/// The device manager, the codec properties and the media types
/// (`configure_encoder`).
fn configure(
    transform: &IMFTransform,
    manager: &IMFDXGIDeviceManager,
    codec_api: Option<&ICodecAPI>,
    codec: Codec,
    config: &EncoderConfig,
) -> Result<(), CreateError> {
    // SAFETY: a live transform and manager; the manager outlives the
    // transform's use of it (the encoder holds both).
    #[allow(unsafe_code)]
    let _ =
        unsafe { transform.ProcessMessage(MFT_MESSAGE_SET_D3D_MANAGER, manager.as_raw() as usize) };
    let rate_control = make_stream_cbr_rate_control(config.bitrate, config.fps);
    if let Some(api) = codec_api {
        // Refusals are warnings in C++: the encoder runs with its default.
        let _ = com::set_bool(api, &CODECAPI_AVLowLatencyMode, true);
        let _ = com::set_u32(
            api,
            &CODECAPI_AVEncCommonRateControlMode,
            eAVEncCommonRateControlMode_CBR.0 as u32,
        );
        let _ = com::set_u32(
            api,
            &CODECAPI_AVEncCommonMeanBitRate,
            rate_control.average_bitrate,
        );
        let _ = com::set_u32(
            api,
            &CODECAPI_AVEncCommonBufferSize,
            vbv_bytes(&rate_control),
        );
        let _ = com::set_u32(
            api,
            &CODECAPI_AVEncMPVGOPSize,
            keyframe_interval_frames(config.fps),
        );
        let _ = com::set_u32(api, &CODECAPI_AVEncMPVDefaultBPictureCount, 0);
        let _ = com::set_u32(api, &CODECAPI_AVEncCommonQualityVsSpeed, 25);
        let _ = com::set_u32(api, &CODECAPI_VideoEncoderDisplayContentType, 1);
    }
    let output = com::video_type(
        com::subtype(codec),
        config.width,
        config.height,
        Some(config.fps),
    )?;
    let input = com::video_type(
        MFVideoFormat_NV12,
        config.width,
        config.height,
        Some(config.fps),
    )?;
    // SAFETY: a live transform and media types.
    #[allow(unsafe_code)]
    unsafe {
        output
            .SetUINT32(&MF_MT_AVG_BITRATE, rate_control.average_bitrate)
            .map_err(|error| failure("SetUINT32(MF_MT_AVG_BITRATE)", &error))?;
        transform
            .SetOutputType(0, &output, 0)
            .map_err(|error| failure("SetOutputType", &error))?;
        transform
            .SetInputType(0, &input, 0)
            .map_err(|error| failure("SetInputType", &error))?;
    }
    Ok(())
}

impl VideoEncoder for MftEncoder {
    fn encode(
        &mut self,
        frame: &GpuFrame,
        force_keyframe: bool,
    ) -> Result<Option<EncodedFrame>, EncodeError> {
        if self.inner.lock().device_lost {
            return Err(EncodeError::DeviceLost {
                backend: Backend::MediaFoundation,
            });
        }
        let sample = self.sample_of(frame)?;
        let duration = frame_duration_100ns(self.fps);
        // SAFETY: plain attribute calls on a live sample.
        #[allow(unsafe_code)]
        unsafe {
            let _ = sample.SetSampleTime(frame.timestamp);
            let _ = sample.SetSampleDuration(duration);
        }
        if force_keyframe {
            self.inner.force_keyframe.store(true, Ordering::Release);
        }
        if self.asynchronous {
            let mut state = self.inner.lock();
            if !state.running {
                return Err(EncodeError::Backend(BackendFailure {
                    backend: Backend::MediaFoundation,
                    operation: "the event loop has stopped",
                    code: -1,
                }));
            }
            // A frame dropped before the encoder saw it costs no reference,
            // so no keyframe is owed for it.
            let _dropped = state.feed.push(Shared(sample));
            self.inner.feed(state);
        } else {
            self.inner.apply_forced_keyframe();
            let transform = &self.inner.transform.0;
            // SAFETY: a live transform and sample.
            #[allow(unsafe_code)]
            let mut result = unsafe { transform.ProcessInput(0, &sample, 0) };
            if result
                .as_ref()
                .is_err_and(|error| error.code() == MF_E_NOTACCEPTING)
            {
                self.inner.collect(None);
                // SAFETY: as above.
                #[allow(unsafe_code)]
                let retried = unsafe { transform.ProcessInput(0, &sample, 0) };
                result = retried;
            }
            if let Err(error) = result {
                return Err(if com::device_lost(&error) {
                    EncodeError::DeviceLost {
                        backend: Backend::MediaFoundation,
                    }
                } else {
                    EncodeError::Backend(failure("ProcessInput", &error))
                });
            }
            self.inner.collect(None);
        }
        self.next_output()
    }

    fn set_bitrate(&mut self, bits_per_second: u32) {
        let rate_control = make_stream_cbr_rate_control(bits_per_second, self.fps);
        let Some(api) = &self.inner.codec_api else {
            return;
        };
        // Not every transform takes a VBV change while streaming; the mean
        // bitrate is what matters most for the link.
        let _ = com::set_u32(
            &api.0,
            &CODECAPI_AVEncCommonMeanBitRate,
            rate_control.average_bitrate,
        );
        let vbv_applied = com::set_u32(
            &api.0,
            &CODECAPI_AVEncCommonBufferSize,
            vbv_bytes(&rate_control),
        )
        .is_ok();
        if vbv_applied {
            self.vbv_sized_for = rate_control.average_bitrate;
        } else if needs_reinit_after_rate_update(
            false,
            rate_control.average_bitrate,
            self.vbv_sized_for,
        ) {
            self.reinit = true;
        }
    }

    fn needs_reinit(&self) -> bool {
        self.reinit
    }

    fn info(&self) -> EncoderInfo {
        EncoderInfo {
            backend: Backend::MediaFoundation,
            codec: self.inner.codec,
            width: self.width,
            height: self.height,
        }
    }
}

impl Drop for MftEncoder {
    fn drop(&mut self) {
        {
            let mut state = self.inner.lock();
            state.running = false;
            state.feed.clear();
        }
        let transform = &self.inner.transform.0;
        // SAFETY: a live transform; failures change nothing below.
        #[allow(unsafe_code)]
        unsafe {
            let _ = transform.ProcessMessage(MFT_MESSAGE_COMMAND_DRAIN, 0);
            let _ = transform.ProcessMessage(MFT_MESSAGE_NOTIFY_END_OF_STREAM, 0);
        }
        self.converter = None;
        let Some(thread) = self.thread.take() else {
            return;
        };
        // The loop leaves on the drain's `METransformDrainComplete`; an
        // asynchronous transform implements `IMFShutdown`, which also ends
        // a `GetEvent` that would otherwise wait forever, so this never
        // depends on the driver finishing the drain.
        let deadline = Instant::now() + ENCODER_LOOP_EXIT_TIMEOUT;
        let mut state = self.inner.lock();
        while !state.loop_exited {
            let now = Instant::now();
            if now >= deadline {
                break;
            }
            state = self
                .inner
                .changed
                .wait_timeout(state, deadline - now)
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
        let exited = state.loop_exited;
        drop(state);
        let shut_down = transform.cast::<IMFShutdown>().is_ok_and(|shutdown| {
            // SAFETY: a live transform; shutting it down twice is harmless.
            #[allow(unsafe_code)]
            unsafe { shutdown.Shutdown() }.is_ok()
        });
        if exited || shut_down {
            let _ = thread.join();
        }
        // Otherwise the thread is left to end with its last event; it
        // holds its own reference to everything it uses, the runtime
        // included.
    }
}

impl core::fmt::Debug for MftEncoder {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("MftEncoder")
            .field("codec", &self.inner.codec)
            .field("width", &self.width)
            .field("height", &self.height)
            .field("asynchronous", &self.asynchronous)
            .finish_non_exhaustive()
    }
}

/// Makes [`MftEncoder`]s for the [`Registry`](crate::registry::Registry).
///
/// It reports every codec when the machine has a hardware display adapter
/// ([`encoder_codecs`](super::encoder_codecs)): whether that adapter's
/// encoder handles a codec is only known by asking Media Foundation, which
/// loads the drivers' transforms. That is left to `create`, so that listing
/// the backends never touches the GPU.
#[derive(Clone, Debug)]
pub struct MediaFoundationEncoderFactory {
    adapters: Vec<Adapter>,
}

impl MediaFoundationEncoderFactory {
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

impl EncoderFactory for MediaFoundationEncoderFactory {
    fn backend(&self) -> Backend {
        Backend::MediaFoundation
    }

    fn codecs(&self) -> Option<CodecSet> {
        super::encoder_codecs(&self.adapters)
    }

    fn create(
        &self,
        config: &EncoderConfig,
        codec: Codec,
    ) -> Result<Box<dyn VideoEncoder>, CreateError> {
        Ok(Box::new(MftEncoder::new(config, codec)?))
    }
}
