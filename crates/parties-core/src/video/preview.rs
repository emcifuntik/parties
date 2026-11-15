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
//!   most 1280 x 720 and 15 pictures a second, one captured frame late,
//!   never waiting for the GPU (`parties_video::preview`). A source
//!   without a reader, or one whose reader failed, gives the preview up
//!   for the share; the slot then gets the texture, as before, and the
//!   window shows the stream without a picture. The share itself goes on
//!   either way. What became of the preview is counted
//!   ([`PreviewSlot::stats`]).

use core::time::Duration;
use std::sync::atomic::{AtomicI64, AtomicU64, Ordering};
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
    }
}

/// A source that shows the slot what it captures. See the module
/// documentation.
pub(crate) struct PreviewTee {
    source: Box<dyn VideoSource>,
    slot: Arc<PreviewSlot>,
    gpu: GpuPreview,
}

impl PreviewTee {
    /// The tee of `source`, whose pictures on the GPU `reader` reads back
    /// for the preview.
    pub(crate) fn new(
        source: Box<dyn VideoSource>,
        reader: Option<PreviewReaderFactory>,
    ) -> (Self, Arc<PreviewSlot>) {
        let slot = Arc::new(PreviewSlot::default());
        (
            Self {
                source,
                slot: Arc::clone(&slot),
                gpu: GpuPreview::new(reader),
            },
            slot,
        )
    }

    /// Shows the slot what the source gave this turn: `None` when it gave
    /// nothing in time.
    fn show(&mut self, frame: Option<&CapturedFrame>) {
        let picture = match frame {
            Some(frame) if frame.frame.surface.kind().in_memory() => {
                self.slot.publish(frame);
                return;
            }
            Some(frame) => {
                let picture = self.gpu.offer(&frame.frame, frame.capture_us);
                if self.gpu.given_up() {
                    // The window shows such a stream without a picture,
                    // and says why.
                    self.slot.publish(frame);
                }
                picture
            }
            None => self.gpu.poll(),
        };
        if let Some(picture) = picture
            && !self.gpu.given_up()
        {
            self.slot.keep(picture);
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
        self.source.start(request)
    }

    fn next_frame(&mut self, timeout: Duration) -> Result<Option<CapturedFrame>, SourceError> {
        let frame = self.source.next_frame(timeout)?;
        if let Some(frame) = &frame {
            self.slot.note_size(frame);
        }
        if self.slot.wanted() {
            self.show(frame.as_ref());
        }
        Ok(frame)
    }

    fn set_rate(&mut self, fps: u32) {
        self.source.set_rate(fps);
    }

    fn stop(&mut self) {
        self.source.stop();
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

        // Somebody looks: pictures in memory, at the preview size and rate.
        assert!(slot.latest().is_none());
        turn(&mut tee, 120);
        let picture = slot.latest().expect("a picture");
        let nv12 = picture.frame.as_nv12().expect("in memory, NV12");
        assert_eq!((nv12.width(), nv12.height()), (1280, 720));
        // Two seconds of 60 frames: about 30 pictures, never the 120.
        let stats = slot.stats();
        assert!((25..=31).contains(&stats.read_back), "{stats:?}");
        assert_eq!(slot.generation(), stats.read_back);
        assert!(!stats.given_up && stats.failures == 0);
        assert_eq!(asked.lock().expect("not poisoned").made, 1);
        // The picture carries the time and the timestamp of its capture.
        assert_eq!(picture.capture_us, picture.frame.timestamp * 16_667);

        // The share ends: the slot empties.
        tee.stop();
        assert!(slot.latest().is_none());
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
