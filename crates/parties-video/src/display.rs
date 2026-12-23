//! What a receive pipeline hands the window.
//!
//! A [`DisplayFrame`] is one decoded picture with its place in the stream.
//! Its pixels are whatever the decoder produced, never copied
//! (`02-target-architecture.md` section 10, "Decoder output to the
//! screen"): planes in system memory from the software decoders, a shared
//! texture on the graphics card from the hardware decoders on the card that
//! draws, a pixel buffer on Apple platforms ([`parties_encdec::Surface`]).
//! The frame is shared as an [`Arc`]: the renderer keeps the picture it
//! draws, or its lease, for as long as the card reads it, and the texture
//! goes back to the decoder then.
//!
//! Two ways out of a pipeline:
//!
//! - [`LatestFrame`]: the slot a renderer reads on each draw. Reading never
//!   waits for the pipeline beyond an [`Arc`] clone under a lock that the
//!   pipeline holds for a pointer swap. Once the slot has a reader, a
//!   picture replaced before it was read is counted
//!   ([`ReceiveDrop::PictureSuperseded`]); before that, nothing watches it.
//!   A reader that has seen the newest picture waits for the next one
//!   ([`LatestFrame::poll_newer`]) instead of looking again and again.
//!   A reader that cannot draw the pictures where they are says so there
//!   ([`LatestFrame::ask_anew`]).
//! - [`PictureQueue`]: every picture, in order, for a consumer that wants
//!   all of them (tests, a recorder); bounded, oldest out first.
//!
//! # Colour
//!
//! The decoders output BT.709 limited range for what the encoders of
//! Parties produce (NVENC converts with BT.709: `08-client-design.md`
//! section 5.4); whatever turns a picture into RGB uses that matrix.

use core::task::{Context, Poll};
use std::collections::VecDeque;
use std::sync::atomic::{AtomicU8, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use parties_encdec::{GpuFrame, I420Frame, Surface};
use parties_proto::ids::TrackId;

use crate::limits::MAX_PICTURE_QUEUE;
use crate::stats::ReceiveDrop;
use crate::sync::lock;
use crate::waiting_reader::WaitingReader;

/// One decoded picture, ready to be shown.
#[derive(Debug)]
pub struct DisplayFrame {
    /// The track it belongs to.
    pub track: TrackId,
    /// The sequence number of the frame it was decoded from.
    pub frame_seq: u32,
    /// The capture time the sender stamped, in its milliseconds (wraps).
    pub capture_ts_ms: u32,
    /// Whether it was decoded from a keyframe.
    pub keyframe: bool,
    /// The time the picture is meant to be shown from, on
    /// [`crate::clock`]: when the playout clock released its frame, or,
    /// for a stream that keeps time with its sound, the moment its sound
    /// is played as far as the pipeline could hold the picture for it.
    pub due_us: i64,
    /// When the picture was put into the slot, on [`crate::clock`]: when
    /// the decoder produced it, or [`due_us`](Self::due_us) for a picture
    /// that was decoded ahead of its sound and waited for it.
    pub decoded_at_us: i64,
    /// When the sound captured with the picture is handed to the output
    /// device, on [`crate::clock`], for a stream that keeps time with its
    /// sound ([`crate::receive::sound_sync`]). `None`: the picture was
    /// timed by the stream alone.
    pub sound_at_us: Option<i64>,
    /// The picture.
    pub picture: GpuFrame,
}

impl DisplayFrame {
    /// The visible width.
    #[must_use]
    pub const fn width(&self) -> u32 {
        self.picture.width
    }

    /// The visible height.
    #[must_use]
    pub const fn height(&self) -> u32 {
        self.picture.height
    }

    /// The planes, when the picture is in system memory.
    #[must_use]
    pub const fn planes(&self) -> Option<&I420Frame> {
        self.picture.as_i420()
    }

    /// Where the pixels live.
    #[must_use]
    pub const fn surface(&self) -> &Surface {
        &self.picture.surface
    }
}

/// What a reader of [`LatestFrame`] asks a new decoder for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Anew {
    /// Pictures on the card that draws now: those of the present decoder
    /// are on another one.
    OnThisCard = 1,
    /// Pictures in memory, for the rest of the stream: those on the card
    /// are not drawn at all.
    InMemory = 2,
}

/// The latest picture of one stream. See the [module documentation](self).
#[derive(Debug, Default)]
pub struct LatestFrame {
    slot: Mutex<Latest>,
    /// Pictures published, the first included.
    generation: AtomicU64,
    /// The reader that waits for the next picture.
    waiting: WaitingReader,
    /// The [`Anew`] that was asked for and not seen yet; 0 for none.
    anew: AtomicU8,
}

#[derive(Debug, Default)]
struct Latest {
    frame: Option<Arc<DisplayFrame>>,
    /// Whether anyone read the frame in the slot.
    read: bool,
    /// Whether anyone ever read the slot: a slot without a reader misses
    /// nothing.
    has_reader: bool,
}

impl LatestFrame {
    /// An empty slot.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// The newest picture, if there is one. Marks it read.
    #[must_use]
    pub fn latest(&self) -> Option<Arc<DisplayFrame>> {
        let mut slot = lock(&self.slot);
        slot.read = true;
        slot.has_reader = true;
        slot.frame.clone()
    }

    /// The newest picture if it is newer than generation `seen`, with its
    /// generation. A renderer that keeps the generation it drew uploads
    /// each picture once.
    #[must_use]
    pub fn newer_than(&self, seen: u64) -> Option<(u64, Arc<DisplayFrame>)> {
        let mut slot = lock(&self.slot);
        slot.has_reader = true;
        let generation = self.generation.load(Ordering::Acquire);
        if generation <= seen {
            return None;
        }
        slot.read = true;
        slot.frame.clone().map(|frame| (generation, frame))
    }

    /// Waits for a picture that is newer than generation `seen`: ready when
    /// [`newer_than`](Self::newer_than) would return one, and otherwise the
    /// reader of `context` is woken by the next picture. One reader waits
    /// on a slot: the last one that asked.
    pub fn poll_newer(&self, seen: u64, context: &Context<'_>) -> Poll<()> {
        self.waiting.poll(context, || {
            // An empty slot is waited on whatever its generation: its
            // stream stopped after the last picture.
            let slot = lock(&self.slot);
            slot.frame.is_some() && self.generation.load(Ordering::Acquire) > seen
        })
    }

    /// How many pictures were published.
    #[must_use]
    pub fn generation(&self) -> u64 {
        self.generation.load(Ordering::Acquire)
    }

    /// Asks the pipeline for a new decoder. The present one goes on until a
    /// keyframe comes, which is asked for.
    pub fn ask_anew(&self, anew: Anew) {
        // Memory is the stronger wish: it is never taken back by the other.
        self.anew.fetch_max(anew as u8, Ordering::AcqRel);
    }

    /// What was asked for since the last call.
    pub(crate) fn take_anew(&self) -> Option<Anew> {
        match self.anew.swap(0, Ordering::AcqRel) {
            0 => None,
            1 => Some(Anew::OnThisCard),
            _ => Some(Anew::InMemory),
        }
    }

    /// Publishes a picture. Returns whether the one it replaced was never
    /// read by the slot's reader.
    pub(crate) fn publish(&self, frame: Arc<DisplayFrame>) -> bool {
        let unread = {
            let mut slot = lock(&self.slot);
            let unread = slot.has_reader && slot.frame.is_some() && !slot.read;
            slot.frame = Some(frame);
            slot.read = false;
            self.generation.fetch_add(1, Ordering::AcqRel);
            unread
        };
        self.waiting.wake();
        unread
    }

    /// Empties the slot: the stream stopped.
    pub(crate) fn clear(&self) {
        let mut slot = lock(&self.slot);
        slot.frame = None;
        slot.read = true;
    }
}

/// Every picture of one stream, in order, bounded. See the
/// [module documentation](self).
#[derive(Debug)]
pub struct PictureQueue {
    queue: Mutex<VecDeque<Arc<DisplayFrame>>>,
    capacity: usize,
}

impl PictureQueue {
    /// A queue of at most `capacity` pictures (clamped to
    /// [`MAX_PICTURE_QUEUE`]). The storage is reserved now.
    #[must_use]
    pub fn new(capacity: usize) -> Self {
        let capacity = capacity.min(MAX_PICTURE_QUEUE);
        Self {
            queue: Mutex::new(VecDeque::with_capacity(capacity)),
            capacity,
        }
    }

    /// The bound.
    #[must_use]
    pub const fn capacity(&self) -> usize {
        self.capacity
    }

    /// The oldest picture, if any.
    #[must_use]
    pub fn pop(&self) -> Option<Arc<DisplayFrame>> {
        lock(&self.queue).pop_front()
    }

    /// Every picture queued now, oldest first.
    #[must_use]
    pub fn drain(&self) -> Vec<Arc<DisplayFrame>> {
        lock(&self.queue).drain(..).collect()
    }

    /// Queues a picture. Returns the drop it caused, if it pushed the
    /// oldest out.
    pub(crate) fn push(&self, frame: Arc<DisplayFrame>) -> Option<ReceiveDrop> {
        if self.capacity == 0 {
            return None;
        }
        let mut queue = lock(&self.queue);
        let dropped = if queue.len() >= self.capacity {
            queue.pop_front();
            Some(ReceiveDrop::PictureQueueFull)
        } else {
            None
        };
        queue.push_back(frame);
        dropped
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::waiting_slot::{WaitedSlot, check_waiting};
    use parties_proto::ids::TrackId;

    fn frame(seq: u32) -> Arc<DisplayFrame> {
        let picture = crate::source::synthetic::render(seq, 128, 64).unwrap();
        Arc::new(DisplayFrame {
            track: TrackId(1),
            frame_seq: seq,
            capture_ts_ms: 0,
            keyframe: false,
            due_us: 0,
            decoded_at_us: 0,
            sound_at_us: None,
            picture: parties_encdec::GpuFrame::from_i420(picture, 0),
        })
    }

    #[test]
    fn the_latest_slot_shares_and_counts_unread_pictures() {
        let latest = LatestFrame::new();
        assert!(!latest.publish(frame(0)));
        assert!(!latest.publish(frame(1)), "no reader yet: nothing missed");
        assert_eq!(latest.latest().unwrap().frame_seq, 1);
        assert!(!latest.publish(frame(1)));
        assert!(latest.publish(frame(2)), "1 was never read");
        let shown = latest.latest().unwrap();
        assert_eq!(shown.frame_seq, 2);
        assert!(!latest.publish(frame(3)), "2 was read");
        assert_eq!(latest.generation(), 5);
        let (generation, newest) = latest.newer_than(4).unwrap();
        assert_eq!((generation, newest.frame_seq), (5, 3));
        assert!(latest.newer_than(5).is_none());
        // Shared, not copied: the renderer's handle is the slot's picture.
        let again = latest.latest().unwrap();
        assert!(Arc::ptr_eq(&newest, &again));
        assert_eq!(latest.take_anew(), None);
        latest.ask_anew(Anew::InMemory);
        latest.ask_anew(Anew::OnThisCard);
        assert_eq!(latest.take_anew(), Some(Anew::InMemory));
        assert_eq!(latest.take_anew(), None);
        latest.clear();
        assert!(latest.latest().is_none());
        assert_eq!(shown.frame_seq, 2, "a reader's picture outlives the slot");
    }

    impl WaitedSlot for LatestFrame {
        fn publish(&self) {
            Self::publish(self, frame(0));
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
    fn a_reader_waits_on_the_latest_slot_for_the_next_picture() {
        check_waiting(LatestFrame::new);
    }

    #[test]
    fn the_picture_queue_is_bounded_and_drops_the_oldest() {
        let queue = PictureQueue::new(2);
        assert_eq!(queue.push(frame(1)), None);
        assert_eq!(queue.push(frame(2)), None);
        assert_eq!(queue.push(frame(3)), Some(ReceiveDrop::PictureQueueFull));
        let seqs: Vec<u32> = queue.drain().iter().map(|f| f.frame_seq).collect();
        assert_eq!(seqs, [2, 3]);
        assert!(queue.pop().is_none());

        let none = PictureQueue::new(0);
        assert_eq!(none.push(frame(1)), None);
        assert!(none.pop().is_none());
        assert_eq!(PictureQueue::new(usize::MAX).capacity(), MAX_PICTURE_QUEUE);
    }
}
