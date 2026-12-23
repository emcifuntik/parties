//! The buffers of an encoder session: system-memory input, registered
//! textures, and the bitstream.
//!
//! Each type owns one handle of the driver and holds a share of the session
//! it belongs to, so it can be dropped at any time, on any thread, before or
//! after the [`Encoder`](super::Encoder): the handle is released first and
//! the session closes when its last object is gone.

use core::ffi::c_void;
use core::ops::Deref;
use core::ptr::NonNull;
use std::sync::Arc;

use super::{BufferFormat, SessionShared};
use crate::error::{Error, Result};
use crate::sys::nvenc as sys;

/// A picture in system memory that the encoder reads.
///
/// Created by [`Encoder::create_input_buffer`](super::Encoder::create_input_buffer).
/// This is the fallback path: it costs an upload per frame. A picture that
/// already lives in a texture goes in through a
/// [`RegisteredResource`] without a copy.
pub struct InputBuffer {
    shared: Arc<SessionShared>,
    raw: NonNull<c_void>,
    width: u32,
    height: u32,
    format: BufferFormat,
    /// Bytes per row, as the driver laid the buffer out.
    pitch: u32,
}

// SAFETY: the handle is not tied to a thread, and every call that uses it
// takes the session's lock.
unsafe impl Send for InputBuffer {}

impl InputBuffer {
    pub(crate) fn create(
        shared: &Arc<SessionShared>,
        width: u32,
        height: u32,
        format: BufferFormat,
    ) -> Result<Self> {
        if format.locked_len(1, 2).is_none() {
            return Err(Error::Unsupported(format!(
                "system-memory input in {format:?}: only NV12, ARGB and ABGR can be written"
            )));
        }
        if format == BufferFormat::Nv12 && (!width.is_multiple_of(2) || !height.is_multiple_of(2)) {
            return Err(Error::InvalidArgument(
                "an NV12 picture has an even width and height",
            ));
        }
        let raw = {
            let session = shared.lock()?;
            let mut params = sys::NV_ENC_CREATE_INPUT_BUFFER {
                version: sys::NVCODEC_NV_ENC_CREATE_INPUT_BUFFER_VER,
                width,
                height,
                bufferFmt: format.raw(),
                ..Default::default()
            };
            // SAFETY: the session is live and locked; `params` is
            // initialised for its version.
            let status = unsafe { (session.fns().create_input_buffer)(session.raw(), &mut params) };
            session.check("NvEncCreateInputBuffer", status)?;
            NonNull::new(params.inputBuffer).ok_or(Error::Nvenc {
                call: "NvEncCreateInputBuffer",
                status: crate::error::NvencStatus(sys::NV_ENC_ERR_GENERIC),
                detail: None,
            })?
        };
        let mut buffer = Self {
            shared: shared.clone(),
            raw,
            width,
            height,
            format,
            pitch: 0,
        };
        // Locking once tells the pitch, which the encoder is given with
        // every picture, and proves the buffer has the size this type
        // assumes. On failure the buffer is dropped, and so destroyed.
        drop(buffer.lock()?);
        Ok(buffer)
    }

    /// The width of the picture, in pixels.
    #[must_use]
    pub fn width(&self) -> u32 {
        self.width
    }

    /// The height of the picture, in pixels.
    #[must_use]
    pub fn height(&self) -> u32 {
        self.height
    }

    /// The pixel layout.
    #[must_use]
    pub fn format(&self) -> BufferFormat {
        self.format
    }

    /// Bytes per row of the buffer, which is at least the bytes a row of
    /// pixels takes.
    #[must_use]
    pub fn pitch(&self) -> usize {
        self.pitch as usize
    }

    pub(crate) fn raw(&self) -> *mut c_void {
        self.raw.as_ptr()
    }

    pub(crate) fn shared(&self) -> &SessionShared {
        &self.shared
    }

    /// Maps the buffer for writing. It is unmapped when the lock is
    /// dropped.
    pub fn lock(&mut self) -> Result<InputLock<'_>> {
        let (data, pitch) = {
            let session = self.shared.lock()?;
            let mut params = sys::NV_ENC_LOCK_INPUT_BUFFER {
                version: sys::NVCODEC_NV_ENC_LOCK_INPUT_BUFFER_VER,
                inputBuffer: self.raw.as_ptr(),
                ..Default::default()
            };
            // SAFETY: the session is live and locked; the buffer belongs to
            // it and is not locked (locking borrows `self` exclusively).
            let status = unsafe { (session.fns().lock_input_buffer)(session.raw(), &mut params) };
            session.check("NvEncLockInputBuffer", status)?;
            (params.bufferDataPtr.cast::<u8>(), params.pitch)
        };
        // From here on the buffer is locked: the guard unlocks it, also on
        // the error paths below.
        let mut lock = InputLock {
            data: NonNull::dangling(),
            len: 0,
            pitch: pitch as usize,
            buffer: self,
        };
        let row = match lock.buffer.format {
            BufferFormat::Nv12 => lock.buffer.width as usize,
            _ => lock.buffer.width as usize * 4,
        };
        let len = lock
            .buffer
            .format
            .locked_len(pitch as usize, lock.buffer.height as usize);
        match (NonNull::new(data), len) {
            (Some(data), Some(len)) if pitch as usize >= row => {
                lock.data = data;
                lock.len = len;
                lock.buffer.pitch = pitch;
                Ok(lock)
            }
            _ => Err(Error::Nvenc {
                call: "NvEncLockInputBuffer",
                status: crate::error::NvencStatus(sys::NV_ENC_ERR_GENERIC),
                detail: Some("the driver returned an unusable mapping".into()),
            }),
        }
    }

    /// Copies an NV12 picture into the buffer.
    ///
    /// `luma` holds [`height`](InputBuffer::height) rows of `luma_stride`
    /// bytes, `chroma` half as many rows of `chroma_stride` bytes of
    /// interleaved U and V; the last row of each may end after its
    /// [`width`](InputBuffer::width) bytes.
    ///
    /// # Errors
    ///
    /// [`Error::InvalidArgument`] when the buffer is not NV12 or a plane is
    /// too short.
    pub fn write_nv12(
        &mut self,
        luma: &[u8],
        luma_stride: usize,
        chroma: &[u8],
        chroma_stride: usize,
    ) -> Result<()> {
        if self.format != BufferFormat::Nv12 {
            return Err(Error::InvalidArgument("the input buffer is not NV12"));
        }
        let width = self.width as usize;
        let height = self.height as usize;
        let needed = |stride: usize, rows: usize| {
            stride.checked_mul(rows.checked_sub(1)?)?.checked_add(width)
        };
        if luma_stride < width
            || chroma_stride < width
            || needed(luma_stride, height).is_none_or(|bytes| luma.len() < bytes)
            || needed(chroma_stride, height / 2).is_none_or(|bytes| chroma.len() < bytes)
        {
            return Err(Error::InvalidArgument(
                "an NV12 plane is shorter than the picture",
            ));
        }
        let mut lock = self.lock()?;
        let pitch = lock.pitch();
        let (luma_out, chroma_out) = lock.data().split_at_mut(pitch * height);
        for row in 0..height {
            luma_out[row * pitch..row * pitch + width]
                .copy_from_slice(&luma[row * luma_stride..row * luma_stride + width]);
        }
        for row in 0..height / 2 {
            chroma_out[row * pitch..row * pitch + width]
                .copy_from_slice(&chroma[row * chroma_stride..row * chroma_stride + width]);
        }
        Ok(())
    }
}

impl Drop for InputBuffer {
    fn drop(&mut self) {
        if let Some(session) = self.shared.lock_for_release() {
            // SAFETY: the session is live and locked; the buffer belongs to
            // it, is not locked (a lock borrows it) and is destroyed once.
            unsafe { (session.fns().destroy_input_buffer)(session.raw(), self.raw.as_ptr()) };
        }
    }
}

impl core::fmt::Debug for InputBuffer {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("InputBuffer")
            .field("width", &self.width)
            .field("height", &self.height)
            .field("format", &self.format)
            .finish_non_exhaustive()
    }
}

/// An [`InputBuffer`] mapped for writing.
pub struct InputLock<'a> {
    buffer: &'a mut InputBuffer,
    data: NonNull<u8>,
    len: usize,
    pitch: usize,
}

impl InputLock<'_> {
    /// Bytes per row. Rows are this far apart in [`data`](InputLock::data),
    /// which is at least the bytes a row of pixels takes.
    #[must_use]
    pub fn pitch(&self) -> usize {
        self.pitch
    }

    /// The whole buffer. For NV12 the chroma plane starts at `pitch *
    /// height` and has half as many rows at the same pitch.
    pub fn data(&mut self) -> &mut [u8] {
        // SAFETY: the driver mapped `len` bytes at `data` (the size follows
        // from the pitch it returned and the format the buffer was created
        // with), the mapping lasts until the guard is dropped, and the
        // guard is borrowed exclusively.
        unsafe { core::slice::from_raw_parts_mut(self.data.as_ptr(), self.len) }
    }
}

impl Drop for InputLock<'_> {
    fn drop(&mut self) {
        if let Some(session) = self.buffer.shared.lock_for_release() {
            // SAFETY: the session is live and locked, and the buffer was
            // locked when this guard was made.
            unsafe { (session.fns().unlock_input_buffer)(session.raw(), self.buffer.raw.as_ptr()) };
        }
    }
}

/// A texture the encoder reads in place.
///
/// Created by [`Encoder::register_d3d11_texture`](super::Encoder::register_d3d11_texture).
/// It keeps a reference to the texture, so the texture outlives its
/// registration; dropping it unregisters.
#[cfg(windows)]
pub struct RegisteredResource {
    shared: Arc<SessionShared>,
    raw: NonNull<c_void>,
    width: u32,
    height: u32,
    format: BufferFormat,
    _texture: windows::Win32::Graphics::Direct3D11::ID3D11Texture2D,
}

// SAFETY: the handle is not tied to a thread, every call that uses it takes
// the session's lock, and the texture reference is a free-threaded COM
// reference that is only released here.
#[cfg(windows)]
unsafe impl Send for RegisteredResource {}

#[cfg(windows)]
impl RegisteredResource {
    pub(crate) fn register(
        shared: &Arc<SessionShared>,
        texture: &windows::Win32::Graphics::Direct3D11::ID3D11Texture2D,
        width: u32,
        height: u32,
        format: BufferFormat,
    ) -> Result<Self> {
        use windows::core::Interface;

        let session = shared.lock()?;
        let mut params = sys::NV_ENC_REGISTER_RESOURCE {
            version: sys::NVCODEC_NV_ENC_REGISTER_RESOURCE_VER,
            resourceType: sys::NV_ENC_INPUT_RESOURCE_TYPE_DIRECTX,
            resourceToRegister: texture.as_raw(),
            width,
            height,
            bufferFormat: format.raw(),
            bufferUsage: sys::NV_ENC_INPUT_IMAGE,
            ..Default::default()
        };
        // SAFETY: the session is live and locked; `params` is initialised
        // for its version and names a live texture, which the returned
        // value keeps alive for as long as it is registered.
        let status = unsafe { (session.fns().register_resource)(session.raw(), &mut params) };
        session.check("NvEncRegisterResource", status)?;
        let raw = NonNull::new(params.registeredResource).ok_or(Error::Nvenc {
            call: "NvEncRegisterResource",
            status: crate::error::NvencStatus(sys::NV_ENC_ERR_GENERIC),
            detail: None,
        })?;
        Ok(Self {
            shared: shared.clone(),
            raw,
            width,
            height,
            format,
            _texture: texture.clone(),
        })
    }

    /// The width the texture was registered with.
    #[must_use]
    pub fn width(&self) -> u32 {
        self.width
    }

    /// The height the texture was registered with.
    #[must_use]
    pub fn height(&self) -> u32 {
        self.height
    }

    /// The pixel layout the texture was registered with.
    #[must_use]
    pub fn format(&self) -> BufferFormat {
        self.format
    }

    pub(crate) fn raw(&self) -> *mut c_void {
        self.raw.as_ptr()
    }

    pub(crate) fn shared(&self) -> &SessionShared {
        &self.shared
    }
}

#[cfg(windows)]
impl Drop for RegisteredResource {
    fn drop(&mut self) {
        if let Some(session) = self.shared.lock_for_release() {
            // SAFETY: the session is live and locked; the registration
            // belongs to it, is not mapped (a mapping lasts only for the
            // duration of `encode`) and is released once.
            unsafe { (session.fns().unregister_resource)(session.raw(), self.raw.as_ptr()) };
        }
    }
}

#[cfg(windows)]
impl core::fmt::Debug for RegisteredResource {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("RegisteredResource")
            .field("width", &self.width)
            .field("height", &self.height)
            .field("format", &self.format)
            .finish_non_exhaustive()
    }
}

/// Where the encoder writes a coded picture.
///
/// Created by [`Encoder::create_bitstream_buffer`](super::Encoder::create_bitstream_buffer).
/// One is enough for the synchronous path: it is free again as soon as the
/// [`Bitstream`] of the previous picture is dropped.
pub struct BitstreamBuffer {
    shared: Arc<SessionShared>,
    raw: NonNull<c_void>,
}

// SAFETY: the handle is not tied to a thread, and every call that uses it
// takes the session's lock.
unsafe impl Send for BitstreamBuffer {}

impl BitstreamBuffer {
    pub(crate) fn create(shared: &Arc<SessionShared>) -> Result<Self> {
        let session = shared.lock()?;
        let mut params = sys::NV_ENC_CREATE_BITSTREAM_BUFFER {
            version: sys::NVCODEC_NV_ENC_CREATE_BITSTREAM_BUFFER_VER,
            ..Default::default()
        };
        // SAFETY: the session is live and locked; `params` is initialised
        // for its version.
        let status = unsafe { (session.fns().create_bitstream_buffer)(session.raw(), &mut params) };
        session.check("NvEncCreateBitstreamBuffer", status)?;
        let raw = NonNull::new(params.bitstreamBuffer).ok_or(Error::Nvenc {
            call: "NvEncCreateBitstreamBuffer",
            status: crate::error::NvencStatus(sys::NV_ENC_ERR_GENERIC),
            detail: None,
        })?;
        Ok(Self {
            shared: shared.clone(),
            raw,
        })
    }

    pub(crate) fn raw(&self) -> *mut c_void {
        self.raw.as_ptr()
    }

    pub(crate) fn shared(&self) -> &SessionShared {
        &self.shared
    }
}

impl Drop for BitstreamBuffer {
    fn drop(&mut self) {
        if let Some(session) = self.shared.lock_for_release() {
            // SAFETY: the session is live and locked; the buffer belongs to
            // it, is not locked (a `Bitstream` borrows it) and is destroyed
            // once.
            unsafe { (session.fns().destroy_bitstream_buffer)(session.raw(), self.raw.as_ptr()) };
        }
    }
}

impl core::fmt::Debug for BitstreamBuffer {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("BitstreamBuffer").finish_non_exhaustive()
    }
}

/// How a picture was coded.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PictureType {
    /// A keyframe: decoding can start here (IDR in H.264 and HEVC, a key
    /// frame in AV1).
    Idr,
    /// Intra-coded, but not a point to start decoding at.
    Intra,
    /// Predicted from earlier pictures.
    Predicted,
    /// Predicted in both directions.
    Bidirectional,
    /// A picture of an intra refresh sweep.
    IntraRefresh,
    /// Something else; the value is the SDK's `NV_ENC_PIC_TYPE`.
    Other(i32),
}

impl PictureType {
    pub(crate) fn from_raw(raw: sys::NV_ENC_PIC_TYPE) -> Self {
        match raw {
            sys::NV_ENC_PIC_TYPE_IDR => PictureType::Idr,
            sys::NV_ENC_PIC_TYPE_I => PictureType::Intra,
            sys::NV_ENC_PIC_TYPE_P | sys::NV_ENC_PIC_TYPE_NONREF_P => PictureType::Predicted,
            sys::NV_ENC_PIC_TYPE_B | sys::NV_ENC_PIC_TYPE_BI => PictureType::Bidirectional,
            sys::NV_ENC_PIC_TYPE_INTRA_REFRESH => PictureType::IntraRefresh,
            other => PictureType::Other(other),
        }
    }

    /// Whether a decoder can start at this picture.
    #[must_use]
    pub fn is_keyframe(self) -> bool {
        self == PictureType::Idr
    }
}

/// One coded picture, read in place from the driver's buffer.
///
/// Dereferences to the bytes: one access unit with start codes for H.264
/// and HEVC, one temporal unit of OBUs for AV1. Copy them where they have
/// to go (once: this is the only copy the encode path makes) and drop the
/// value; the [`BitstreamBuffer`] is free again after that.
pub struct Bitstream<'a> {
    buffer: &'a mut BitstreamBuffer,
    data: NonNull<u8>,
    len: usize,
    picture_type: PictureType,
    timestamp: u64,
    frame_index: u32,
    average_qp: u32,
}

impl<'a> Bitstream<'a> {
    /// Wraps a bitstream buffer the driver has just locked.
    ///
    /// # Safety
    ///
    /// `lock` must be the result of a successful `NvEncLockBitstream` on
    /// `buffer`, which must still be locked.
    pub(crate) unsafe fn from_lock(
        buffer: &'a mut BitstreamBuffer,
        lock: &sys::NV_ENC_LOCK_BITSTREAM,
    ) -> Self {
        let (data, len) = match NonNull::new(lock.bitstreamBufferPtr.cast::<u8>()) {
            Some(data) => (data, lock.bitstreamSizeInBytes as usize),
            None => (NonNull::dangling(), 0),
        };
        Self {
            buffer,
            data,
            len,
            picture_type: PictureType::from_raw(lock.pictureType),
            timestamp: lock.outputTimeStamp,
            frame_index: lock.frameIdx,
            average_qp: lock.frameAvgQP,
        }
    }

    /// How the picture was coded.
    #[must_use]
    pub fn picture_type(&self) -> PictureType {
        self.picture_type
    }

    /// Whether a decoder can start at this picture.
    #[must_use]
    pub fn is_keyframe(&self) -> bool {
        self.picture_type.is_keyframe()
    }

    /// The timestamp the picture was submitted with.
    #[must_use]
    pub fn timestamp(&self) -> u64 {
        self.timestamp
    }

    /// The number of the picture in encoding order.
    #[must_use]
    pub fn frame_index(&self) -> u32 {
        self.frame_index
    }

    /// The average quantiser of the picture.
    #[must_use]
    pub fn average_qp(&self) -> u32 {
        self.average_qp
    }
}

impl Deref for Bitstream<'_> {
    type Target = [u8];

    fn deref(&self) -> &[u8] {
        // SAFETY: the driver locked `len` readable bytes at `data` (or the
        // length is zero and the pointer dangling, which is a valid empty
        // slice), and they stay mapped until this value is dropped.
        unsafe { core::slice::from_raw_parts(self.data.as_ptr(), self.len) }
    }
}

impl Drop for Bitstream<'_> {
    fn drop(&mut self) {
        if let Some(session) = self.buffer.shared.lock_for_release() {
            // SAFETY: the session is live and locked, and the buffer was
            // locked when this value was made.
            unsafe { (session.fns().unlock_bitstream)(session.raw(), self.buffer.raw.as_ptr()) };
        }
    }
}

impl core::fmt::Debug for Bitstream<'_> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("Bitstream")
            .field("len", &self.len)
            .field("picture_type", &self.picture_type)
            .field("timestamp", &self.timestamp)
            .field("frame_index", &self.frame_index)
            .finish_non_exhaustive()
    }
}
