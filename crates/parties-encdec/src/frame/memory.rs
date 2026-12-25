//! The pictures in system memory: [`I420Frame`], [`Nv12Frame`] and the
//! bounded pool the buffers of the second come from.

use core::fmt;
use std::sync::{Arc, Mutex, PoisonError};

use thiserror::Error;

use crate::limits::{MAX_FRAME_DIMENSION, MAX_FRAME_PIXELS};

/// Why an [`I420Frame`] cannot be made.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Error)]
pub enum FrameError {
    /// A side is 0 or longer than [`MAX_FRAME_DIMENSION`], or the frame
    /// has more than [`MAX_FRAME_PIXELS`] pixels.
    #[error("a {width}x{height} frame is outside the supported sizes")]
    Size {
        /// The width asked for.
        width: u32,
        /// The height asked for.
        height: u32,
    },
    /// A source plane is shorter than its stride and the frame size need,
    /// or a stride is shorter than a row.
    #[error("the {plane} plane is too short for the frame")]
    PlaneTooShort {
        /// Which plane: `"Y"`, `"U"`, `"V"`, or `"UV"` for the chroma
        /// plane of NV12.
        plane: &'static str,
    },
    /// Every buffer of an [`Nv12Pool`] is out: the picture is dropped
    /// rather than a buffer allocated past the bound.
    #[error("every buffer of the picture pool is in use")]
    PoolExhausted,
}

/// A picture in system memory: 8-bit I420 (a full-size Y plane and
/// half-size U and V planes), each plane stored without padding.
#[derive(Clone, PartialEq, Eq)]
pub struct I420Frame {
    width: u32,
    height: u32,
    /// Y, then U, then V.
    data: Vec<u8>,
}

impl I420Frame {
    /// Checks a size against the bounds of the crate.
    pub(crate) fn check_size(width: u32, height: u32) -> Result<(), FrameError> {
        let within = width != 0
            && height != 0
            && width <= MAX_FRAME_DIMENSION
            && height <= MAX_FRAME_DIMENSION
            && u64::from(width) * u64::from(height) <= u64::from(MAX_FRAME_PIXELS);
        if within {
            Ok(())
        } else {
            Err(FrameError::Size { width, height })
        }
    }

    /// A frame with every sample 0, for [`from_planes`](Self::from_planes)
    /// to fill.
    fn zeroed(width: u32, height: u32) -> Result<Self, FrameError> {
        Self::check_size(width, height)?;
        let chroma = Self::chroma_len(width, height);
        let len = width as usize * height as usize + 2 * chroma;
        Ok(Self {
            width,
            height,
            data: vec![0; len],
        })
    }

    /// Copies a frame out of three planes with strides, as decoders hand
    /// them out. A stride is the distance in bytes from one row to the
    /// next and may be longer than the row.
    ///
    /// # Errors
    ///
    /// [`FrameError::Size`] when the size is outside the bounds of the
    /// crate; [`FrameError::PlaneTooShort`] when a plane does not hold the
    /// rows the size and its stride ask for.
    pub fn from_planes(
        width: u32,
        height: u32,
        y: &[u8],
        y_stride: usize,
        u: &[u8],
        v: &[u8],
        uv_stride: usize,
    ) -> Result<Self, FrameError> {
        let mut frame = Self::zeroed(width, height)?;
        let (chroma_width, chroma_height) = (
            frame.chroma_width() as usize,
            frame.chroma_height() as usize,
        );
        let (luma_width, luma_height) = (width as usize, height as usize);
        let (y_out, chroma_out) = frame.data.split_at_mut(luma_width * luma_height);
        let (u_out, v_out) = chroma_out.split_at_mut(chroma_width * chroma_height);
        copy_plane(y_out, y, y_stride, luma_width, luma_height)
            .ok_or(FrameError::PlaneTooShort { plane: "Y" })?;
        copy_plane(u_out, u, uv_stride, chroma_width, chroma_height)
            .ok_or(FrameError::PlaneTooShort { plane: "U" })?;
        copy_plane(v_out, v, uv_stride, chroma_width, chroma_height)
            .ok_or(FrameError::PlaneTooShort { plane: "V" })?;
        Ok(frame)
    }

    /// The length of one chroma plane in bytes.
    fn chroma_len(width: u32, height: u32) -> usize {
        width.div_ceil(2) as usize * height.div_ceil(2) as usize
    }

    /// The width in pixels.
    #[must_use]
    pub const fn width(&self) -> u32 {
        self.width
    }

    /// The height in pixels.
    #[must_use]
    pub const fn height(&self) -> u32 {
        self.height
    }

    /// The width of the U and V planes: half the width, rounded up.
    #[must_use]
    pub const fn chroma_width(&self) -> u32 {
        self.width.div_ceil(2)
    }

    /// The height of the U and V planes: half the height, rounded up.
    #[must_use]
    pub const fn chroma_height(&self) -> u32 {
        self.height.div_ceil(2)
    }

    /// The Y plane: [`height`](Self::height) rows of
    /// [`width`](Self::width) bytes.
    #[must_use]
    pub fn y(&self) -> &[u8] {
        &self.data[..self.luma_len()]
    }

    /// The U plane: [`chroma_height`](Self::chroma_height) rows of
    /// [`chroma_width`](Self::chroma_width) bytes.
    #[must_use]
    pub fn u(&self) -> &[u8] {
        let chroma = Self::chroma_len(self.width, self.height);
        &self.data[self.luma_len()..self.luma_len() + chroma]
    }

    /// The V plane, the same size as the U plane.
    #[must_use]
    pub fn v(&self) -> &[u8] {
        let chroma = Self::chroma_len(self.width, self.height);
        &self.data[self.luma_len() + chroma..]
    }

    /// The length of the Y plane in bytes.
    const fn luma_len(&self) -> usize {
        self.width as usize * self.height as usize
    }
}

impl fmt::Debug for I420Frame {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("I420Frame")
            .field("width", &self.width)
            .field("height", &self.height)
            .finish_non_exhaustive()
    }
}

/// Copies `rows` rows of `row_len` bytes from a plane with a stride into a
/// plane without padding. `None` when the source is too short.
fn copy_plane(
    out: &mut [u8],
    source: &[u8],
    stride: usize,
    row_len: usize,
    rows: usize,
) -> Option<()> {
    if stride < row_len {
        return None;
    }
    for (row, out_row) in out.chunks_exact_mut(row_len).take(rows).enumerate() {
        let start = row.checked_mul(stride)?;
        let source_row = source.get(start..start.checked_add(row_len)?)?;
        out_row.copy_from_slice(source_row);
    }
    Some(())
}

/// The counters and the free buffers of an [`Nv12Pool`].
#[derive(Debug, Default)]
struct PoolState {
    /// Buffers that are not out, at most the pool's capacity.
    free: Vec<Vec<u8>>,
    /// Buffers that are out: in frames that are alive.
    outstanding: usize,
    /// Buffers allocated, or grown for a larger picture.
    allocations: u64,
    /// Pictures refused because every buffer was out.
    exhausted: u64,
}

#[derive(Debug)]
struct PoolShared {
    capacity: usize,
    state: Mutex<PoolState>,
}

impl PoolShared {
    fn state(&self) -> std::sync::MutexGuard<'_, PoolState> {
        // The state is a list and three counters, consistent after every
        // statement: a panic elsewhere leaves nothing half done.
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// A bounded pool of picture buffers: where a decoder's
/// [`Nv12Frame`]s get their memory, and where it goes back when the last
/// clone of a frame is dropped. Cloning the pool is cheap; the clones share
/// the buffers.
///
/// At most `capacity` buffers are out at once. A buffer is allocated the
/// first time it is needed and kept; it is grown when a larger picture
/// needs it (a new stream size), so a stream of one size allocates nothing
/// once every buffer it uses exists. [`allocations`](Self::allocations)
/// counts both.
#[derive(Clone, Debug)]
pub struct Nv12Pool {
    shared: Arc<PoolShared>,
}

impl Nv12Pool {
    /// A pool of at most `capacity` buffers, at least one and at most
    /// [`NV12_POOL_BUFFERS`](crate::limits::NV12_POOL_BUFFERS).
    #[must_use]
    pub fn new(capacity: usize) -> Self {
        let capacity = capacity.clamp(1, crate::limits::NV12_POOL_BUFFERS);
        Self {
            shared: Arc::new(PoolShared {
                capacity,
                state: Mutex::new(PoolState {
                    free: Vec::with_capacity(capacity),
                    ..PoolState::default()
                }),
            }),
        }
    }

    /// How many buffers may be out at once.
    #[must_use]
    pub fn capacity(&self) -> usize {
        self.shared.capacity
    }

    /// How many buffers are out now: in frames that are alive.
    #[must_use]
    pub fn outstanding(&self) -> usize {
        self.shared.state().outstanding
    }

    /// How many buffers were allocated or grown since the pool was made.
    #[must_use]
    pub fn allocations(&self) -> u64 {
        self.shared.state().allocations
    }

    /// How many pictures were refused because every buffer was out.
    #[must_use]
    pub fn exhausted(&self) -> u64 {
        self.shared.state().exhausted
    }

    /// A buffer of exactly `len` bytes whose content is whatever it held
    /// before: the caller writes every byte. `None` when every buffer is
    /// out.
    fn take(&self, len: usize) -> Option<PooledBuffer> {
        let mut state = self.shared.state();
        if state.outstanding >= self.shared.capacity {
            state.exhausted = state.exhausted.saturating_add(1);
            return None;
        }
        // The free buffer that is already large enough, else any.
        let index = state
            .free
            .iter()
            .position(|buffer| buffer.capacity() >= len)
            .or_else(|| state.free.len().checked_sub(1));
        let mut data = index.map_or_else(Vec::new, |index| state.free.swap_remove(index));
        if data.capacity() < len {
            state.allocations = state.allocations.saturating_add(1);
        }
        state.outstanding += 1;
        drop(state);
        if data.len() != len {
            // Only when the size changed: the bytes are overwritten anyway.
            data.resize(len, 0);
        }
        Some(PooledBuffer {
            data,
            pool: Arc::clone(&self.shared),
        })
    }
}

/// A buffer of an [`Nv12Pool`] that goes back to it when dropped.
struct PooledBuffer {
    data: Vec<u8>,
    pool: Arc<PoolShared>,
}

impl Drop for PooledBuffer {
    fn drop(&mut self) {
        let data = core::mem::take(&mut self.data);
        let mut state = self.pool.state();
        state.outstanding = state.outstanding.saturating_sub(1);
        if state.free.len() < self.pool.capacity {
            state.free.push(data);
        }
    }
}

/// A picture in system memory as NV12: a plane of luma samples, then one
/// of interleaved U and V samples at half the resolution in both
/// directions. Both planes have [`stride`](Self::stride) bytes per row: the
/// width rounded up to even, so that a row of chroma pairs fits. The rows
/// beyond the visible picture of a decoder's surface (1088 coded lines for
/// 1080 visible ones) are not part of it.
///
/// The buffer belongs to an [`Nv12Pool`]; clones share it, and it goes
/// back to the pool when the last clone is dropped.
#[derive(Clone)]
pub struct Nv12Frame {
    width: u32,
    height: u32,
    buffer: Arc<PooledBuffer>,
}

impl Nv12Frame {
    /// Copies a picture of `width` by `height` whose rows are reached
    /// through two functions into a buffer of `pool`: `luma(row)` gives at
    /// least `width` bytes of luma row `row`, `chroma(row)` at least
    /// `2 * ceil(width / 2)` bytes of interleaved chroma row `row`. This is
    /// how the system-memory paths of the hardware decoders read their
    /// pictures (a CUDA pinned buffer, an AMF host surface, a locked Media
    /// Foundation buffer): rows with a stride of their own, of a surface
    /// that may be taller than the picture.
    ///
    /// An odd width leaves one byte at the end of each luma row; it repeats
    /// the last sample of the row.
    ///
    /// # Errors
    ///
    /// [`FrameError::Size`] when the size is outside the bounds of the
    /// crate; [`FrameError::PlaneTooShort`] when a row is missing or short;
    /// [`FrameError::PoolExhausted`] when every buffer of the pool is out.
    pub fn copy_rows<'a>(
        pool: &Nv12Pool,
        width: u32,
        height: u32,
        luma: impl Fn(u32) -> Option<&'a [u8]>,
        chroma: impl Fn(u32) -> Option<&'a [u8]>,
    ) -> Result<Self, FrameError> {
        I420Frame::check_size(width, height)?;
        let stride = Self::stride_of(width);
        let rows = height as usize + height.div_ceil(2) as usize;
        let mut buffer = pool.take(stride * rows).ok_or(FrameError::PoolExhausted)?;
        let w = width as usize;
        let (luma_out, chroma_out) = buffer.data.split_at_mut(stride * height as usize);
        for (row, out) in (0..height).zip(luma_out.chunks_exact_mut(stride)) {
            let source = luma(row)
                .and_then(|source| source.get(..w))
                .ok_or(FrameError::PlaneTooShort { plane: "Y" })?;
            out[..w].copy_from_slice(source);
            if stride > w {
                out[w] = source[w - 1];
            }
        }
        for (row, out) in (0..height.div_ceil(2)).zip(chroma_out.chunks_exact_mut(stride)) {
            let source = chroma(row)
                .and_then(|source| source.get(..stride))
                .ok_or(FrameError::PlaneTooShort { plane: "UV" })?;
            out.copy_from_slice(source);
        }
        Ok(Self {
            width,
            height,
            buffer: Arc::new(buffer),
        })
    }

    /// Copies the visible `width` by `height` of an NV12 surface in one
    /// buffer (`stride` bytes per row of both planes, the chroma plane
    /// starting at byte `uv_offset`, which is the stride times the coded
    /// height: 1088 rows for 1080p) into a buffer of `pool`.
    ///
    /// # Errors
    ///
    /// As [`copy_rows`](Self::copy_rows); [`FrameError::PlaneTooShort`]
    /// also when the stride is shorter than a row or the chroma plane
    /// would start inside the visible luma rows.
    pub fn copy_surface(
        pool: &Nv12Pool,
        surface: &[u8],
        stride: usize,
        uv_offset: usize,
        width: u32,
        height: u32,
    ) -> Result<Self, FrameError> {
        let luma_rows = stride.checked_mul(height as usize);
        if stride < Self::stride_of(width) || luma_rows.is_none_or(|rows| rows > uv_offset) {
            return Err(FrameError::PlaneTooShort { plane: "Y" });
        }
        let row = |base: usize, row: u32| {
            let start = base.checked_add((row as usize).checked_mul(stride)?)?;
            surface.get(start..start.checked_add(stride)?)
        };
        Self::copy_rows(
            pool,
            width,
            height,
            |index| row(0, index),
            |index| row(uv_offset, index),
        )
    }

    /// The bytes per row of both planes for a picture `width` wide.
    const fn stride_of(width: u32) -> usize {
        (width as usize + 1) & !1
    }

    /// The width in pixels.
    #[must_use]
    pub const fn width(&self) -> u32 {
        self.width
    }

    /// The height in pixels.
    #[must_use]
    pub const fn height(&self) -> u32 {
        self.height
    }

    /// The bytes from one row to the next, in both planes: the width
    /// rounded up to even.
    #[must_use]
    pub const fn stride(&self) -> usize {
        Self::stride_of(self.width)
    }

    /// The rows of the chroma plane: half the height, rounded up.
    #[must_use]
    pub const fn chroma_height(&self) -> u32 {
        self.height.div_ceil(2)
    }

    /// The luma plane: [`height`](Self::height) rows of
    /// [`stride`](Self::stride) bytes.
    #[must_use]
    pub fn y(&self) -> &[u8] {
        &self.buffer.data[..self.stride() * self.height as usize]
    }

    /// The chroma plane: [`chroma_height`](Self::chroma_height) rows of
    /// [`stride`](Self::stride) bytes, U and V interleaved.
    #[must_use]
    pub fn uv(&self) -> &[u8] {
        &self.buffer.data[self.stride() * self.height as usize..]
    }

    /// The picture as I420, in a new allocation: for a consumer that only
    /// takes I420 (an encoder, a test).
    ///
    /// # Errors
    ///
    /// None in practice: the size was checked when the frame was made and
    /// its planes hold what the size needs. The error of
    /// [`I420Frame::from_planes`] is passed on rather than assumed away.
    pub fn to_i420(&self) -> Result<I420Frame, FrameError> {
        let (cw, ch) = (
            self.width.div_ceil(2) as usize,
            self.chroma_height() as usize,
        );
        let mut u = Vec::with_capacity(cw * ch);
        let mut v = Vec::with_capacity(cw * ch);
        for row in self.uv().chunks_exact(self.stride()) {
            for pair in row.chunks_exact(2).take(cw) {
                u.push(pair[0]);
                v.push(pair[1]);
            }
        }
        I420Frame::from_planes(self.width, self.height, self.y(), self.stride(), &u, &v, cw)
    }
}

impl fmt::Debug for Nv12Frame {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Nv12Frame")
            .field("width", &self.width)
            .field("height", &self.height)
            .finish_non_exhaustive()
    }
}
