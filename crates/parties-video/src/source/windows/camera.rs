//! A camera through Media Foundation: after
//! `client/src/windows/camera_capture.cpp`.
//!
//! **Written and compiled, never run** (see the [parent module](super)).
//!
//! The mode is chosen as the C++ chooses it
//! ([`choose_camera_mode`](crate::source::camera_format::choose_camera_mode)),
//! and the source reader's video processor converts it to NV12 at the size
//! of the capture box ([`fit_box`](crate::source::camera_format::fit_box)).
//!
//! # Departures from the C++
//!
//! - The reader is synchronous and runs on the pipeline's capture thread:
//!   [`VideoSource::next_frame`] is a pull. The C++ used the asynchronous
//!   callback and a queue. `ReadSample` blocks until the camera delivers,
//!   so the `timeout` is not honoured beyond one frame interval of the
//!   camera, and stopping a share waits for at most that.
//! - Frames come out in system memory as NV12, are repacked to I420 (one
//!   pass over the chroma) and travel as [`Surface::I420`]: the software
//!   encoder takes them as they are, and a hardware encoder uploads them.
//!   The C++ had the reader output BGRA textures through a DXGI device
//!   manager, which this crate could not exercise without a GPU.

use std::sync::OnceLock;
use std::time::Duration;

use parties_encdec::{GpuFrame, I420Frame};
use windows::Win32::Media::MediaFoundation::{
    IMFAttributes, IMFMediaSource, IMFMediaType, IMFMediaTypeHandler, IMFSourceReader,
    MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE, MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE_VIDCAP_GUID,
    MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE_VIDCAP_SYMBOLIC_LINK, MF_MT_DEFAULT_STRIDE,
    MF_MT_FRAME_RATE, MF_MT_FRAME_SIZE, MF_MT_MAJOR_TYPE, MF_MT_SUBTYPE,
    MF_SOURCE_READER_ENABLE_ADVANCED_VIDEO_PROCESSING, MF_SOURCE_READER_FIRST_VIDEO_STREAM,
    MF_SOURCE_READERF_CURRENTMEDIATYPECHANGED, MF_SOURCE_READERF_ENDOFSTREAM,
    MF_SOURCE_READERF_ERROR, MF_VERSION, MFCreateAttributes, MFCreateDeviceSource,
    MFCreateMediaType, MFCreateSourceReaderFromMediaSource, MFMediaType_Video, MFSTARTUP_FULL,
    MFStartup, MFVideoFormat_H264, MFVideoFormat_HEVC, MFVideoFormat_MJPG, MFVideoFormat_NV12,
    MFVideoFormat_YUY2,
};
use windows::core::{GUID, HSTRING};

use super::{ensure_com, platform_error};
use crate::clock::now_us;
use crate::limits::MAX_CAMERA_MODES;
use crate::source::camera_format::{CameraMode, CameraPixelFormat, choose_camera_mode, fit_box};
use crate::source::{CapturedFrame, SourceError, SourceKind, SourceRequest, VideoSource};

/// The capture box when the pipeline gives none: 720p.
pub const DEFAULT_CAMERA_BOX: (u32, u32) = (1280, 720);

/// Starts Media Foundation once per process; it is never shut down (the
/// C++ shut it down at exit).
pub(crate) fn ensure_media_foundation() -> Result<(), SourceError> {
    static STARTED: OnceLock<Result<(), SourceError>> = OnceLock::new();
    STARTED
        .get_or_init(|| {
            ensure_com();
            // SAFETY: plain values; Media Foundation counts the starts.
            #[allow(unsafe_code)]
            unsafe { MFStartup(MF_VERSION, MFSTARTUP_FULL) }
                .map_err(|error| platform_error("MFStartup", &error))
        })
        .clone()
}

fn pixel_format(subtype: &GUID) -> CameraPixelFormat {
    if *subtype == MFVideoFormat_NV12 {
        CameraPixelFormat::Nv12
    } else if *subtype == MFVideoFormat_YUY2 {
        CameraPixelFormat::Yuy2
    } else if *subtype == MFVideoFormat_MJPG {
        CameraPixelFormat::Mjpeg
    } else if *subtype == MFVideoFormat_H264 || *subtype == MFVideoFormat_HEVC {
        CameraPixelFormat::Compressed
    } else {
        CameraPixelFormat::Other
    }
}

/// The halves of a packed `UINT64` attribute (size or ratio).
fn get_pair(attributes: &IMFAttributes, key: &GUID) -> Option<(u32, u32)> {
    // SAFETY: `key` is a valid GUID; the call only reads the attribute.
    #[allow(unsafe_code)]
    let packed = unsafe { attributes.GetUINT64(key) }.ok()?;
    Some(((packed >> 32) as u32, packed as u32))
}

/// The mode a media type describes, if it is a usable video mode.
fn mode_of(media_type: &IMFMediaType) -> Option<CameraMode> {
    // SAFETY: `MF_MT_SUBTYPE` is a valid key; the call only reads.
    #[allow(unsafe_code)]
    let subtype = unsafe { media_type.GetGUID(&MF_MT_SUBTYPE) }.ok()?;
    let attributes: IMFAttributes = windows::core::Interface::cast(media_type).ok()?;
    let (width, height) = get_pair(&attributes, &MF_MT_FRAME_SIZE)?;
    let (rate_num, rate_den) = get_pair(&attributes, &MF_MT_FRAME_RATE)?;
    Some(CameraMode {
        width,
        height,
        rate_num,
        rate_den,
        format: pixel_format(&subtype),
    })
}

/// The device source of a camera and the modes of its first stream, before
/// a mode is chosen and before anything is read: what a capture and the
/// listing of a camera's modes
/// ([`camera_modes`](super::enumerate::camera_modes)) both start from.
pub(crate) struct OpenedCamera {
    /// The device source. Whoever holds it shuts it down ([`shut_down`]):
    /// that is what releases the camera.
    pub(crate) source: IMFMediaSource,
    /// The handler of the media types of its first stream.
    pub(crate) handler: IMFMediaTypeHandler,
    /// The media types that describe a mode, in the order of the device:
    /// at most [`MAX_CAMERA_MODES`].
    pub(crate) types: Vec<IMFMediaType>,
    /// The mode of each of `types`, at the same place.
    pub(crate) modes: Vec<CameraMode>,
}

/// Shuts a device source down, which releases its camera.
pub(crate) fn shut_down(source: &IMFMediaSource) {
    // SAFETY: a live source; shutting it down releases the camera, and a
    // second shutdown only returns an error.
    #[allow(unsafe_code)]
    let _ = unsafe { source.Shutdown() };
}

/// Makes the device source of the camera `id` (its symbolic link) and
/// reads the modes of its first stream. No mode is set, no reader is made
/// and no sample is read. A source whose modes cannot be read is shut down
/// again before the error is returned.
///
/// # Errors
///
/// [`SourceError::Platform`] with the call that failed.
pub(crate) fn open_camera(id: &str) -> Result<OpenedCamera, SourceError> {
    ensure_com();
    ensure_media_foundation()?;
    let mut attributes = None;
    // SAFETY: `attributes` is valid to write the new store to.
    #[allow(unsafe_code)]
    unsafe { MFCreateAttributes(&mut attributes, 2) }
        .map_err(|error| platform_error("MFCreateAttributes", &error))?;
    let attributes = attributes.ok_or(SourceError::Unavailable("no attribute store"))?;
    let link = HSTRING::from(id);
    // SAFETY: valid keys and values; the store copies them.
    #[allow(unsafe_code)]
    unsafe {
        attributes.SetGUID(
            &MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE,
            &MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE_VIDCAP_GUID,
        )
    }
    .map_err(|error| platform_error("IMFAttributes::SetGUID", &error))?;
    // SAFETY: as above; `link` outlives the call.
    #[allow(unsafe_code)]
    unsafe {
        attributes.SetString(
            &MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE_VIDCAP_SYMBOLIC_LINK,
            &link,
        )
    }
    .map_err(|error| platform_error("IMFAttributes::SetString", &error))?;
    // SAFETY: a complete attribute store for a video capture device.
    #[allow(unsafe_code)]
    let source = unsafe { MFCreateDeviceSource(&attributes) }
        .map_err(|error| platform_error("MFCreateDeviceSource", &error))?;
    match device_modes(&source) {
        Ok((handler, types, modes)) => Ok(OpenedCamera {
            source,
            handler,
            types,
            modes,
        }),
        Err(error) => {
            shut_down(&source);
            Err(error)
        }
    }
}

/// The media types of the first stream of a device source that describe a
/// mode, with the mode of each, and the handler they came from.
fn device_modes(
    source: &IMFMediaSource,
) -> Result<(IMFMediaTypeHandler, Vec<IMFMediaType>, Vec<CameraMode>), SourceError> {
    let handler = (|| -> windows::core::Result<_> {
        // SAFETY: `source` is a live media source; the calls only read
        // its descriptors, and the outputs are valid to write to.
        #[allow(unsafe_code)]
        unsafe {
            let descriptor = source.CreatePresentationDescriptor()?;
            let mut selected = windows::core::BOOL::default();
            let mut stream = None;
            descriptor.GetStreamDescriptorByIndex(0, &mut selected, &mut stream)?;
            stream
                .ok_or_else(windows::core::Error::empty)?
                .GetMediaTypeHandler()
        }
    })()
    .map_err(|error| platform_error("GetMediaTypeHandler", &error))?;
    // SAFETY: as above.
    #[allow(unsafe_code)]
    let count = unsafe { handler.GetMediaTypeCount() }
        .map_err(|error| platform_error("GetMediaTypeCount", &error))?;
    let mut types = Vec::new();
    let mut modes = Vec::new();
    for index in 0..count.min(MAX_CAMERA_MODES as u32) {
        // SAFETY: `index` is below the count the handler reported.
        #[allow(unsafe_code)]
        let Ok(media_type) = (unsafe { handler.GetMediaTypeByIndex(index) }) else {
            continue;
        };
        if let Some(mode) = mode_of(&media_type) {
            types.push(media_type);
            modes.push(mode);
        }
    }
    Ok((handler, types, modes))
}

/// What the reader delivers now.
#[derive(Clone, Copy, Debug)]
struct Output {
    width: u32,
    height: u32,
    stride: u32,
}

/// A camera source. See the [module documentation](self).
pub struct CameraSource {
    id: String,
    reader: Option<IMFSourceReader>,
    source: Option<IMFMediaSource>,
    output: Option<Output>,
}

// SAFETY: the Media Foundation objects are created in the multithreaded
// apartment (`ensure_com`), whose objects may be called from any of its
// threads, and every thread that calls them joins it first. The source is
// used by one thread at a time (`VideoSource`), so the synchronous reader
// never sees two calls at once.
#[allow(unsafe_code)]
unsafe impl Send for CameraSource {}

impl core::fmt::Debug for CameraSource {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("CameraSource")
            .field("id", &self.id)
            .field("output", &self.output)
            .finish_non_exhaustive()
    }
}

impl CameraSource {
    /// A source for the camera `id`
    /// ([`CameraTarget::id`](crate::source::targets::CameraTarget::id)).
    #[must_use]
    pub fn new(id: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            reader: None,
            source: None,
            output: None,
        }
    }

    fn open(&mut self, request: &SourceRequest) -> Result<(), SourceError> {
        // The device's modes, and the one to open.
        let OpenedCamera {
            source,
            handler,
            types,
            modes,
        } = open_camera(&self.id)?;
        let (box_w, box_h) = request.max_size.unwrap_or(DEFAULT_CAMERA_BOX);
        let chosen = choose_camera_mode(&modes, box_w, box_h, request.fps)
            .ok_or(SourceError::Unavailable("the camera offers no usable mode"))?;
        // SAFETY: the type came from this handler.
        #[allow(unsafe_code)]
        unsafe { handler.SetCurrentMediaType(&types[chosen]) }
            .map_err(|error| platform_error("SetCurrentMediaType", &error))?;
        let native = modes[chosen];

        // The reader, with the video processor that converts and scales.
        let mut reader_attributes = None;
        // SAFETY: as for the first store.
        #[allow(unsafe_code)]
        unsafe { MFCreateAttributes(&mut reader_attributes, 1) }
            .map_err(|error| platform_error("MFCreateAttributes", &error))?;
        let reader_attributes =
            reader_attributes.ok_or(SourceError::Unavailable("no attribute store"))?;
        // SAFETY: a valid key and value.
        #[allow(unsafe_code)]
        unsafe {
            reader_attributes.SetUINT32(&MF_SOURCE_READER_ENABLE_ADVANCED_VIDEO_PROCESSING, 1)
        }
        .map_err(|error| platform_error("IMFAttributes::SetUINT32", &error))?;
        // SAFETY: a live source and a complete store.
        #[allow(unsafe_code)]
        let reader = unsafe { MFCreateSourceReaderFromMediaSource(&source, &reader_attributes) }
            .map_err(|error| platform_error("MFCreateSourceReaderFromMediaSource", &error))?;

        let (out_w, out_h) = fit_box(native.width, native.height, box_w, box_h);
        if set_output(&reader, out_w, out_h, &native).is_err() {
            set_output(&reader, native.width, native.height, &native)
                .map_err(|error| platform_error("IMFSourceReader::SetCurrentMediaType", &error))?;
        }
        self.output = Some(current_output(&reader)?);
        self.reader = Some(reader);
        self.source = Some(source);
        Ok(())
    }
}

/// Asks the reader for NV12 at `width` x `height`.
fn set_output(
    reader: &IMFSourceReader,
    width: u32,
    height: u32,
    native: &CameraMode,
) -> windows::core::Result<()> {
    // SAFETY: the media type is made here and filled with valid keys and
    // values; the reader copies what it needs.
    #[allow(unsafe_code)]
    unsafe {
        let media_type = MFCreateMediaType()?;
        media_type.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
        media_type.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_NV12)?;
        media_type.SetUINT64(
            &MF_MT_FRAME_SIZE,
            u64::from(width) << 32 | u64::from(height),
        )?;
        media_type.SetUINT64(
            &MF_MT_FRAME_RATE,
            u64::from(native.rate_num) << 32 | u64::from(native.rate_den),
        )?;
        reader.SetCurrentMediaType(
            MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32,
            None,
            &media_type,
        )
    }
}

/// The size and stride the reader delivers now.
fn current_output(reader: &IMFSourceReader) -> Result<Output, SourceError> {
    // SAFETY: a live reader; the call returns its current type.
    #[allow(unsafe_code)]
    let media_type =
        unsafe { reader.GetCurrentMediaType(MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32) }
            .map_err(|error| platform_error("GetCurrentMediaType", &error))?;
    let attributes: IMFAttributes = windows::core::Interface::cast(&media_type)
        .map_err(|error| platform_error("QueryInterface(IMFAttributes)", &error))?;
    let (width, height) = get_pair(&attributes, &MF_MT_FRAME_SIZE)
        .ok_or(SourceError::Unavailable("no frame size"))?;
    // SAFETY: a valid key; the call only reads.
    #[allow(unsafe_code)]
    let stride = unsafe { attributes.GetUINT32(&MF_MT_DEFAULT_STRIDE) }
        .ok()
        .map(|stride| stride.cast_signed().unsigned_abs())
        .filter(|&stride| stride >= width)
        .unwrap_or(width);
    Ok(Output {
        width,
        height,
        stride,
    })
}

/// Repacks an NV12 picture to I420.
fn nv12_to_i420(data: &[u8], output: Output) -> Option<I420Frame> {
    let (w, h, stride) = (
        output.width as usize,
        output.height as usize,
        output.stride as usize,
    );
    let (cw, ch) = (w.div_ceil(2), h.div_ceil(2));
    let uv_offset = stride.checked_mul(h)?;
    if data.len() < uv_offset.checked_add(stride.checked_mul(ch)?)? {
        return None;
    }
    let mut u = vec![0_u8; cw * ch];
    let mut v = vec![0_u8; cw * ch];
    for row in 0..ch {
        let line = &data[uv_offset + row * stride..uv_offset + row * stride + 2 * cw];
        for (col, pair) in line.chunks_exact(2).enumerate() {
            u[row * cw + col] = pair[0];
            v[row * cw + col] = pair[1];
        }
    }
    I420Frame::from_planes(
        output.width,
        output.height,
        &data[..uv_offset],
        stride,
        &u,
        &v,
        cw,
    )
    .ok()
}

impl VideoSource for CameraSource {
    fn kind(&self) -> SourceKind {
        SourceKind::Camera
    }

    fn start(&mut self, request: &SourceRequest) -> Result<(), SourceError> {
        ensure_com();
        self.open(request)
    }

    fn next_frame(&mut self, _timeout: Duration) -> Result<Option<CapturedFrame>, SourceError> {
        ensure_com();
        let Some(reader) = &self.reader else {
            return Err(SourceError::Closed(SourceKind::Camera));
        };
        let mut flags = 0_u32;
        let mut timestamp = 0_i64;
        let mut sample = None;
        // SAFETY: a live reader; every output is valid to write to.
        #[allow(unsafe_code)]
        unsafe {
            reader.ReadSample(
                MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32,
                0,
                None,
                Some(&mut flags),
                Some(&mut timestamp),
                Some(&mut sample),
            )
        }
        .map_err(|error| platform_error("IMFSourceReader::ReadSample", &error))?;
        let flag = |value: i32| flags & value.cast_unsigned() != 0;
        if flag(MF_SOURCE_READERF_ERROR.0) || flag(MF_SOURCE_READERF_ENDOFSTREAM.0) {
            // The camera was unplugged, or another application took it.
            return Err(SourceError::Closed(SourceKind::Camera));
        }
        if flag(MF_SOURCE_READERF_CURRENTMEDIATYPECHANGED.0) {
            self.output = Some(current_output(reader)?);
        }
        let Some(sample) = sample else {
            return Ok(None);
        };
        let capture_us = now_us();
        let output = self
            .output
            .ok_or(SourceError::Unavailable("no output format"))?;
        // SAFETY: a live sample; the call returns one buffer of its data.
        #[allow(unsafe_code)]
        let buffer = unsafe { sample.ConvertToContiguousBuffer() }
            .map_err(|error| platform_error("ConvertToContiguousBuffer", &error))?;
        let mut data = core::ptr::null_mut();
        let mut length = 0_u32;
        // SAFETY: a live buffer; `data` and `length` are valid to write to.
        // While locked, `data` points to `length` readable bytes.
        #[allow(unsafe_code)]
        unsafe { buffer.Lock(&mut data, None, Some(&mut length)) }
            .map_err(|error| platform_error("IMFMediaBuffer::Lock", &error))?;
        let picture = if data.is_null() {
            None
        } else {
            // SAFETY: the buffer is locked until the `Unlock` below, and
            // `data` points to `length` bytes it owns.
            #[allow(unsafe_code)]
            let bytes = unsafe { core::slice::from_raw_parts(data, length as usize) };
            nv12_to_i420(bytes, output)
        };
        // SAFETY: the buffer was locked above; `bytes` is no longer used.
        #[allow(unsafe_code)]
        let _ = unsafe { buffer.Unlock() };
        let Some(picture) = picture else {
            return Ok(None);
        };
        Ok(Some(CapturedFrame {
            frame: GpuFrame::from_i420(picture, capture_us.saturating_mul(10)),
            capture_us,
        }))
    }

    fn stop(&mut self) {
        self.reader = None;
        if let Some(source) = self.source.take() {
            shut_down(&source);
        }
    }
}

impl Drop for CameraSource {
    fn drop(&mut self) {
        self.stop();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nv12_is_repacked() {
        let output = Output {
            width: 4,
            height: 2,
            stride: 6,
        };
        #[rustfmt::skip]
        let data = [
            1, 2, 3, 4, 0, 0,
            5, 6, 7, 8, 0, 0,
            10, 20, 11, 21, 0, 0,
        ];
        let frame = nv12_to_i420(&data, output).unwrap();
        assert_eq!(frame.y(), [1, 2, 3, 4, 5, 6, 7, 8]);
        assert_eq!(frame.u(), [10, 11]);
        assert_eq!(frame.v(), [20, 21]);
        assert!(nv12_to_i420(&data[..17], output).is_none());
    }
}
