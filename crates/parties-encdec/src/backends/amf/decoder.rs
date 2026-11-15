//! The AMF decoder on Windows. See the [parent module](super) for its output
//! and where it differs from the C++.

use core::fmt;

use parties_amf::{
    AmfResult, Context, DecodeError as AmfDecodeError, DecodeOutcome, DxVersion, MemoryType,
    PlaneType, Runtime,
};
use windows::Win32::Foundation::HMODULE;
use windows::Win32::Graphics::Direct3D::{
    D3D_DRIVER_TYPE_UNKNOWN, D3D_FEATURE_LEVEL_10_0, D3D_FEATURE_LEVEL_10_1,
    D3D_FEATURE_LEVEL_11_0, D3D_FEATURE_LEVEL_11_1,
};
use windows::Win32::Graphics::Direct3D11::{
    D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_CREATE_DEVICE_VIDEO_SUPPORT, D3D11_SDK_VERSION,
    D3D11CreateDevice, ID3D11Device,
};
use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory1, IDXGIAdapter1, IDXGIFactory1};

use super::encoder::{amf_codec, classify};
use super::{decoder_adapter, decoder_codecs};
use crate::backends::d3d11;
use crate::backends::d3d12;
use crate::backends::vendor::{DecodeSession, Failure};
use crate::codec::{Backend, Codec, CodecSet};
use crate::config::DecoderConfig;
use crate::decoder::{DecoderInfo, VideoDecoder};
use crate::error::{CreateError, DecodeError};
use crate::frame::{EncodedFrame, GpuFrame, Nv12Frame, Nv12Pool};
use crate::limits::{MAX_ENCODED_FRAME_BYTES, NV12_POOL_BUFFERS};
use crate::probe::{Adapter, MAX_ADAPTERS};
use crate::registry::DecoderFactory;

const BACKEND: Backend = Backend::Amf;

/// How many times one access unit is fed to a reopened decoder after the
/// stream changed resolution: once. A second change within the same packet
/// is a broken stream.
const MAX_REOPENS_PER_PACKET: u32 = 1;

/// A LUID as one number.
const fn luid_value(low: u32, high: i32) -> u64 {
    ((high.cast_unsigned() as u64) << 32) | low as u64
}

/// Makes the decoder's Direct3D 11 device on the AMD adapter
/// ([`decoder_adapter`]), with video and BGRA support and the feature
/// levels of the C++, 11.1 down to 10.0.
fn amd_device(render_luid: Option<u64>) -> Result<ID3D11Device, Failure> {
    let failed = |operation: &'static str, error: &windows::core::Error| Failure::Failed {
        operation,
        code: i64::from(error.code().0),
    };
    // SAFETY: no precondition; the factory is released when dropped.
    #[allow(unsafe_code)]
    let factory: IDXGIFactory1 =
        unsafe { CreateDXGIFactory1() }.map_err(|e| failed("CreateDXGIFactory1", &e))?;
    let mut adapters: Vec<(IDXGIAdapter1, (u32, u64))> = Vec::new();
    for index in 0..MAX_ADAPTERS as u32 {
        // SAFETY: a live factory; an index past the last adapter returns
        // `DXGI_ERROR_NOT_FOUND`, which ends the loop.
        #[allow(unsafe_code)]
        let Ok(adapter) = (unsafe { factory.EnumAdapters1(index) }) else {
            break;
        };
        // SAFETY: a live adapter; the description is a plain value.
        #[allow(unsafe_code)]
        let Ok(description) = (unsafe { adapter.GetDesc1() }) else {
            continue;
        };
        let luid = luid_value(
            description.AdapterLuid.LowPart,
            description.AdapterLuid.HighPart,
        );
        adapters.push((adapter, (description.VendorId, luid)));
    }
    let described: Vec<(u32, u64)> = adapters
        .iter()
        .map(|(_, description)| *description)
        .collect();
    let index = decoder_adapter(&described, render_luid)
        .ok_or(Failure::Unavailable("there is no AMD adapter"))?;
    let (adapter, _) = &adapters[index];
    let levels = [
        D3D_FEATURE_LEVEL_11_1,
        D3D_FEATURE_LEVEL_11_0,
        D3D_FEATURE_LEVEL_10_1,
        D3D_FEATURE_LEVEL_10_0,
    ];
    let mut device = None;
    // SAFETY: a live adapter, a valid list of feature levels and a valid out
    // pointer; with an adapter the driver type must be UNKNOWN.
    #[allow(unsafe_code)]
    unsafe {
        D3D11CreateDevice(
            adapter,
            D3D_DRIVER_TYPE_UNKNOWN,
            HMODULE::default(),
            D3D11_CREATE_DEVICE_VIDEO_SUPPORT | D3D11_CREATE_DEVICE_BGRA_SUPPORT,
            Some(&levels),
            D3D11_SDK_VERSION,
            Some(&mut device),
            None,
            None,
        )
    }
    .map_err(|e| failed("D3D11CreateDevice", &e))?;
    device.ok_or(Failure::Failed {
        operation: "D3D11CreateDevice",
        code: -1,
    })
}

/// The render device's LUID as one number.
fn render_luid(device: &d3d12::ID3D12Device) -> u64 {
    // SAFETY: a plain getter on a live device.
    #[allow(unsafe_code)]
    let luid = unsafe { device.GetAdapterLuid() };
    luid_value(luid.LowPart, luid.HighPart)
}

/// An AMF decoder. See the [parent module](super).
pub struct AmfDecoder {
    decoder: parties_amf::Decoder,
    context: Context,
    device: ID3D11Device,
    session: DecodeSession<GpuFrame>,
    codec: Codec,
    size_hint: (u32, u32),
    host_copies: u64,
    unconvertible: u64,
    /// The buffers of the pictures in system memory.
    pool: Nv12Pool,
}

impl AmfDecoder {
    /// Makes the decoder's device, an AMF context on it and the decoder of
    /// `config.codec` (`AmfDecoder::init`).
    ///
    /// # Errors
    ///
    /// [`CreateError::Unavailable`] without an AMD adapter or the AMF
    /// runtime; [`CreateError::UnsupportedCodec`] when the hardware has no
    /// decoder for the codec; the runtime's or Direct3D's error as
    /// [`CreateError::Backend`].
    pub fn new(config: &DecoderConfig) -> Result<Self, CreateError> {
        let codec = config.codec;
        let error = |failure: Failure| failure.create_error(BACKEND, codec);
        let render = d3d12::device_of(config.device.as_ref());
        let runtime = Runtime::load().map_err(|e| error(classify(&e)))?;
        let device = amd_device(render.as_ref().map(render_luid)).map_err(error)?;
        let on_device = |failure: Failure| {
            if d3d11::is_removed(&device) {
                CreateError::DeviceLost { backend: BACKEND }
            } else {
                error(failure)
            }
        };
        let context = runtime
            .create_context()
            .map_err(|e| on_device(classify(&e)))?;
        context
            .init_dx11(Some(&device), DxVersion::Dx11_0)
            .map_err(|e| on_device(classify(&e)))?;
        let size_hint = (config.width, config.height);
        let decoder = open(&context, codec, size_hint).map_err(|e| on_device(classify(&e)))?;
        Ok(Self {
            decoder,
            context,
            device,
            session: DecodeSession::new(BACKEND),
            codec,
            size_hint,
            host_copies: 0,
            unconvertible: 0,
            pool: Nv12Pool::new(NV12_POOL_BUFFERS),
        })
    }

    /// How many decoded pictures were copied to system memory: every one,
    /// until the Direct3D 12 interop is ported.
    #[must_use]
    pub const fn host_copies(&self) -> u64 {
        self.host_copies
    }

    /// Pictures dropped because more than the crate's bound were waiting,
    /// plus those that could not be read back.
    #[must_use]
    pub const fn dropped(&self) -> u64 {
        self.session.dropped().saturating_add(self.unconvertible)
    }

    /// The properties the runtime refused when the decoder was opened.
    #[must_use]
    pub fn rejected_properties(&self) -> &[parties_amf::RejectedProperty] {
        self.decoder.rejected_properties()
    }

    fn reopen(&mut self) -> Result<(), Failure> {
        self.decoder = open(&self.context, self.codec, self.size_hint).map_err(|e| {
            let failure = classify(&e);
            if d3d11::is_removed(&self.device) {
                Failure::DeviceLost
            } else {
                // Not even a new decoder: the session is gone for good.
                match failure {
                    Failure::Failed { operation, code } => Failure::SessionLost { operation, code },
                    other => other,
                }
            }
        })?;
        Ok(())
    }

    /// Feeds one access unit, reopening the decoder once if the stream
    /// changed resolution.
    fn feed(&mut self, frame: &EncodedFrame) -> Result<(), Failure> {
        let mut reopens = 0;
        loop {
            let session = &mut self.session;
            let host_copies = &mut self.host_copies;
            let unconvertible = &mut self.unconvertible;
            let pool = &self.pool;
            let outcome = self
                .decoder
                .decode(&frame.data, frame.timestamp, |surface| {
                    match host_frame(surface, pool) {
                        Some(picture) => {
                            *host_copies = host_copies.saturating_add(1);
                            session.picture(picture);
                        }
                        None => *unconvertible = unconvertible.saturating_add(1),
                    }
                });
            let failure = match outcome {
                Ok(DecodeOutcome::Accepted) => return Ok(()),
                Ok(DecodeOutcome::Backpressured) => Failure::Failed {
                    operation: "AMFComponent::SubmitInput",
                    code: i64::from(AmfResult::InputFull.raw()),
                },
                Err(AmfDecodeError::ResolutionChanged) if reopens < MAX_REOPENS_PER_PACKET => {
                    reopens += 1;
                    self.reopen()?;
                    continue;
                }
                Err(AmfDecodeError::ResolutionChanged) => Failure::SessionLost {
                    operation: "AMFComponent::SubmitInput",
                    code: i64::from(AmfResult::ResolutionChanged.raw()),
                },
                Err(AmfDecodeError::Failed { call, result }) => Failure::SessionLost {
                    operation: call,
                    code: i64::from(result.raw()),
                },
                Err(AmfDecodeError::Input(error)) => {
                    let failure = classify(&error);
                    match failure {
                        Failure::Failed { operation, code } if self.decoder.is_lost() => {
                            Failure::SessionLost { operation, code }
                        }
                        other => other,
                    }
                }
                Err(_) => Failure::SessionLost {
                    operation: "AMFComponent::SubmitInput",
                    code: i64::from(AmfResult::Fail.raw()),
                },
            };
            return Err(if d3d11::is_removed(&self.device) {
                Failure::DeviceLost
            } else {
                failure
            });
        }
    }
}

/// Opens the decoder component of `codec` on `context` for a stream of the
/// announced size (the default size of the wrapper when it is unknown).
fn open(
    context: &Context,
    codec: Codec,
    (width, height): (u32, u32),
) -> Result<parties_amf::Decoder, parties_amf::Error> {
    parties_amf::Decoder::open(
        context,
        &parties_amf::DecoderConfig::low_latency(amf_codec(codec), width, height),
    )
}

/// A decoded surface as a frame in system memory: converted to host memory
/// (the GPU-to-memory copy of this path), then copied as NV12 into a buffer
/// of the pool. `None` when either fails, or every buffer is out.
fn host_frame(mut surface: parties_amf::Surface, pool: &Nv12Pool) -> Option<GpuFrame> {
    let timestamp = surface.pts();
    surface.convert(MemoryType::Host).ok()?;
    let luma = surface.plane(PlaneType::Y)?;
    let chroma = surface.plane(PlaneType::Uv)?;
    let picture = Nv12Frame::copy_rows(
        pool,
        luma.width(),
        luma.height(),
        |row| luma.row(row),
        |row| chroma.row(row),
    )
    .ok()?;
    Some(GpuFrame::from_nv12(picture, timestamp))
}

impl VideoDecoder for AmfDecoder {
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
        // The C++ `check_device_health`, before every access unit.
        if d3d11::is_removed(&self.device) {
            self.context.abandon();
            return self.session.finish(Err(Failure::DeviceLost));
        }
        if self.session.begin()? {
            if let Err(failure) = self.reopen() {
                return self.session.finish(Err(failure));
            }
            self.session.reopened();
        }
        let result = self.feed(frame);
        if result == Err(Failure::DeviceLost) {
            self.context.abandon();
        }
        self.session.finish(result)
    }

    fn flush(&mut self) -> Result<Option<GpuFrame>, DecodeError> {
        if let Some(frame) = self.session.take_pending() {
            return Ok(Some(frame));
        }
        if self.session.begin()? {
            return Ok(None);
        }
        let session = &mut self.session;
        let host_copies = &mut self.host_copies;
        let unconvertible = &mut self.unconvertible;
        let pool = &self.pool;
        let polled = self
            .decoder
            .poll(|surface| match host_frame(surface, pool) {
                Some(picture) => {
                    *host_copies = host_copies.saturating_add(1);
                    session.picture(picture);
                }
                None => *unconvertible = unconvertible.saturating_add(1),
            });
        let result = match polled {
            Ok(_) => Ok(()),
            Err(_) if d3d11::is_removed(&self.device) => Err(Failure::DeviceLost),
            Err(_) => Err(Failure::SessionLost {
                operation: "AMFComponent::QueryOutput",
                code: i64::from(AmfResult::Fail.raw()),
            }),
        };
        self.session.finish(result)
    }

    fn info(&self) -> DecoderInfo {
        DecoderInfo {
            backend: BACKEND,
            codec: self.codec,
        }
    }
}

impl fmt::Debug for AmfDecoder {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AmfDecoder")
            .field("codec", &self.codec)
            .field("state", &self.session.state())
            .field("host_copies", &self.host_copies)
            .finish_non_exhaustive()
    }
}

/// Makes [`AmfDecoder`]s for the [`Registry`](crate::registry::Registry).
///
/// It reports every codec when the machine has an AMD adapter
/// ([`decoder_codecs`](super::decoder_codecs)); whether the GPU decodes the
/// codec is found by `create`.
#[derive(Clone, Debug)]
pub struct AmfDecoderFactory {
    adapters: Vec<Adapter>,
}

impl AmfDecoderFactory {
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

impl DecoderFactory for AmfDecoderFactory {
    fn backend(&self) -> Backend {
        BACKEND
    }

    fn codecs(&self) -> Option<CodecSet> {
        decoder_codecs(&self.adapters)
    }

    fn create(&self, config: &DecoderConfig) -> Result<Box<dyn VideoDecoder>, CreateError> {
        Ok(Box::new(AmfDecoder::new(config)?))
    }
}
