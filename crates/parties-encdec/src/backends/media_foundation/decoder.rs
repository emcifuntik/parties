//! The Media Foundation decoder (`MftDecoder`). See the
//! [module documentation](super).

use std::collections::VecDeque;

use windows::Win32::Graphics::Direct3D11::{
    D3D11_CPU_ACCESS_READ, D3D11_MAP_READ, D3D11_MAPPED_SUBRESOURCE, D3D11_TEXTURE2D_DESC,
    D3D11_USAGE_STAGING, ID3D11Device, ID3D11DeviceContext, ID3D11Multithread, ID3D11Texture2D,
};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_NV12, DXGI_SAMPLE_DESC};
use windows::Win32::Media::MediaFoundation::{
    CODECAPI_AVLowLatencyMode, ICodecAPI, IMFDXGIBuffer, IMFDXGIDeviceManager, IMFSample,
    IMFTransform, MF_E_NOTACCEPTING, MF_E_TRANSFORM_NEED_MORE_INPUT, MF_E_TRANSFORM_STREAM_CHANGE,
    MF_LOW_LATENCY, MF_MT_DEFAULT_STRIDE, MF_MT_FRAME_SIZE, MF_MT_MINIMUM_DISPLAY_APERTURE,
    MF_MT_SUBTYPE, MF_SA_D3D11_AWARE, MFCreateDXGIDeviceManager, MFCreateMemoryBuffer,
    MFCreateSample, MFT_CATEGORY_VIDEO_DECODER, MFT_ENUM_FLAG_SORTANDFILTER, MFT_ENUM_FLAG_SYNCMFT,
    MFT_MESSAGE_COMMAND_DRAIN, MFT_MESSAGE_NOTIFY_BEGIN_STREAMING,
    MFT_MESSAGE_NOTIFY_START_OF_STREAM, MFT_MESSAGE_SET_D3D_MANAGER, MFT_OUTPUT_DATA_BUFFER,
    MFT_OUTPUT_STREAM_PROVIDES_SAMPLES, MFVideoFormat_NV12,
};
use windows::core::Interface;

use super::com::{self, MfRuntime, failure};
use super::{aperture_from_blob, nv12_output_layout, unpack_pair, visible_size};
use crate::backends::card::CardPool;
use crate::backends::d3d11;
use crate::codec::{Backend, Codec, CodecSet};
use crate::config::DecoderConfig;
use crate::convert::nv12_len;
use crate::decoder::{DecoderInfo, VideoDecoder};
use crate::error::{BackendFailure, CreateError, DecodeError};
use crate::frame::{EncodedFrame, FrameError, GpuFrame, Nv12Frame, Nv12Pool, Surface};
use crate::limits::{
    MAX_ENCODED_FRAME_BYTES, MAX_FRAME_DIMENSION, MAX_PENDING_FRAMES, NV12_POOL_BUFFERS,
};
use crate::registry::DecoderFactory;

/// How many `ProcessOutput` calls one `decode` makes at most: every
/// picture a decoder can hold, plus a format change for each.
const MAX_OUTPUT_CALLS: usize = 2 * MAX_PENDING_FRAMES + 2;

/// The most luma samples of an H.265 picture this backend takes. The
/// system H.265 transform, driven as here (system memory, no Direct3D
/// manager), was measured to decode 3200x1792 and to give no picture at all
/// at 3840x2160 or 3840x2176: it takes every access unit and a drain, and
/// returns nothing. A larger stream is refused when the decoder is made, so
/// that the stream is reported as undecodable instead of freezing.
const MAX_H265_LUMA_SAMPLES: u64 = 3200 * 1792;

/// The negotiated NV12 output.
#[derive(Clone, Copy, Debug, Default)]
struct OutputFormat {
    coded: (u32, u32),
    visible: (u32, u32),
    stride: Option<u32>,
    provides_samples: bool,
    sample_size: u32,
}

/// The Media Foundation software or hardware-backed decoder of H.264 and
/// H.265 (`MftDecoder`), with system memory output. See the
/// [module documentation](super).
pub struct MftDecoder {
    transform: IMFTransform,
    codec: Codec,
    format: OutputFormat,
    pictures: VecDeque<GpuFrame>,
    /// The buffers of the pictures.
    pool: Nv12Pool,
    /// The read-back of the Direct3D path.
    readback: Option<Readback>,
    /// The textures the pictures stay on the card in, when the device is on
    /// the card that draws and until they cannot be made.
    cards: Option<CardPool>,
    /// The device manager the transform decodes through, on the Direct3D
    /// path ([`MftDecoder::with_d3d11`]); released after the transform.
    _manager: Option<IMFDXGIDeviceManager>,
    /// Declared last: Media Foundation stops after the transform is
    /// released.
    _runtime: MfRuntime,
}

impl MftDecoder {
    /// Makes the first synchronous decoder transform of `config.codec`
    /// (`MftDecoder::init`).
    ///
    /// # Errors
    ///
    /// [`CreateError::UnsupportedCodec`] for AV1 (the C++ does not decode
    /// it with Media Foundation); [`CreateError::Unavailable`] when no
    /// transform decodes the codec, or for an H.265 stream of more than
    /// [`MAX_H265_LUMA_SAMPLES`]; [`CreateError::Backend`] when a Media
    /// Foundation call fails.
    pub fn new(config: &DecoderConfig) -> Result<Self, CreateError> {
        Self::make(config, None)
    }

    /// Makes the decoder transform of `config.codec` with a Direct3D 11
    /// device manager on `device`: the transform decodes on that device's
    /// adapter (DXVA), into textures of its own pool, and each picture is
    /// read back into a buffer of the decoder's pool. AV1 is taken here
    /// too, when the system has its transform. When the device is on the
    /// card that draws ([`DecoderConfig::card`]) the pictures stay there
    /// instead (`Surface::Card`).
    ///
    /// # Errors
    ///
    /// As [`new`](Self::new); [`CreateError::Unavailable`] as well when the
    /// transform does not take a Direct3D 11 device.
    pub fn with_d3d11(config: &DecoderConfig, device: &ID3D11Device) -> Result<Self, CreateError> {
        Self::make(config, Some(device))
    }

    /// The decoder the registry makes: on the card that draws when there is
    /// one that takes NV12 and the transform decodes there, else
    /// [`new`](Self::new).
    ///
    /// # Errors
    ///
    /// As [`new`](Self::new).
    pub fn for_config(config: &DecoderConfig) -> Result<Self, CreateError> {
        if let Some(card) = config.card.filter(|card| card.nv12)
            && let Ok(device) = d3d11::video_device_on(card.adapter)
            && let Ok(decoder) = Self::with_d3d11(config, &device)
        {
            return Ok(decoder);
        }
        Self::new(config)
    }

    fn make(config: &DecoderConfig, device: Option<&ID3D11Device>) -> Result<Self, CreateError> {
        let codecs_here = match device {
            Some(_) => CodecSet::ALL,
            None => CodecSet::of(Codec::H264).with(Codec::H265),
        };
        if !codecs_here.contains(config.codec) {
            return Err(CreateError::UnsupportedCodec {
                backend: Backend::MediaFoundation,
                codec: config.codec,
            });
        }
        config.validate()?;
        if device.is_none()
            && config.codec == Codec::H265
            && u64::from(config.width) * u64::from(config.height) > MAX_H265_LUMA_SAMPLES
        {
            return Err(CreateError::Unavailable {
                backend: Backend::MediaFoundation,
                reason: "the system H.265 transform gives no pictures above 3200x1792",
            });
        }
        let runtime = MfRuntime::start()?;
        let Some(transform) = com::first_transform(
            MFT_CATEGORY_VIDEO_DECODER,
            MFT_ENUM_FLAG_SYNCMFT | MFT_ENUM_FLAG_SORTANDFILTER,
            Some(com::subtype(config.codec)),
            None,
        )?
        else {
            return Err(CreateError::Unavailable {
                backend: Backend::MediaFoundation,
                reason: "no decoder transform of the codec",
            });
        };
        // The device manager goes to the transform before any media type,
        // as Media Foundation asks.
        let manager = match device {
            Some(device) => Some(attach_device(&transform, device)?),
            None => None,
        };
        // Low latency: through the codec properties, else the attribute.
        let low_latency = transform
            .cast::<ICodecAPI>()
            .is_ok_and(|api| com::set_bool(&api, &CODECAPI_AVLowLatencyMode, true).is_ok());
        if !low_latency {
            // SAFETY: plain attribute calls on a live transform.
            #[allow(unsafe_code)]
            unsafe {
                if let Ok(attributes) = transform.GetAttributes() {
                    let _ = attributes.SetUINT32(&MF_LOW_LATENCY, 1);
                }
            }
        }
        let input = com::video_type(
            com::subtype(config.codec),
            config.width,
            config.height,
            None,
        )?;
        // SAFETY: a live transform and media type.
        #[allow(unsafe_code)]
        unsafe { transform.SetInputType(0, &input, 0) }
            .map_err(|error| failure("SetInputType", &error))?;
        let mut decoder = Self {
            transform,
            codec: config.codec,
            format: OutputFormat::default(),
            pictures: VecDeque::with_capacity(MAX_PENDING_FRAMES),
            pool: Nv12Pool::new(NV12_POOL_BUFFERS),
            readback: match device {
                Some(device) => Some(Readback::new(device).map_err(|error| {
                    CreateError::Backend(failure("GetImmediateContext", &error))
                })?),
                None => None,
            },
            cards: device.and_then(|device| CardPool::new(device, config.card)),
            _manager: manager,
            _runtime: runtime,
        };
        decoder
            .negotiate_output((config.width, config.height))
            .map_err(CreateError::Backend)?;
        // SAFETY: a configured transform; synchronous transforms may ignore
        // these notifications.
        #[allow(unsafe_code)]
        unsafe {
            let _ = decoder
                .transform
                .ProcessMessage(MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, 0);
            let _ = decoder
                .transform
                .ProcessMessage(MFT_MESSAGE_NOTIFY_START_OF_STREAM, 0);
        }
        Ok(decoder)
    }

    /// Picks NV12 among the output types and records its layout
    /// (`negotiate_output`); `fallback` is the size when the type has none.
    fn negotiate_output(&mut self, fallback: (u32, u32)) -> Result<(), BackendFailure> {
        // A transform lists a handful of types; the bound keeps a broken
        // one from looping.
        for index in 0..64 {
            // SAFETY: a live transform.
            #[allow(unsafe_code)]
            let Ok(media_type) = (unsafe { self.transform.GetOutputAvailableType(0, index) })
            else {
                break;
            };
            // SAFETY: plain attribute reads, then the type set on the
            // transform that offered it.
            #[allow(unsafe_code)]
            unsafe {
                if media_type.GetGUID(&MF_MT_SUBTYPE).ok() != Some(MFVideoFormat_NV12) {
                    continue;
                }
                self.transform
                    .SetOutputType(0, &media_type, 0)
                    .map_err(|error| failure("SetOutputType", &error))?;
                let coded = media_type
                    .GetUINT64(&MF_MT_FRAME_SIZE)
                    .map(unpack_pair)
                    .unwrap_or(fallback);
                let stride = media_type
                    .GetUINT32(&MF_MT_DEFAULT_STRIDE)
                    .ok()
                    .filter(|stride| (*stride as i32) > 0);
                let mut blob = [0_u8; 16];
                let aperture = media_type
                    .GetBlob(&MF_MT_MINIMUM_DISPLAY_APERTURE, &mut blob, None)
                    .ok()
                    .and_then(|()| aperture_from_blob(&blob));
                let info = self
                    .transform
                    .GetOutputStreamInfo(0)
                    .map_err(|error| failure("GetOutputStreamInfo", &error))?;
                let tight = u32::try_from(nv12_len(coded.0, coded.1)).unwrap_or(u32::MAX);
                self.format = OutputFormat {
                    coded,
                    visible: visible_size(coded, aperture),
                    stride,
                    provides_samples: info.dwFlags & MFT_OUTPUT_STREAM_PROVIDES_SAMPLES.0 as u32
                        != 0,
                    sample_size: if info.cbSize == 0 { tight } else { info.cbSize },
                };
            }
            return Ok(());
        }
        Err(BackendFailure {
            backend: Backend::MediaFoundation,
            operation: "no NV12 output type",
            code: -1,
        })
    }

    /// A sample of system memory for a transform that does not provide its
    /// own.
    fn output_sample(&self) -> windows::core::Result<IMFSample> {
        // SAFETY: plain creation calls.
        #[allow(unsafe_code)]
        unsafe {
            let buffer = MFCreateMemoryBuffer(self.format.sample_size)?;
            let sample = MFCreateSample()?;
            sample.AddBuffer(&buffer)?;
            Ok(sample)
        }
    }

    /// Takes every picture the transform has (`collect_output`).
    fn collect(&mut self) -> Result<(), DecodeError> {
        for _ in 0..MAX_OUTPUT_CALLS {
            let mut buffers = [MFT_OUTPUT_DATA_BUFFER::default()];
            if !self.format.provides_samples {
                let sample = self
                    .output_sample()
                    .map_err(|error| corrupt("MFCreateMemoryBuffer", &error))?;
                buffers[0].pSample = core::mem::ManuallyDrop::new(Some(sample));
            }
            let mut status = 0_u32;
            // SAFETY: a live transform; the buffer array and status are
            // valid for the call.
            #[allow(unsafe_code)]
            let result = unsafe {
                self.transform
                    .ProcessOutput(0, &mut buffers, &raw mut status)
            };
            let [buffer] = &mut buffers;
            let sample = core::mem::ManuallyDrop::into_inner(core::mem::take(&mut buffer.pSample));
            drop(core::mem::ManuallyDrop::into_inner(core::mem::take(
                &mut buffer.pEvents,
            )));
            match result {
                Ok(()) => {}
                Err(error) if error.code() == MF_E_TRANSFORM_NEED_MORE_INPUT => return Ok(()),
                Err(error) if error.code() == MF_E_TRANSFORM_STREAM_CHANGE => {
                    let fallback = self.format.coded;
                    self.negotiate_output(fallback)
                        .map_err(DecodeError::Corrupt)?;
                    continue;
                }
                Err(error) => return Err(corrupt("ProcessOutput", &error)),
            }
            if let Some(sample) = sample {
                self.take_picture(&sample)?;
            }
        }
        Ok(())
    }

    /// Hands one picture out: on the card in a shared texture when there are
    /// `cards`, in memory otherwise and once that failed.
    fn take_picture(&mut self, sample: &IMFSample) -> Result<(), DecodeError> {
        let (width, height) = self.format.visible;
        if let Some(cards) = &mut self.cards {
            let copied = match decoded_texture(sample) {
                Ok(Some((texture, subresource, _))) => {
                    cards.copy(&texture, subresource, width, height).ok()
                }
                Ok(None) | Err(_) => None,
            };
            match copied {
                Some(Some(picture)) => {
                    // SAFETY: a plain getter on a live sample.
                    #[allow(unsafe_code)]
                    let timestamp = unsafe { sample.GetSampleTime() }.unwrap_or(0);
                    self.queue(GpuFrame {
                        timestamp,
                        width,
                        height,
                        surface: Surface::Card(picture),
                    });
                    return Ok(());
                }
                // Every texture is out: the picture is not shown.
                Some(None) => return Ok(()),
                None => self.cards = None,
            }
        }
        self.read_picture(sample)
    }

    fn queue(&mut self, picture: GpuFrame) {
        if self.pictures.len() >= MAX_PENDING_FRAMES {
            self.pictures.pop_front();
        }
        self.pictures.push_back(picture);
    }

    /// Copies the visible part of one NV12 picture out, as it is, into a
    /// buffer of the pool. A picture for which every buffer is out is
    /// dropped and counted ([`Nv12Pool::exhausted`]); it is not an error of
    /// the stream.
    fn read_picture(&mut self, sample: &IMFSample) -> Result<(), DecodeError> {
        let format = self.format;
        if format.coded.0 > MAX_FRAME_DIMENSION || format.coded.1 > MAX_FRAME_DIMENSION {
            return Err(DecodeError::UnsupportedFormat {
                backend: Backend::MediaFoundation,
                reason: "the picture is larger than the crate's bounds",
            });
        }
        // SAFETY: a plain getter on a live sample.
        #[allow(unsafe_code)]
        let timestamp = unsafe { sample.GetSampleTime() }.unwrap_or(0);
        let pool = &self.pool;
        let read_back = match self.readback.as_mut() {
            Some(readback) => readback
                .read(sample, |bytes, stride, uv_offset| {
                    Nv12Frame::copy_surface(
                        pool,
                        bytes,
                        stride,
                        uv_offset,
                        format.visible.0,
                        format.visible.1,
                    )
                })
                .map_err(|error| corrupt("the read-back of a decoded texture", &error))?,
            None => None,
        };
        let picture = match read_back {
            Some(picture) => picture,
            None => self.copy_from_memory(sample)?,
        };
        let picture = match picture {
            Ok(picture) => picture,
            Err(FrameError::PoolExhausted) => return Ok(()),
            Err(_) => {
                return Err(DecodeError::Corrupt(BackendFailure {
                    backend: Backend::MediaFoundation,
                    operation: "the NV12 picture is shorter than its size",
                    code: -1,
                }));
            }
        };
        self.queue(GpuFrame::from_nv12(picture, timestamp));
        Ok(())
    }

    /// Copies a picture in system memory (or one Media Foundation reads
    /// back itself) into a buffer of the pool.
    fn copy_from_memory(
        &self,
        sample: &IMFSample,
    ) -> Result<Result<Nv12Frame, FrameError>, DecodeError> {
        let format = self.format;
        // SAFETY: a plain call on a live sample.
        #[allow(unsafe_code)]
        let buffer = unsafe { sample.ConvertToContiguousBuffer() }
            .map_err(|error| corrupt("ConvertToContiguousBuffer", &error))?;
        let pool = &self.pool;
        com::with_locked(&buffer, |bytes| {
            let (stride, uv_offset) =
                nv12_output_layout(format.stride, format.coded.0, format.coded.1, bytes.len())
                    .ok_or(FrameError::PlaneTooShort { plane: "Y" })?;
            Nv12Frame::copy_surface(
                pool,
                bytes,
                stride,
                uv_offset,
                format.visible.0,
                format.visible.1,
            )
        })
        .map_err(|error| corrupt("Lock", &error))
    }

    fn submit(&self, frame: &EncodedFrame) -> windows::core::Result<IMFSample> {
        let len = u32::try_from(frame.data.len()).unwrap_or(u32::MAX);
        // SAFETY: plain creation calls.
        #[allow(unsafe_code)]
        let buffer = unsafe { MFCreateMemoryBuffer(len) }?;
        com::with_locked_mut(&buffer, |bytes| {
            bytes
                .get_mut(..frame.data.len())?
                .copy_from_slice(&frame.data);
            Some(len)
        })?;
        // SAFETY: plain creation and attribute calls.
        #[allow(unsafe_code)]
        unsafe {
            let sample = MFCreateSample()?;
            sample.AddBuffer(&buffer)?;
            sample.SetSampleTime(frame.timestamp)?;
            Ok(sample)
        }
    }
}

/// The read-back of the Direct3D path: a decoded texture is copied into a
/// staging texture of the same size and format, which is mapped and read.
/// Media Foundation's own read-back (`ConvertToContiguousBuffer` of a DXGI
/// buffer) was measured several times slower (`tests/decoder_memory.rs`).
struct Readback {
    context: ID3D11DeviceContext,
    device: ID3D11Device,
    /// The staging texture, made for the first picture and again when the
    /// size or format changes.
    staging: Option<(ID3D11Texture2D, D3D11_TEXTURE2D_DESC)>,
}

impl Readback {
    fn new(device: &ID3D11Device) -> windows::core::Result<Self> {
        // SAFETY: a plain getter on a live device.
        #[allow(unsafe_code)]
        let context = unsafe { device.GetImmediateContext() }?;
        Ok(Self {
            context,
            device: device.clone(),
            staging: None,
        })
    }

    /// Runs `body` on the NV12 bytes of the sample's texture, with the row
    /// pitch and the offset of the chroma plane. `None` when the sample
    /// holds no texture (the transform gave system memory after all).
    fn read<T>(
        &mut self,
        sample: &IMFSample,
        body: impl FnOnce(&[u8], usize, usize) -> T,
    ) -> windows::core::Result<Option<T>> {
        let Some((texture, subresource, desc)) = decoded_texture(sample)? else {
            return Ok(None);
        };
        let wanted = D3D11_TEXTURE2D_DESC {
            MipLevels: 1,
            ArraySize: 1,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Usage: D3D11_USAGE_STAGING,
            BindFlags: 0,
            CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
            MiscFlags: 0,
            ..desc
        };
        if self.staging.as_ref().is_none_or(|(_, made)| {
            (made.Width, made.Height, made.Format) != (wanted.Width, wanted.Height, wanted.Format)
        }) {
            self.staging = None;
            let mut staging = None;
            // SAFETY: a valid description and out pointer.
            #[allow(unsafe_code)]
            unsafe {
                self.device
                    .CreateTexture2D(&raw const wanted, None, Some(&raw mut staging))
            }?;
            self.staging = staging.map(|staging| (staging, wanted));
        }
        let Some((staging, _)) = &self.staging else {
            return Ok(None);
        };
        let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
        // SAFETY: both textures are live, of the same size and format, and
        // the subresource is the one the buffer names; the device is
        // multithread-protected, so the transform's own use of it is
        // serialised with these calls.
        #[allow(unsafe_code)]
        unsafe {
            self.context
                .CopySubresourceRegion(staging, 0, 0, 0, 0, &texture, subresource, None);
            self.context
                .Map(staging, 0, D3D11_MAP_READ, 0, Some(&raw mut mapped))?;
        }
        let pitch = mapped.RowPitch as usize;
        let rows = desc.Height as usize;
        // NV12: the luma rows, then half as many chroma rows, at one pitch.
        let len = pitch * (rows + rows.div_ceil(2));
        let result = if mapped.pData.is_null() {
            None
        } else {
            // SAFETY: a mapped NV12 staging texture holds `len` readable
            // bytes at `pData` until `Unmap`, which runs after the last use.
            #[allow(unsafe_code)]
            let bytes = unsafe { core::slice::from_raw_parts(mapped.pData.cast::<u8>(), len) };
            Some(body(bytes, pitch, pitch * rows))
        };
        // SAFETY: paired with the successful `Map` above.
        #[allow(unsafe_code)]
        unsafe {
            self.context.Unmap(staging, 0);
        }
        Ok(result)
    }
}

/// The NV12 texture that holds a sample's picture, its subresource and its
/// description. `None` when the sample holds none (the transform gave system
/// memory after all).
fn decoded_texture(
    sample: &IMFSample,
) -> windows::core::Result<Option<(ID3D11Texture2D, u32, D3D11_TEXTURE2D_DESC)>> {
    // SAFETY: plain calls on a live sample and its buffer.
    #[allow(unsafe_code)]
    let (texture, subresource) = unsafe {
        let buffer = sample.GetBufferByIndex(0)?;
        let Ok(dxgi) = buffer.cast::<IMFDXGIBuffer>() else {
            return Ok(None);
        };
        let mut raw = core::ptr::null_mut();
        dxgi.GetResource(&ID3D11Texture2D::IID, &raw mut raw)?;
        // The call returned a counted reference of the asked interface,
        // which `from_raw` takes over.
        let texture = ID3D11Texture2D::from_raw(raw);
        (texture, dxgi.GetSubresourceIndex()?)
    };
    let mut desc = D3D11_TEXTURE2D_DESC::default();
    // SAFETY: a live texture and a valid out pointer.
    #[allow(unsafe_code)]
    unsafe {
        texture.GetDesc(&raw mut desc);
    }
    Ok((desc.Format == DXGI_FORMAT_NV12).then_some((texture, subresource, desc)))
}

/// Gives `transform` a DXGI device manager on `device`, so that it decodes
/// on the device's adapter. The device is made safe for the transform's
/// own threads first.
fn attach_device(
    transform: &IMFTransform,
    device: &ID3D11Device,
) -> Result<IMFDXGIDeviceManager, CreateError> {
    let unavailable = |reason| CreateError::Unavailable {
        backend: Backend::MediaFoundation,
        reason,
    };
    // SAFETY: plain attribute read on a live transform.
    #[allow(unsafe_code)]
    let aware = unsafe { transform.GetAttributes() }
        .and_then(|attributes| {
            // SAFETY: as above.
            #[allow(unsafe_code)]
            unsafe {
                attributes.GetUINT32(&MF_SA_D3D11_AWARE)
            }
        })
        .is_ok_and(|aware| aware != 0);
    if !aware {
        return Err(unavailable(
            "the decoder transform takes no Direct3D 11 device",
        ));
    }
    let backend =
        |operation, error: &windows::core::Error| CreateError::Backend(failure(operation, error));
    // SAFETY: plain calls on a live device; multithread protection is
    // what a device shared with a transform needs.
    #[allow(unsafe_code)]
    unsafe {
        let context = device
            .GetImmediateContext()
            .map_err(|error| backend("GetImmediateContext", &error))?;
        let multithread = context
            .cast::<ID3D11Multithread>()
            .map_err(|error| backend("ID3D11Multithread", &error))?;
        let _ = multithread.SetMultithreadProtected(true);
    }
    let mut token = 0_u32;
    let mut manager = None;
    // SAFETY: both out pointers are valid for the call.
    #[allow(unsafe_code)]
    unsafe { MFCreateDXGIDeviceManager(&raw mut token, &raw mut manager) }
        .map_err(|error| backend("MFCreateDXGIDeviceManager", &error))?;
    let manager: IMFDXGIDeviceManager =
        manager.ok_or_else(|| unavailable("Media Foundation made no device manager"))?;
    // SAFETY: a live manager and device, and the token the manager gave.
    #[allow(unsafe_code)]
    unsafe { manager.ResetDevice(device, token) }
        .map_err(|error| backend("ResetDevice", &error))?;
    // SAFETY: the message takes the manager's interface pointer, which the
    // transform keeps a reference to; `manager` outlives the call.
    #[allow(unsafe_code)]
    unsafe { transform.ProcessMessage(MFT_MESSAGE_SET_D3D_MANAGER, manager.as_raw() as usize) }
        .map_err(|error| backend("MFT_MESSAGE_SET_D3D_MANAGER", &error))?;
    Ok(manager)
}

/// A failed call as [`DecodeError::Corrupt`] (the C++ reports a refused
/// access unit as a decode failure), or a lost device.
fn corrupt(operation: &'static str, error: &windows::core::Error) -> DecodeError {
    if com::device_lost(error) {
        DecodeError::DeviceLost {
            backend: Backend::MediaFoundation,
        }
    } else {
        DecodeError::Corrupt(failure(operation, error))
    }
}

impl VideoDecoder for MftDecoder {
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
        if frame.data.is_empty() {
            return Err(DecodeError::Corrupt(BackendFailure {
                backend: Backend::MediaFoundation,
                operation: "an empty access unit",
                code: -1,
            }));
        }
        let sample = self
            .submit(frame)
            .map_err(|error| corrupt("MFCreateMemoryBuffer", &error))?;
        // SAFETY: a live transform and sample.
        #[allow(unsafe_code)]
        let mut result = unsafe { self.transform.ProcessInput(0, &sample, 0) };
        if result
            .as_ref()
            .is_err_and(|error| error.code() == MF_E_NOTACCEPTING)
        {
            self.collect()?;
            // SAFETY: as above.
            #[allow(unsafe_code)]
            let retried = unsafe { self.transform.ProcessInput(0, &sample, 0) };
            result = retried;
        }
        result.map_err(|error| corrupt("ProcessInput", &error))?;
        self.collect()?;
        Ok(self.pictures.pop_front())
    }

    fn flush(&mut self) -> Result<Option<GpuFrame>, DecodeError> {
        if self.pictures.is_empty() {
            // SAFETY: a live transform.
            #[allow(unsafe_code)]
            let _ = unsafe { self.transform.ProcessMessage(MFT_MESSAGE_COMMAND_DRAIN, 0) };
            self.collect()?;
        }
        Ok(self.pictures.pop_front())
    }

    fn info(&self) -> DecoderInfo {
        DecoderInfo {
            backend: Backend::MediaFoundation,
            codec: self.codec,
        }
    }
}

impl core::fmt::Debug for MftDecoder {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("MftDecoder")
            .field("codec", &self.codec)
            .field("format", &self.format)
            .finish_non_exhaustive()
    }
}

// The transform is a free-threaded MTA object (see `com::Shared`); the
// decoder is used by one thread at a time (`&mut self`).
// SAFETY: as above.
#[allow(unsafe_code)]
unsafe impl Send for MftDecoder {}

/// Makes [`MftDecoder`]s for the [`Registry`](crate::registry::Registry):
/// H.264 and H.265, as in C++.
#[derive(Clone, Copy, Debug, Default)]
pub struct MediaFoundationDecoderFactory;

impl DecoderFactory for MediaFoundationDecoderFactory {
    fn backend(&self) -> Backend {
        Backend::MediaFoundation
    }

    fn codecs(&self) -> Option<CodecSet> {
        Some(CodecSet::of(Codec::H264).with(Codec::H265))
    }

    fn create(&self, config: &DecoderConfig) -> Result<Box<dyn VideoDecoder>, CreateError> {
        Ok(Box::new(MftDecoder::for_config(config)?))
    }
}
