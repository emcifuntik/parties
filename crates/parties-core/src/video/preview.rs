//! The user's own stream, as it was captured.
//!
//! A share is previewed from the source, before the encoder and without
//! the network (`docs/rust-rewrite/08-client-design.md` section 5.1:
//! "self-preview shows the captured frame directly"). The C++ client
//! decoded its own encoder's output for it.
//!
//! [`PreviewTee`] sits between the source and the send pipeline and hands
//! every captured picture to a [`PreviewSlot`] on its way through. The
//! slot keeps a picture only once somebody has read it: a share nobody
//! previews pays nothing but the size of each picture, two numbers the
//! diagnostics read ([`PreviewSlot::captured_size`]). A picture in system
//! memory is copied for the slot (the pipeline takes ownership of the one
//! it is given); a picture on the GPU is a reference to its texture.

use core::time::Duration;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use parties_video::{CapturedFrame, SourceError, SourceKind, SourceRequest, VideoSource};

/// The latest captured picture of a share of the user.
///
/// Reading never waits for the capture beyond a pointer clone under a lock
/// the capture holds for a pointer swap. The first read turns the slot on:
/// it returns nothing, and the pictures captured from then on are kept.
#[derive(Debug, Default)]
pub struct PreviewSlot {
    frame: Mutex<Option<Arc<CapturedFrame>>>,
    /// Pictures kept, the first included.
    generation: AtomicU64,
    /// Whether anyone has read the slot.
    wanted: AtomicBool,
    /// The size of the picture that was captured last, the width in the
    /// upper half and the height in the lower; 0 before the first. Kept
    /// whether or not anyone reads the slot: it is two numbers.
    size: AtomicU64,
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
        self.wanted.store(true, Ordering::Release);
        self.lock().clone()
    }

    /// The newest picture if it is newer than generation `seen`, with its
    /// generation.
    #[must_use]
    pub fn newer_than(&self, seen: u64) -> Option<(u64, Arc<CapturedFrame>)> {
        self.wanted.store(true, Ordering::Release);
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

    /// A picture was captured.
    fn publish(&self, frame: &CapturedFrame) {
        self.size.store(
            (u64::from(frame.frame.width) << 32) | u64::from(frame.frame.height),
            Ordering::Release,
        );
        if !self.wanted.load(Ordering::Acquire) {
            return;
        }
        let kept = Arc::new(frame.clone());
        let mut slot = self.lock();
        *slot = Some(kept);
        self.generation.fetch_add(1, Ordering::AcqRel);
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
}

impl PreviewTee {
    pub(crate) fn new(source: Box<dyn VideoSource>) -> (Self, Arc<PreviewSlot>) {
        let slot = Arc::new(PreviewSlot::default());
        (
            Self {
                source,
                slot: Arc::clone(&slot),
            },
            slot,
        )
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
            self.slot.publish(frame);
        }
        Ok(frame)
    }

    fn set_rate(&mut self, fps: u32) {
        self.source.set_rate(fps);
    }

    fn stop(&mut self) {
        self.source.stop();
        self.slot.clear();
    }
}

#[cfg(test)]
mod tests {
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
        let (mut tee, slot) = PreviewTee::new(Box::new(SyntheticSource::new(160, 96, 120)));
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

        // The share ends: the slot is empty.
        tee.stop();
        assert!(slot.latest().is_none());
        assert_eq!(slot.captured_size(), None);
    }
}
