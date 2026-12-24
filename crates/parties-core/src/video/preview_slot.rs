//! The slot the user's own stream is read from: the newest picture of a
//! share or of a camera preview as it was captured, and the still that was
//! asked for. What puts them there is the tee on the capture
//! ([`PreviewTee`](super::preview::PreviewTee)).

use core::task::{Context, Poll};
use core::time::Duration;
use std::sync::atomic::{AtomicI64, AtomicU8, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use parties_video::clock::now_us;
use parties_video::{CapturedFrame, PreviewStats, WaitingReader};

use super::ShareKind;

/// How long after the last read the slot still keeps pictures. A window
/// that shows the stream reads far more often: for each picture, and
/// several times in this long when none comes, because a slot that was
/// turned off wakes nobody. One that stopped showing it stops reading, and a second later nothing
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

/// What became of the user's own preview of a share
/// ([`VideoDiagnostics::previews`](super::VideoDiagnostics::previews)): for a capture on the GPU, the
/// pictures read back to memory for it, those skipped, and whether it was
/// given up ([`PreviewSlot::stats`]). All zero for a source whose pictures
/// are in memory, and while the preview is not on show.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SharePreview {
    /// The share.
    pub kind: ShareKind,
    /// The counters.
    pub stats: PreviewStats,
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
    /// The reader that waits for the next picture.
    waiting: WaitingReader,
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

    /// Waits for a picture that is newer than generation `seen`: ready when
    /// [`newer_than`](Self::newer_than) would return one, and otherwise the
    /// reader of `context` is woken by the next picture that is kept. One
    /// reader waits on a slot: the last one that asked.
    ///
    /// Asking turns the slot on as a read does, and no longer: a reader
    /// that is to be woken after a pause in the capture reads again within
    /// [`PREVIEW_WANTED_FOR`].
    pub fn poll_newer(&self, seen: u64, context: &Context<'_>) -> Poll<()> {
        self.touch();
        self.waiting.poll(context, || {
            // An empty slot is waited on whatever its generation: its share
            // ended after the last picture.
            self.lock().is_some() && self.generation() > seen
        })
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
    pub(super) fn wanted(&self) -> bool {
        let read_at = self.read_at.load(Ordering::Acquire);
        let wanted_for = i64::try_from(PREVIEW_WANTED_FOR.as_micros()).unwrap_or(i64::MAX);
        read_at != 0 && now_us().saturating_sub(read_at - 1) <= wanted_for
    }

    /// Notes the size of a captured picture, read or not.
    pub(super) fn note_size(&self, frame: &CapturedFrame) {
        self.size.store(
            (u64::from(frame.frame.width) << 32) | u64::from(frame.frame.height),
            Ordering::Release,
        );
    }

    /// A picture was captured: a copy of it is kept.
    pub(super) fn publish(&self, frame: &CapturedFrame) {
        self.keep(frame.clone());
    }

    /// Keeps `frame` as the newest picture.
    pub(super) fn keep(&self, frame: CapturedFrame) {
        let kept = Arc::new(frame);
        {
            let mut slot = self.lock();
            *slot = Some(kept);
            self.generation.fetch_add(1, Ordering::AcqRel);
        }
        self.waiting.wake();
    }

    pub(super) fn set_stats(&self, stats: PreviewStats) {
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
    pub(super) fn still_wanted(&self) -> bool {
        self.still_state.load(Ordering::Acquire) == STILL_ASKED
    }

    /// The still that was asked for was captured.
    pub(super) fn give_still(&self, frame: CapturedFrame) {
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
    pub(super) fn no_still(&self) {
        let _ = self.still_state.compare_exchange(
            STILL_ASKED,
            STILL_UNAVAILABLE,
            Ordering::AcqRel,
            Ordering::Acquire,
        );
    }
}

#[cfg(test)]
#[path = "../../../parties-video/tests/support/waiting_slot.rs"]
mod waiting_slot;

#[cfg(test)]
mod tests {
    use parties_encdec::GpuFrame;
    use parties_video::source::synthetic::render;

    use super::waiting_slot::{WaitedSlot, check_waiting};
    use super::*;

    impl WaitedSlot for PreviewSlot {
        fn publish(&self) {
            let picture = render(0, 128, 64).expect("a picture");
            self.keep(CapturedFrame {
                frame: GpuFrame::from_i420(picture, 0),
                capture_us: 0,
            });
        }

        fn clear(&self) {
            Self::clear(self);
        }

        fn read(&self, seen: u64) -> Option<u64> {
            self.newer_than(seen).map(|(generation, _)| generation)
        }

        fn wait(&self, seen: u64, context: &Context<'_>) -> Poll<()> {
            self.poll_newer(seen, context)
        }
    }

    #[test]
    fn a_reader_waits_on_the_preview_slot_for_the_next_picture() {
        check_waiting(PreviewSlot::default);
    }
}
