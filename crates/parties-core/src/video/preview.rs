//! The user's own stream, as it was captured.
//!
//! A share is previewed from the source, before the encoder and without
//! the network (`docs/rust-rewrite/08-client-design.md` section 5.1:
//! "self-preview shows the captured frame directly"). The C++ client
//! decoded its own encoder's output for it.
//!
//! [`PreviewTee`] sits between the source and the send pipeline and hands
//! the captured pictures to a [`PreviewSlot`] on their way through. The
//! slot keeps a picture only while somebody reads it: a share nobody
//! previews pays nothing but the size of each picture, two numbers the
//! diagnostics read ([`PreviewSlot::captured_size`]). "While" is
//! [`PREVIEW_WANTED_FOR`] after the last read: the window reads the slot
//! for every frame it draws while the user's own stream is on show, and
//! stops when it is not, and the copies stop with it.
//!
//! - **A picture in system memory** (a camera, a test pattern) is copied
//!   for the slot, every one (the pipeline takes ownership of the one it
//!   is given).
//! - **A picture on the GPU** (a captured screen or window) is not drawable
//!   by the window. Its source gives a reader of its device
//!   ([`OpenedSource::preview`](super::OpenedSource::preview)), and the tee
//!   hands the slot what [`GpuPreview`] reads back: NV12 in memory, at
//!   most 1280 x 720, at the frame rate of the share (the tee tells the
//!   preview the rate the pipeline starts its source with, and every
//!   change of it), one captured frame late, never waiting for the GPU
//!   (`parties_video::preview`). A source
//!   without a reader, or one whose reader failed, gives the preview up
//!   for the share; the slot then gets the texture, as before, and the
//!   window shows the stream without a picture. The share itself goes on
//!   either way. What became of the preview is counted
//!   ([`PreviewSlot::stats`]).
//!
//! # The still for those who do not watch
//!
//! The same tee hands out the one picture a preview of the stream is made
//! of for the members who do not watch it
//! (`docs/rust-rewrite/08-client-design.md` section 5.5). The session asks
//! for it ([`PreviewSlot::want_still`]) when the share starts and then once
//! an interval, and takes it when it is there ([`PreviewSlot::take_still`]).
//! What the capture thread pays for it is the same as for one picture of
//! the preview above, once: a copy of a picture in memory, or one read-back
//! of a picture on the GPU, which is never waited for either. Scaling it
//! and making a PNG of it is the session's business, on another thread.
//! A share whose pictures on the GPU cannot be read back has no still
//! ([`StillTaken::Unavailable`]).

use core::time::Duration;
use std::sync::atomic::{AtomicI64, AtomicU8, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use parties_video::clock::now_us;
use parties_video::{
    CapturedFrame, GpuPreview, PreviewReaderFactory, PreviewStats, SourceError, SourceKind,
    SourceRequest, VideoSource,
};

/// How long after the last read the slot still keeps pictures. A window
/// that shows the stream reads far more often (once per frame it draws);
/// one that stopped showing it stops reading, and a second later nothing
/// is copied or read back from the GPU for it any more.
pub const PREVIEW_WANTED_FOR: Duration = Duration::from_secs(1);

/// No still is asked for.
const STILL_IDLE: u8 = 0;
/// A still is asked for and not captured yet.
const STILL_ASKED: u8 = 1;
/// The share has no stills: its pictures cannot be had in memory.
const STILL_UNAVAILABLE: u8 = 2;

/// What [`PreviewSlot::take_still`] found.
#[derive(Debug)]
pub(crate) enum StillTaken {
    /// The picture that was asked for: in memory, as it was captured or
    /// as it was read back from the GPU.
    Picture(CapturedFrame),
    /// Nothing was captured since it was asked for.
    NotYet,
    /// The share cannot give one: its pictures are on the GPU and cannot
    /// be read back.
    Unavailable,
}

/// The latest captured picture of a share of the user.
///
/// Reading never waits for the capture beyond a pointer clone under a lock
/// the capture holds for a pointer swap. A read turns the slot on for
/// [`PREVIEW_WANTED_FOR`]: the first returns nothing, and the pictures
/// captured while it is on are kept.
#[derive(Debug, Default)]
pub struct PreviewSlot {
    frame: Mutex<Option<Arc<CapturedFrame>>>,
    /// Pictures kept, the first included.
    generation: AtomicU64,
    /// When the slot was last read, on the capture clock plus one; 0 while
    /// nobody has read it.
    read_at: AtomicI64,
    /// The size of the picture that was captured last, the width in the
    /// upper half and the height in the lower; 0 before the first. Kept
    /// whether or not anyone reads the slot: it is two numbers.
    size: AtomicU64,
    /// What became of the preview of pictures on the GPU.
    stats: Mutex<PreviewStats>,
    /// Whether a still is asked for: one of the `STILL_` values.
    still_state: AtomicU8,
    /// The still that was captured and not taken yet: at most one.
    still: Mutex<Option<CapturedFrame>>,
}

impl PreviewSlot {
    fn lock(&self) -> std::sync::MutexGuard<'_, Option<Arc<CapturedFrame>>> {
        // The lock guards a pointer: a panic while it was held left it
        // whole.
        self.frame.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The newest picture, if one was captured since the slot was first
    /// read.
    #[must_use]
    pub fn latest(&self) -> Option<Arc<CapturedFrame>> {
        self.touch();
        self.lock().clone()
    }

    /// The newest picture if it is newer than generation `seen`, with its
    /// generation.
    #[must_use]
    pub fn newer_than(&self, seen: u64) -> Option<(u64, Arc<CapturedFrame>)> {
        self.touch();
        let frame = self.lock();
        let generation = self.generation.load(Ordering::Acquire);
        if generation <= seen {
            return None;
        }
        frame.clone().map(|frame| (generation, frame))
    }

    /// How many pictures the slot kept.
    #[must_use]
    pub fn generation(&self) -> u64 {
        self.generation.load(Ordering::Acquire)
    }

    /// The size of the picture the source delivered last, in pixels:
    /// what was captured, before the share's scale and before the height
    /// the member's roles allow. `None` before the first picture and
    /// after the share ended. Reading it does not turn the slot on.
    #[must_use]
    pub fn captured_size(&self) -> Option<(u32, u32)> {
        let size = self.size.load(Ordering::Acquire);
        let (width, height) = ((size >> 32) as u32, size as u32);
        (width > 0 && height > 0).then_some((width, height))
    }

    /// What became of the preview of pictures on the GPU: read back,
    /// skipped, failed, given up. All zero for a source whose pictures
    /// are in memory, and while nobody has read the slot.
    #[must_use]
    pub fn stats(&self) -> PreviewStats {
        *self.stats.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// A read: the slot is wanted from now for [`PREVIEW_WANTED_FOR`].
    fn touch(&self) {
        // Plus one, so that a read at time zero is not "never".
        self.read_at
            .store(now_us().saturating_add(1), Ordering::Release);
    }

    /// Whether anyone read the slot within [`PREVIEW_WANTED_FOR`].
    pub(crate) fn wanted(&self) -> bool {
        let read_at = self.read_at.load(Ordering::Acquire);
        let wanted_for = i64::try_from(PREVIEW_WANTED_FOR.as_micros()).unwrap_or(i64::MAX);
        read_at != 0 && now_us().saturating_sub(read_at - 1) <= wanted_for
    }

    /// Notes the size of a captured picture, read or not.
    fn note_size(&self, frame: &CapturedFrame) {
        self.size.store(
            (u64::from(frame.frame.width) << 32) | u64::from(frame.frame.height),
            Ordering::Release,
        );
    }

    /// A picture was captured: a copy of it is kept.
    fn publish(&self, frame: &CapturedFrame) {
        self.keep(frame.clone());
    }

    /// Keeps `frame` as the newest picture.
    fn keep(&self, frame: CapturedFrame) {
        let kept = Arc::new(frame);
        let mut slot = self.lock();
        *slot = Some(kept);
        self.generation.fetch_add(1, Ordering::AcqRel);
    }

    fn set_stats(&self, stats: PreviewStats) {
        *self.stats.lock().unwrap_or_else(PoisonError::into_inner) = stats;
    }

    /// Empties the slot: the share ended.
    pub(crate) fn clear(&self) {
        *self.lock() = None;
        self.size.store(0, Ordering::Release);
        *self.still_lock() = None;
        self.still_state.store(STILL_IDLE, Ordering::Release);
    }

    fn still_lock(&self) -> std::sync::MutexGuard<'_, Option<CapturedFrame>> {
        // The lock guards a pointer, as the one of the newest picture.
        self.still.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Asks for one still: the next picture the source captures is kept
    /// for [`PreviewSlot::take_still`], whether or not anybody reads the
    /// slot. Asking again before it was taken asks for nothing more.
    pub(crate) fn want_still(&self) {
        self.still_state.store(STILL_ASKED, Ordering::Release);
    }

    /// The still that was asked for, once: the picture leaves the slot.
    pub(crate) fn take_still(&self) -> StillTaken {
        if let Some(frame) = self.still_lock().take() {
            return StillTaken::Picture(frame);
        }
        if self.still_state.load(Ordering::Acquire) == STILL_UNAVAILABLE {
            StillTaken::Unavailable
        } else {
            StillTaken::NotYet
        }
    }

    /// Whether a still is asked for and not captured yet.
    fn still_wanted(&self) -> bool {
        self.still_state.load(Ordering::Acquire) == STILL_ASKED
    }

    /// The still that was asked for was captured.
    fn give_still(&self, frame: CapturedFrame) {
        *self.still_lock() = Some(frame);
        // A share that ended meanwhile cleared the slot: its still is
        // dropped with the slot.
        let _ = self.still_state.compare_exchange(
            STILL_ASKED,
            STILL_IDLE,
            Ordering::AcqRel,
            Ordering::Acquire,
        );
    }

    /// The share has no stills.
    fn no_still(&self) {
        let _ = self.still_state.compare_exchange(
            STILL_ASKED,
            STILL_UNAVAILABLE,
            Ordering::AcqRel,
            Ordering::Acquire,
        );
    }
}

/// A source that shows the slot what it captures. See the module
/// documentation.
pub(crate) struct PreviewTee {
    source: Box<dyn VideoSource>,
    slot: Arc<PreviewSlot>,
    gpu: GpuPreview,
    /// When the newest picture that passed was captured.
    last_capture_us: Option<i64>,
    /// While a still of pictures on the GPU is asked for: a picture read
    /// back that was captured before this is older than what the source
    /// shows now, and is no still. It is the capture time of the newest
    /// picture that passed before the still was asked for: when nothing
    /// was captured since, that picture is what the source still shows.
    still_floor: Option<i64>,
}

impl PreviewTee {
    /// The tee of `source`, whose pictures on the GPU `reader` reads back
    /// for the preview.
    pub(crate) fn new(
        source: Box<dyn VideoSource>,
        reader: Option<PreviewReaderFactory>,
    ) -> (Self, Arc<PreviewSlot>) {
        let slot = Arc::new(PreviewSlot::default());
        (Self::with_slot(source, reader, Arc::clone(&slot)), slot)
    }

    /// The tee of `source` into a slot that exists already: one that was
    /// handed to a reader before the source was open.
    pub(crate) fn with_slot(
        source: Box<dyn VideoSource>,
        reader: Option<PreviewReaderFactory>,
        slot: Arc<PreviewSlot>,
    ) -> Self {
        Self {
            source,
            slot,
            gpu: GpuPreview::new(reader),
            last_capture_us: None,
            still_floor: None,
        }
    }

    /// Shows the slot what the source gave this turn: `None` when it gave
    /// nothing in time. `shown`: somebody reads the slot; `still`: a still
    /// is asked for.
    fn show(&mut self, frame: Option<&CapturedFrame>, shown: bool, still: bool) {
        let picture = match frame {
            Some(frame) if frame.frame.surface.kind().in_memory() => {
                if shown {
                    self.slot.publish(frame);
                }
                if still {
                    self.slot.give_still(frame.clone());
                }
                return;
            }
            Some(frame) => {
                let picture = self.gpu.offer(&frame.frame, frame.capture_us);
                if self.gpu.given_up() {
                    if shown {
                        // The window shows such a stream without a
                        // picture, and says why.
                        self.slot.publish(frame);
                    }
                    self.slot.no_still();
                }
                picture
            }
            None => self.gpu.poll(),
        };
        if let Some(picture) = picture
            && !self.gpu.given_up()
        {
            // A picture that waited in the reader since somebody last
            // looked is no still of what the source shows now.
            if still
                && self
                    .still_floor
                    .is_none_or(|floor| picture.capture_us >= floor)
            {
                // The same buffer of the preview's pool, until the still
                // is made.
                self.slot.give_still(picture.clone());
            }
            if shown {
                self.slot.keep(picture);
            }
        }
        let stats = self.gpu.stats();
        if stats != self.slot.stats() {
            self.slot.set_stats(stats);
        }
    }
}

impl VideoSource for PreviewTee {
    fn kind(&self) -> SourceKind {
        self.source.kind()
    }

    fn start(&mut self, request: &SourceRequest) -> Result<(), SourceError> {
        // The preview of pictures on the GPU runs at the rate of the
        // share: the user sees their share as smoothly as it is sent.
        self.gpu.set_fps(request.fps);
        tracing::info!(
            kind = ?self.source.kind(),
            fps = request.fps,
            "the user's own preview of a share follows the frame rate of the share"
        );
        self.source.start(request)
    }

    fn next_frame(&mut self, timeout: Duration) -> Result<Option<CapturedFrame>, SourceError> {
        let frame = self.source.next_frame(timeout)?;
        if let Some(frame) = &frame {
            self.slot.note_size(frame);
        }
        let shown = self.slot.wanted();
        let still = self.slot.still_wanted();
        if still {
            if self.still_floor.is_none() {
                self.still_floor = Some(self.last_capture_us.unwrap_or(i64::MIN));
            }
        } else {
            self.still_floor = None;
        }
        if shown || still {
            self.show(frame.as_ref(), shown, still);
        }
        if let Some(frame) = &frame {
            self.last_capture_us = Some(frame.capture_us);
        }
        Ok(frame)
    }

    fn set_rate(&mut self, fps: u32) {
        self.gpu.set_fps(fps);
        tracing::info!(
            kind = ?self.source.kind(),
            fps,
            "the user's own preview of a share follows the new frame rate of the share"
        );
        self.source.set_rate(fps);
    }

    fn last_frame_used(&mut self, used: bool) {
        self.source.last_frame_used(used);
    }

    fn last_frame_detail(&self) -> parties_video::FrameDetail {
        self.source.last_frame_detail()
    }

    fn stop(&mut self) {
        self.source.stop();
        // What the preview of pictures on the graphics card did while the
        // user's own tile was on show: all zero for a source whose pictures
        // are in memory, which are handed on as they are.
        let stats = self.gpu.stats();
        tracing::info!(
            kind = ?self.source.kind(),
            submitted = stats.submitted,
            read_back = stats.read_back,
            not_ready = stats.not_ready,
            pool_exhausted = stats.pool_exhausted,
            failures = stats.failures,
            given_up = stats.given_up,
            "the user's own preview of a share ended"
        );
        self.gpu.stop();
        self.slot.clear();
    }
}

#[cfg(test)]
mod tests {
    use std::collections::VecDeque;

    use parties_encdec::{
        D3d11Texture, GpuFrame, NativeHandle, Nv12Frame, Nv12Pool, PixelFormat, Surface,
        SurfaceLayout,
    };
    use parties_video::preview::{Collected, PreviewError, PreviewReader};
    use parties_video::source::synthetic::{SyntheticSource, read_index};

    use super::*;

    fn next(tee: &mut PreviewTee) -> CapturedFrame {
        loop {
            if let Some(frame) = tee
                .next_frame(Duration::from_secs(1))
                .expect("the source runs")
            {
                return frame;
            }
        }
    }

    #[test]
    fn the_slot_keeps_what_passes_once_it_is_read() {
        let (mut tee, slot) = PreviewTee::new(Box::new(SyntheticSource::new(160, 96, 120)), None);
        assert_eq!(tee.kind(), SourceKind::Synthetic);
        tee.start(&SourceRequest {
            fps: 120,
            max_size: None,
        })
        .expect("the pattern starts");

        // Nothing was captured yet: no size.
        assert_eq!(slot.captured_size(), None);
        // Nobody looks: nothing is kept but the size of what passed, and
        // asking for it turns nothing on.
        next(&mut tee);
        assert_eq!(slot.captured_size(), Some((160, 96)));
        next(&mut tee);
        assert_eq!(slot.generation(), 0);
        // The first look turns the slot on and finds nothing yet.
        assert!(slot.latest().is_none());

        let passed = next(&mut tee);
        let (generation, kept) = slot.newer_than(0).expect("a picture was kept");
        assert_eq!(generation, 1);
        // The same picture the pipeline got: the pattern numbers them.
        let number = |frame: &CapturedFrame| frame.frame.as_i420().and_then(read_index);
        assert_eq!(number(&kept), number(&passed));
        assert!(number(&kept).is_some());
        assert_eq!(kept.capture_us, passed.capture_us);
        assert!(slot.newer_than(generation).is_none(), "nothing newer yet");

        let passed = next(&mut tee);
        let (generation, kept) = slot.newer_than(generation).expect("the next one");
        assert_eq!(generation, 2);
        assert_eq!(number(&kept), number(&passed));
        // Pictures in memory are not the GPU preview's business.
        assert_eq!(slot.stats(), PreviewStats::default());

        // The share ends: the slot is empty.
        tee.stop();
        assert!(slot.latest().is_none());
        assert_eq!(slot.captured_size(), None);
    }

    #[test]
    fn the_slot_stops_keeping_a_while_after_the_last_read() {
        let (mut tee, slot) = PreviewTee::new(Box::new(SyntheticSource::new(160, 96, 120)), None);
        tee.start(&SourceRequest {
            fps: 120,
            max_size: None,
        })
        .expect("the pattern starts");
        assert!(slot.latest().is_none());
        next(&mut tee);
        let kept = slot.generation();
        assert_eq!(kept, 1);

        // Nobody reads for longer than the slot stays on: the window
        // stopped showing the stream.
        std::thread::sleep(PREVIEW_WANTED_FOR + Duration::from_millis(100));
        next(&mut tee);
        next(&mut tee);
        assert_eq!(slot.generation(), kept, "nothing is kept for nobody");
        // The size is still noted: it is not a picture.
        assert_eq!(slot.captured_size(), Some((160, 96)));

        // A read turns it on again.
        assert!(slot.newer_than(kept).is_none());
        next(&mut tee);
        assert_eq!(slot.generation(), kept + 1);
    }

    /// A source of "textures" that hold nothing, 4K, one per call, 60 a
    /// second on the capture clock; `gaps` calls in a row give nothing
    /// after each frame.
    struct TextureSource {
        n: i64,
        gaps: u32,
        gap: u32,
    }

    impl VideoSource for TextureSource {
        fn kind(&self) -> SourceKind {
            SourceKind::Screen
        }

        fn start(&mut self, _request: &SourceRequest) -> Result<(), SourceError> {
            Ok(())
        }

        fn next_frame(&mut self, _timeout: Duration) -> Result<Option<CapturedFrame>, SourceError> {
            if self.gap > 0 {
                self.gap -= 1;
                return Ok(None);
            }
            self.gap = self.gaps;
            self.n += 1;
            Ok(Some(CapturedFrame {
                frame: GpuFrame {
                    timestamp: self.n,
                    width: 3840,
                    height: 2160,
                    surface: Surface::D3d11(D3d11Texture {
                        texture: NativeHandle::new(()),
                        layout: SurfaceLayout::uncropped(3840, 2160, PixelFormat::Bgra8),
                    }),
                },
                capture_us: self.n * 16_667,
            }))
        }

        fn set_rate(&mut self, _fps: u32) {}

        fn stop(&mut self) {}
    }

    /// A [`TextureSource`] whose frames are `interval_us` apart on the
    /// capture clock.
    struct Paced {
        source: TextureSource,
        interval_us: i64,
    }

    impl VideoSource for Paced {
        fn kind(&self) -> SourceKind {
            self.source.kind()
        }

        fn start(&mut self, request: &SourceRequest) -> Result<(), SourceError> {
            self.source.start(request)
        }

        fn next_frame(&mut self, timeout: Duration) -> Result<Option<CapturedFrame>, SourceError> {
            Ok(self.source.next_frame(timeout)?.map(|mut frame| {
                frame.capture_us = frame.frame.timestamp * self.interval_us;
                frame
            }))
        }

        fn set_rate(&mut self, _fps: u32) {}

        fn stop(&mut self) {}
    }

    /// What the fake reader was asked, shared with the test.
    #[derive(Debug, Default)]
    struct Asked {
        made: u64,
        submitted: u64,
    }

    /// A reader that hands back each submission at the next collect, or
    /// fails from its `fail_after`-th submission on.
    struct FakeReader {
        asked: Arc<Mutex<Asked>>,
        pending: VecDeque<((u32, u32), i64, i64)>,
        fail_after: Option<u64>,
    }

    impl PreviewReader for FakeReader {
        fn submit(
            &mut self,
            frame: &GpuFrame,
            size: (u32, u32),
            tag: i64,
        ) -> Result<bool, PreviewError> {
            let mut asked = self.asked.lock().expect("not poisoned");
            asked.submitted += 1;
            if self.fail_after.is_some_and(|after| asked.submitted > after) {
                return Err(PreviewError::DeviceLost);
            }
            self.pending.push_back((size, frame.timestamp, tag));
            Ok(true)
        }

        fn collect(&mut self, pool: &Nv12Pool) -> Result<Collected, PreviewError> {
            let Some((size, timestamp, tag)) = self.pending.pop_front() else {
                return Ok(Collected::Idle);
            };
            let row = vec![128_u8; size.0 as usize];
            let rows = |_| Some(row.as_slice());
            let frame = Nv12Frame::copy_rows(pool, size.0, size.1, rows, rows)
                .map_err(PreviewError::Frame)?;
            Ok(Collected::Picture {
                frame: GpuFrame::from_nv12(frame, timestamp),
                tag,
            })
        }

        fn memory_bytes(&self) -> u64 {
            0
        }
    }

    fn reader(asked: &Arc<Mutex<Asked>>, fail_after: Option<u64>) -> PreviewReaderFactory {
        let asked = Arc::clone(asked);
        PreviewReaderFactory::new(move || {
            asked.lock().expect("not poisoned").made += 1;
            Ok(Box::new(FakeReader {
                asked: Arc::clone(&asked),
                pending: VecDeque::new(),
                fail_after,
            }) as Box<dyn PreviewReader>)
        })
    }

    /// Asks the tee for `calls` frames (or gaps).
    fn turn(tee: &mut PreviewTee, calls: usize) {
        for _ in 0..calls {
            let _ = tee.next_frame(Duration::ZERO).expect("the source runs");
        }
    }

    #[test]
    fn nothing_is_read_back_until_the_slot_is_read() {
        let asked = Arc::new(Mutex::new(Asked::default()));
        let source = TextureSource {
            n: 0,
            gaps: 0,
            gap: 0,
        };
        let (mut tee, slot) = PreviewTee::new(Box::new(source), Some(reader(&asked, None)));
        turn(&mut tee, 120);
        assert_eq!(
            asked.lock().expect("not poisoned").made,
            0,
            "no reader made"
        );
        assert_eq!(slot.generation(), 0);
        assert_eq!(slot.stats(), PreviewStats::default());

        // Somebody looks: pictures in memory, at the preview size, every
        // frame of the capture (it runs at the rate of its share).
        assert!(slot.latest().is_none());
        turn(&mut tee, 120);
        let picture = slot.latest().expect("a picture");
        let nv12 = picture.frame.as_nv12().expect("in memory, NV12");
        assert_eq!((nv12.width(), nv12.height()), (1280, 720));
        // Two seconds of 60 frames: all but the one that waits in the
        // reader.
        let stats = slot.stats();
        assert_eq!(stats.read_back, 119, "{stats:?}");
        assert_eq!(slot.generation(), stats.read_back);
        assert!(!stats.given_up && stats.failures == 0);
        assert_eq!(asked.lock().expect("not poisoned").made, 1);
        // The picture carries the time and the timestamp of its capture.
        assert_eq!(picture.capture_us, picture.frame.timestamp * 16_667);

        // The share ends: the slot empties.
        tee.stop();
        assert!(slot.latest().is_none());
    }

    /// The measurement behind "the own preview is as smooth as the
    /// share": of the frames a capture on the GPU delivers at the rate of
    /// its share, how many reach the preview slot.
    #[test]
    fn the_preview_of_a_capture_on_the_gpu_keeps_the_rate_of_the_share() {
        for fps in [30_u32, 60, 120] {
            let asked = Arc::new(Mutex::new(Asked::default()));
            let source = Paced {
                source: TextureSource {
                    n: 0,
                    gaps: 0,
                    gap: 0,
                },
                interval_us: 1_000_000 / i64::from(fps),
            };
            let (mut tee, slot) = PreviewTee::new(Box::new(source), Some(reader(&asked, None)));
            tee.start(&SourceRequest {
                fps,
                max_size: None,
            })
            .expect("the source starts");
            assert!(slot.latest().is_none());
            // Two seconds of the share.
            let frames = 2 * fps as usize;
            turn(&mut tee, frames);
            let stats = slot.stats();
            eprintln!(
                "own preview at {fps} fps: {} of {frames} captured frames read back, {} not ready",
                stats.read_back, stats.not_ready
            );
            // Every frame but the one that still waits in the reader.
            assert_eq!(stats.read_back, frames as u64 - 1, "{stats:?}");
            assert_eq!(slot.generation(), stats.read_back);
            assert_eq!(stats.not_ready, 0);
            assert!(!stats.given_up);
        }
    }

    #[test]
    fn a_change_of_the_rate_of_a_share_reaches_its_preview() {
        let asked = Arc::new(Mutex::new(Asked::default()));
        let source = Paced {
            source: TextureSource {
                n: 0,
                gaps: 0,
                gap: 0,
            },
            interval_us: 1_000_000 / 60,
        };
        let (mut tee, slot) = PreviewTee::new(Box::new(source), Some(reader(&asked, None)));
        tee.start(&SourceRequest {
            fps: 60,
            max_size: None,
        })
        .expect("the source starts");
        assert!(slot.latest().is_none());
        // The share is brought down to 15 frames a second (a role limit,
        // a refusal of the server) while its source still delivers 60:
        // the preview shows what the share sends, a quarter.
        tee.set_rate(15);
        turn(&mut tee, 120);
        let read_back = slot.stats().read_back;
        assert!((28..=32).contains(&read_back), "{read_back} of 120");
    }

    #[test]
    fn a_picture_waiting_on_the_gpu_is_collected_between_frames() {
        let asked = Arc::new(Mutex::new(Asked::default()));
        // A still screen: a frame, then nothing for a while.
        let source = TextureSource {
            n: 0,
            gaps: 30,
            gap: 0,
        };
        let (mut tee, slot) = PreviewTee::new(Box::new(source), Some(reader(&asked, None)));
        assert!(slot.latest().is_none());
        turn(&mut tee, 2);
        // The frame of the first call, collected at the second, a gap.
        let picture = slot.latest().expect("collected without a new frame");
        assert_eq!(picture.frame.timestamp, 1);
    }

    #[test]
    fn a_failing_reader_is_given_up_and_the_stream_goes_on() {
        let asked = Arc::new(Mutex::new(Asked::default()));
        let source = TextureSource {
            n: 0,
            gaps: 0,
            gap: 0,
        };
        let (mut tee, slot) = PreviewTee::new(Box::new(source), Some(reader(&asked, Some(3))));
        assert!(slot.latest().is_none());
        let mut passed = 0;
        for _ in 0..240 {
            if let Some(frame) = tee.next_frame(Duration::ZERO).expect("the source runs") {
                // Every frame still reaches the pipeline, on the GPU.
                assert!(!frame.frame.surface.kind().in_memory());
                passed += 1;
            }
        }
        assert_eq!(passed, 240);
        let stats = slot.stats();
        assert!(stats.given_up, "{stats:?}");
        assert_eq!(stats.failures, 1);
        assert!(stats.read_back <= 3);
        assert_eq!(
            asked.lock().expect("not poisoned").made,
            1,
            "never made again"
        );
        assert_eq!(asked.lock().expect("not poisoned").submitted, 4);
        // Since then the slot has the texture, as before the preview
        // existed: the window shows the stream without a picture.
        let picture = slot.latest().expect("a picture");
        assert!(!picture.frame.surface.kind().in_memory());
    }

    #[test]
    fn a_still_is_one_picture_whether_or_not_anybody_looks() {
        let (mut tee, slot) = PreviewTee::new(Box::new(SyntheticSource::new(160, 96, 120)), None);
        tee.start(&SourceRequest {
            fps: 120,
            max_size: None,
        })
        .expect("the pattern starts");
        next(&mut tee);
        // Nothing was asked for.
        assert!(matches!(slot.take_still(), StillTaken::NotYet));

        slot.want_still();
        assert!(matches!(slot.take_still(), StillTaken::NotYet));
        let passed = next(&mut tee);
        let number = |frame: &CapturedFrame| frame.frame.as_i420().and_then(read_index);
        let StillTaken::Picture(still) = slot.take_still() else {
            panic!("the next picture is the still");
        };
        // The picture the pipeline got, and nothing of the live preview:
        // nobody reads the slot.
        assert_eq!(number(&still), number(&passed));
        assert_eq!(slot.generation(), 0);
        // One still for one asking.
        next(&mut tee);
        assert!(matches!(slot.take_still(), StillTaken::NotYet));

        // A share that ended has none, also one that was asked for.
        slot.want_still();
        tee.stop();
        assert!(matches!(slot.take_still(), StillTaken::NotYet));
    }

    #[test]
    fn a_still_of_a_picture_on_the_gpu_is_read_back_once() {
        let asked = Arc::new(Mutex::new(Asked::default()));
        let source = TextureSource {
            n: 0,
            gaps: 0,
            gap: 0,
        };
        let (mut tee, slot) = PreviewTee::new(Box::new(source), Some(reader(&asked, None)));
        turn(&mut tee, 30);
        assert_eq!(asked.lock().expect("not poisoned").made, 0);

        slot.want_still();
        // Submitted with the first frame, collected with the second.
        turn(&mut tee, 2);
        let StillTaken::Picture(still) = slot.take_still() else {
            panic!("the still was read back");
        };
        let nv12 = still.frame.as_nv12().expect("in memory, NV12");
        assert_eq!((nv12.width(), nv12.height()), (1280, 720));
        assert_eq!(
            still.frame.timestamp, 31,
            "a frame captured after the asking"
        );
        // Nobody looks: nothing more is read back, and the live preview
        // got nothing.
        let submitted = asked.lock().expect("not poisoned").submitted;
        turn(&mut tee, 120);
        assert_eq!(asked.lock().expect("not poisoned").submitted, submitted);
        assert_eq!(slot.generation(), 0);

        // The next still is of what the source shows then, with the same
        // reader.
        slot.want_still();
        turn(&mut tee, 3);
        let StillTaken::Picture(still) = slot.take_still() else {
            panic!("the second still was read back");
        };
        assert!(still.frame.timestamp > 150, "{}", still.frame.timestamp);
        assert_eq!(asked.lock().expect("not poisoned").made, 1);
    }

    #[test]
    fn a_picture_that_waited_in_the_reader_is_no_still_once_the_source_moved_on() {
        let asked = Arc::new(Mutex::new(Asked::default()));
        // Four frames a second on the capture clock: slower than the
        // pacer of the read-back, so every frame offered is submitted and
        // one stays in the reader when the still is taken.
        struct Slow(TextureSource);
        impl VideoSource for Slow {
            fn kind(&self) -> SourceKind {
                self.0.kind()
            }
            fn start(&mut self, request: &SourceRequest) -> Result<(), SourceError> {
                self.0.start(request)
            }
            fn next_frame(
                &mut self,
                timeout: Duration,
            ) -> Result<Option<CapturedFrame>, SourceError> {
                Ok(self.0.next_frame(timeout)?.map(|mut frame| {
                    frame.capture_us = frame.frame.timestamp * 250_000;
                    frame
                }))
            }
            fn set_rate(&mut self, _fps: u32) {}
            fn stop(&mut self) {}
        }
        let source = Slow(TextureSource {
            n: 0,
            gaps: 0,
            gap: 0,
        });
        let (mut tee, slot) = PreviewTee::new(Box::new(source), Some(reader(&asked, None)));
        slot.want_still();
        turn(&mut tee, 2);
        let StillTaken::Picture(first) = slot.take_still() else {
            panic!("the first still");
        };
        assert_eq!(first.frame.timestamp, 1);
        // Frame 2 was submitted in the turn that collected frame 1, and
        // waits in the reader. The source moves on unseen.
        turn(&mut tee, 20);
        slot.want_still();
        turn(&mut tee, 1);
        // What was collected now is frame 2: twenty frames old.
        assert!(matches!(slot.take_still(), StillTaken::NotYet));
        turn(&mut tee, 1);
        let StillTaken::Picture(second) = slot.take_still() else {
            panic!("the second still");
        };
        assert_eq!(second.frame.timestamp, 23, "the frame of the asking");
    }

    #[test]
    fn a_share_whose_pictures_cannot_be_read_back_has_no_still() {
        let source = TextureSource {
            n: 0,
            gaps: 0,
            gap: 0,
        };
        let (mut tee, slot) = PreviewTee::new(Box::new(source), None);
        slot.want_still();
        turn(&mut tee, 2);
        assert!(matches!(slot.take_still(), StillTaken::Unavailable));
        // Nobody looks: the slot keeps nothing for it.
        assert_eq!(slot.generation(), 0);
    }

    #[test]
    fn a_source_on_the_gpu_without_a_reader_shows_its_texture() {
        let source = TextureSource {
            n: 0,
            gaps: 0,
            gap: 0,
        };
        let (mut tee, slot) = PreviewTee::new(Box::new(source), None);
        assert!(slot.latest().is_none());
        turn(&mut tee, 10);
        assert_eq!(slot.generation(), 10);
        assert!(
            !slot
                .latest()
                .expect("a picture")
                .frame
                .surface
                .kind()
                .in_memory()
        );
        let stats = slot.stats();
        assert!(stats.given_up && stats.failures == 0 && stats.submitted == 0);
    }
}
