//! A synthetic source: a deterministic moving pattern in I420.
//!
//! Every picture is a pure function of its index and size ([`render`]), so
//! a test can compare what the far end decoded with what was sent. The
//! index is drawn into the picture itself, as a row of 16 black and white
//! blocks at the top left that survive lossy coding ([`read_index`]): the
//! far end finds which picture it holds without any side channel.
//!
//! The pattern is smooth (gradients), with two boxes that move every frame,
//! so the encoder has motion to code and the PSNR of a good round trip is
//! well above 30 dB.
//!
//! The source captures at its own rate on a schedule of its own (frame `k`
//! at `start + k * interval`, stamped with that time), which a
//! [`SyntheticControl`] can change while it runs: its rate and its size, to
//! test how a pipeline follows.

use core::time::Duration;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};

use parties_encdec::{GpuFrame, I420Frame};

use super::{CapturedFrame, SourceError, SourceKind, SourceRequest, VideoSource};
use crate::clock::{now_us, sleep_until_us};
use crate::pacing::frame_interval_us;

/// The side of one block of the index code, in pixels.
pub const INDEX_BLOCK: u32 = 8;

/// How many bits of the index are drawn: the index wraps at `2^16`.
pub const INDEX_BITS: u32 = 16;

/// The smallest picture that carries its index: 128 by 16 pixels.
pub const MIN_INDEXED_SIZE: (u32, u32) = (INDEX_BLOCK * INDEX_BITS, 2 * INDEX_BLOCK);

/// The texture of [`render_detailed`] changes one band of this many per
/// picture.
pub const TEXTURE_BANDS: u32 = 16;

/// The luma of a set bit and of a clear one.
const BIT_ON: u8 = 235;
const BIT_OFF: u8 = 16;

/// Renders picture `index` of a `width` x `height` pattern.
///
/// # Errors
///
/// [`parties_encdec::FrameError`] when the size is outside the bounds of
/// `parties-encdec`.
pub fn render(
    index: u32,
    width: u32,
    height: u32,
) -> Result<I420Frame, parties_encdec::FrameError> {
    render_detailed(index, width, height, 0)
}

/// Renders picture index with detail: a pseudo-random texture of that
/// amplitude on the luma, different in every picture, that costs an encoder
/// bits the way the fine detail of a real screen does. 0 is [`render`].
/// Still a pure function of its arguments.
///
/// # Errors
///
/// [`parties_encdec::FrameError`] when the size is outside the bounds of
/// `parties-encdec`.
pub fn render_detailed(
    index: u32,
    width: u32,
    height: u32,
    detail: u8,
) -> Result<I420Frame, parties_encdec::FrameError> {
    let (w, h) = (width as usize, height as usize);
    let (cw, ch) = (width.div_ceil(2) as usize, height.div_ceil(2) as usize);
    let mut y = vec![0_u8; w * h];
    let mut u = vec![0_u8; cw * ch];
    let mut v = vec![0_u8; cw * ch];

    // Background: a diagonal gradient from 40 to 200.
    for (row, line) in y.chunks_exact_mut(w.max(1)).enumerate() {
        let base = 40 + row * 60 / h.max(1);
        for (col, pixel) in line.iter_mut().enumerate() {
            *pixel = u8::try_from(base + col * 100 / w.max(1)).unwrap_or(u8::MAX);
        }
    }

    // Two boxes moving across, one bright and one dark, in opposite
    // directions; below the index row.
    let top = (2 * INDEX_BLOCK) as usize;
    let (box_w, box_h) = ((w / 5).max(4), (h / 5).max(4));
    let step = (w / 60).max(2);
    let travel_x = w.saturating_sub(box_w).max(1);
    let travel_y = h.saturating_sub(box_h + top).max(1);
    let i = index as usize;
    let bounce = |position: usize, travel: usize| {
        let phase = position % (2 * travel);
        if phase < travel {
            phase
        } else {
            2 * travel - phase
        }
    };
    let boxes = [
        (
            bounce(i * step, travel_x),
            top + bounce(i * step / 2, travel_y),
            225_u8,
        ),
        (
            travel_x - bounce(i * step, travel_x),
            top + travel_y - bounce(i * step / 3, travel_y),
            24_u8,
        ),
    ];
    for (x0, y0, value) in boxes {
        for row in y0..(y0 + box_h).min(h) {
            let line = &mut y[row * w..row * w + w];
            for pixel in &mut line[x0..(x0 + box_w).min(w)] {
                *pixel = value;
            }
        }
    }

    // Texture: a hash of the position and a generation, below the index
    // row. One band of [`TEXTURE_BANDS`] gets a new generation per
    // picture, like a screen where part of the content changes: delta
    // frames cost about a band's worth of bits, and no picture looks like
    // a scene change to the encoder.
    if detail > 0 {
        let amplitude = u32::from(detail);
        for (row, line) in y.chunks_exact_mut(w.max(1)).enumerate().skip(top) {
            let band = (row * TEXTURE_BANDS as usize / h.max(1)) as u32;
            let generation = (index + TEXTURE_BANDS - band) / TEXTURE_BANDS;
            for (col, pixel) in line.iter_mut().enumerate() {
                let mut hash = (row as u32).wrapping_mul(0x9e37_79b1)
                    ^ (col as u32).wrapping_mul(0x85eb_ca77)
                    ^ generation.wrapping_mul(0xc2b2_ae3d);
                hash ^= hash >> 15;
                hash = hash.wrapping_mul(0x2c1b_3c6d);
                hash ^= hash >> 12;
                let offset = (hash % (amplitude + 1)).cast_signed() - (amplitude / 2).cast_signed();
                *pixel = u8::try_from((i32::from(*pixel) + offset).clamp(0, 255)).unwrap_or(0);
            }
        }
    }

    // Chroma: two smooth gradients.
    for row in 0..ch {
        for col in 0..cw {
            u[row * cw + col] = u8::try_from(96 + col * 64 / cw.max(1)).unwrap_or(u8::MAX);
            v[row * cw + col] = u8::try_from(160 - row * 64 / ch.max(1)).unwrap_or(0);
        }
    }

    // The index, least significant bit first, on a neutral strip.
    if width >= MIN_INDEXED_SIZE.0 && height >= MIN_INDEXED_SIZE.1 {
        let block = INDEX_BLOCK as usize;
        for row in 0..2 * block {
            y[row * w..row * w + INDEX_BITS as usize * block].fill(128);
        }
        for bit in 0..INDEX_BITS as usize {
            let value = if index >> bit & 1 == 1 {
                BIT_ON
            } else {
                BIT_OFF
            };
            for row in 0..block {
                let start = row * w + bit * block;
                y[start..start + block].fill(value);
            }
        }
    }

    I420Frame::from_planes(width, height, &y, w, &u, &v, cw)
}

/// Reads the index [`render`] drew into a picture, decoded or not. `None`
/// when the picture is too small to carry one.
#[must_use]
pub fn read_index(frame: &I420Frame) -> Option<u32> {
    if frame.width() < MIN_INDEXED_SIZE.0 || frame.height() < MIN_INDEXED_SIZE.1 {
        return None;
    }
    let w = frame.width() as usize;
    let block = INDEX_BLOCK as usize;
    let luma = frame.y();
    let mut index = 0_u32;
    for bit in 0..INDEX_BITS as usize {
        // The centre of the block, away from its edges where coding blurs.
        let mut sum = 0_u32;
        for row in 2..block - 2 {
            for col in 2..block - 2 {
                sum += u32::from(luma[row * w + bit * block + col]);
            }
        }
        let mean = sum / ((block as u32 - 4) * (block as u32 - 4));
        if mean > 128 {
            index |= 1 << bit;
        }
    }
    Some(index)
}

/// The index of picture `k` as [`read_index`] reads it back: `k` modulo
/// `2^16`.
#[must_use]
pub const fn wire_index(k: u64) -> u32 {
    (k % (1 << INDEX_BITS)) as u32
}

/// Changes a running [`SyntheticSource`]: its size and its rate.
#[derive(Clone, Debug)]
pub struct SyntheticControl {
    shared: Arc<Shared>,
}

#[derive(Debug)]
struct Shared {
    /// Width in the high half, height in the low half.
    size: AtomicU64,
    fps: AtomicU32,
    produced: AtomicU64,
}

impl SyntheticControl {
    /// Captures at `width` x `height` from the next frame on.
    pub fn set_size(&self, width: u32, height: u32) {
        self.shared.size.store(
            u64::from(width) << 32 | u64::from(height),
            Ordering::Release,
        );
    }

    /// Captures at `fps` frames per second from the next frame on.
    pub fn set_fps(&self, fps: u32) {
        self.shared.fps.store(fps, Ordering::Release);
    }

    /// Pictures produced so far.
    #[must_use]
    pub fn produced(&self) -> u64 {
        self.shared.produced.load(Ordering::Acquire)
    }
}

/// The synthetic source. See the [module documentation](self).
#[derive(Debug)]
pub struct SyntheticSource {
    shared: Arc<Shared>,
    /// The index of the next picture.
    index: u64,
    /// When the next picture is due. `None`: not started.
    next_us: Option<i64>,
    /// The rate the schedule was made for.
    scheduled_fps: u32,
    stopped: bool,
    detail: u8,
}

impl SyntheticSource {
    /// A source of `width` x `height` pictures at `fps` frames per second.
    #[must_use]
    pub fn new(width: u32, height: u32, fps: u32) -> Self {
        Self {
            shared: Arc::new(Shared {
                size: AtomicU64::new(u64::from(width) << 32 | u64::from(height)),
                fps: AtomicU32::new(fps),
                produced: AtomicU64::new(0),
            }),
            index: 0,
            next_us: None,
            scheduled_fps: fps,
            stopped: false,
            detail: 0,
        }
    }

    /// The same source with a texture of amplitude `detail`
    /// ([`render_detailed`]).
    #[must_use]
    pub const fn with_detail(mut self, detail: u8) -> Self {
        self.detail = detail;
        self
    }

    /// A handle that changes the source while it runs.
    #[must_use]
    pub fn control(&self) -> SyntheticControl {
        SyntheticControl {
            shared: Arc::clone(&self.shared),
        }
    }

    fn size(&self) -> (u32, u32) {
        let packed = self.shared.size.load(Ordering::Acquire);
        // The two halves, as `set_size` packed them.
        ((packed >> 32) as u32, packed as u32)
    }
}

impl VideoSource for SyntheticSource {
    fn kind(&self) -> SourceKind {
        SourceKind::Synthetic
    }

    fn start(&mut self, _request: &SourceRequest) -> Result<(), SourceError> {
        let (width, height) = self.size();
        // Fail now rather than on every frame.
        render(0, width, height).map_err(|_| SourceError::Unavailable("unsupported size"))?;
        self.stopped = false;
        self.next_us = Some(now_us());
        Ok(())
    }

    fn next_frame(&mut self, timeout: Duration) -> Result<Option<CapturedFrame>, SourceError> {
        if self.stopped {
            return Err(SourceError::Closed(SourceKind::Synthetic));
        }
        let fps = self.shared.fps.load(Ordering::Acquire);
        let interval = frame_interval_us(fps);
        let now = now_us();
        let mut due = *self.next_us.get_or_insert(now);
        if fps != self.scheduled_fps {
            // A new rate: a new schedule from now.
            self.scheduled_fps = fps;
            due = now;
        }
        let limit = now.saturating_add(i64::try_from(timeout.as_micros()).unwrap_or(i64::MAX));
        if due > limit {
            sleep_until_us(limit);
            return Ok(None);
        }
        sleep_until_us(due);
        // More than one interval behind: skip ahead instead of bursting, as
        // a camera drops frames nobody read.
        let now = now_us();
        if now.saturating_sub(due) > interval {
            due = now;
        }
        self.next_us = Some(due.saturating_add(interval));

        let (width, height) = self.size();
        let picture = render_detailed(wire_index(self.index), width, height, self.detail)
            .map_err(|_| SourceError::Unavailable("unsupported size"))?;
        self.index = self.index.wrapping_add(1);
        self.shared.produced.fetch_add(1, Ordering::AcqRel);
        Ok(Some(CapturedFrame {
            // The timestamp of the codecs is in units of 100 ns.
            frame: GpuFrame::from_i420(picture, due.saturating_mul(10)),
            capture_us: due,
        }))
    }

    fn set_rate(&mut self, _fps: u32) {
        // The source keeps its own rate: it models a device that captures
        // at the rate of its format, and the pipeline paces.
    }

    fn stop(&mut self) {
        self.stopped = true;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_index_reads_back() {
        for index in [0, 1, 2, 255, 256, 4_095, 40_000, 65_535] {
            let frame = render(index, 320, 180).unwrap();
            assert_eq!(read_index(&frame), Some(index));
            let detailed = render_detailed(index, 320, 180, 60).unwrap();
            assert_eq!(read_index(&detailed), Some(index));
            assert_ne!(detailed.y(), frame.y());
        }
        assert_eq!(
            render_detailed(9, 320, 180, 0).unwrap().y(),
            render(9, 320, 180).unwrap().y()
        );
        assert_eq!(wire_index(65_536 + 7), 7);
        assert_eq!(read_index(&render(3, 64, 64).unwrap()), None);
    }

    #[test]
    fn pictures_are_deterministic_and_move() {
        let a = render(10, 320, 180).unwrap();
        let b = render(10, 320, 180).unwrap();
        let c = render(11, 320, 180).unwrap();
        assert_eq!(a.y(), b.y());
        let changed = a.y().iter().zip(c.y()).filter(|(x, y)| x != y).count();
        assert!(changed > 1_000, "{changed}");
    }

    #[test]
    fn odd_and_tiny_sizes_render() {
        for (w, h) in [(2, 2), (63, 17), (129, 33), (1919, 1081)] {
            let frame = render(3, w, h).unwrap();
            assert_eq!((frame.width(), frame.height()), (w, h));
        }
    }

    #[test]
    fn the_source_follows_its_control() {
        let mut source = SyntheticSource::new(160, 96, 120);
        let control = source.control();
        source
            .start(&SourceRequest {
                fps: 120,
                max_size: None,
            })
            .unwrap();
        let first = source
            .next_frame(Duration::from_millis(100))
            .unwrap()
            .unwrap();
        assert_eq!(first.frame.width, 160);
        control.set_size(256, 128);
        let second = source
            .next_frame(Duration::from_millis(100))
            .unwrap()
            .unwrap();
        assert_eq!((second.frame.width, second.frame.height), (256, 128));
        assert!(second.capture_us > first.capture_us);
        assert_eq!(second.frame.timestamp, second.capture_us * 10);
        assert_eq!(control.produced(), 2);
        control.set_fps(1);
        let _ = source.next_frame(Duration::from_millis(100)).unwrap();
        // The next one is a second away: a short wait gives nothing.
        assert!(
            source
                .next_frame(Duration::from_millis(5))
                .unwrap()
                .is_none()
        );
        source.stop();
        assert_eq!(
            source.next_frame(Duration::ZERO).unwrap_err(),
            SourceError::Closed(SourceKind::Synthetic)
        );
    }
}
