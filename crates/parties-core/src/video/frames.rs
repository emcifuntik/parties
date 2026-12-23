//! Where a caller reads the pictures of one stream, whichever kind of slot
//! they are in: [`VideoFrames`].

use core::task::{Context, Poll};
use std::sync::Arc;

use parties_encdec::GpuFrame;
use parties_video::{CapturedFrame, DisplayFrame, LatestFrame};

use super::PreviewSlot;

/// A picture of a stream.
#[derive(Clone, Debug)]
pub enum FramePicture {
    /// Decoded from a stream the user watches.
    Received(Arc<DisplayFrame>),
    /// Captured for a share of the user.
    Captured(Arc<CapturedFrame>),
}

impl FramePicture {
    /// The picture.
    #[must_use]
    pub fn picture(&self) -> &GpuFrame {
        match self {
            Self::Received(frame) => &frame.picture,
            Self::Captured(frame) => &frame.frame,
        }
    }
}

/// Where the pictures of one stream are read: the latest picture of a
/// stream the user watches, or of the user's own share. A renderer reads
/// it on each draw, or waits for the next picture ([`Self::poll_newer`]).
/// Reading never waits for a pipeline: it clones a pointer under a lock
/// that is held for a pointer swap.
#[derive(Clone, Debug)]
pub struct VideoFrames {
    slot: Slot,
}

#[derive(Clone, Debug)]
enum Slot {
    Received(Arc<LatestFrame>),
    Preview(Arc<PreviewSlot>),
}

impl VideoFrames {
    pub(crate) const fn received_from(slot: Arc<LatestFrame>) -> Self {
        Self {
            slot: Slot::Received(slot),
        }
    }

    pub(crate) const fn preview_of(slot: Arc<PreviewSlot>) -> Self {
        Self {
            slot: Slot::Preview(slot),
        }
    }

    /// The slot of a watched stream, as `parties-video` hands it out:
    /// decoded pictures, in the order they are to be shown.
    #[must_use]
    pub const fn received(&self) -> Option<&Arc<LatestFrame>> {
        match &self.slot {
            Slot::Received(slot) => Some(slot),
            Slot::Preview(_) => None,
        }
    }

    /// The slot of the user's own share: pictures as they were captured,
    /// before the encoder and without the network.
    #[must_use]
    pub const fn preview(&self) -> Option<&Arc<PreviewSlot>> {
        match &self.slot {
            Slot::Preview(slot) => Some(slot),
            Slot::Received(_) => None,
        }
    }

    /// The newest picture, if there is one.
    #[must_use]
    pub fn latest(&self) -> Option<FramePicture> {
        match &self.slot {
            Slot::Received(slot) => slot.latest().map(FramePicture::Received),
            Slot::Preview(slot) => slot.latest().map(FramePicture::Captured),
        }
    }

    /// The newest picture if it is newer than generation `seen`, with its
    /// generation: a renderer that keeps the generation it drew uploads
    /// each picture once.
    #[must_use]
    pub fn newer_than(&self, seen: u64) -> Option<(u64, FramePicture)> {
        match &self.slot {
            Slot::Received(slot) => slot
                .newer_than(seen)
                .map(|(generation, frame)| (generation, FramePicture::Received(frame))),
            Slot::Preview(slot) => slot
                .newer_than(seen)
                .map(|(generation, frame)| (generation, FramePicture::Captured(frame))),
        }
    }

    /// Waits for a picture that is newer than generation `seen`: ready when
    /// [`newer_than`](Self::newer_than) would return one, and otherwise the
    /// reader of `context` is woken by the next picture. One reader waits on
    /// the pictures of a stream: the last one that asked, of all clones.
    ///
    /// Waiting for the user's own share turns its slot on as reading does,
    /// and no longer: such a reader reads again at least once a second
    /// ([`PreviewSlot::poll_newer`]).
    pub fn poll_newer(&self, seen: u64, context: &Context<'_>) -> Poll<()> {
        match &self.slot {
            Slot::Received(slot) => slot.poll_newer(seen, context),
            Slot::Preview(slot) => slot.poll_newer(seen, context),
        }
    }

    /// How many pictures the slot was given.
    #[must_use]
    pub fn generation(&self) -> u64 {
        match &self.slot {
            Slot::Received(slot) => slot.generation(),
            Slot::Preview(slot) => slot.generation(),
        }
    }
}
