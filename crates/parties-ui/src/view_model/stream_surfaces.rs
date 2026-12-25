//! The live pictures of the streams on show: where each is drawn, and that a
//! new one was drawn. Not part of the state: a frame is not state.

use lurq::{core::Signal, images::ImageData};

use super::{ShellModel, set_if_changed};
use crate::model::{StreamSource, UserId};

/// Where the live picture of one stream is drawn: a picture of the toolkit
/// whose pixels its owner replaces in place, frame by frame; the view model
/// hears of a frame only that there is one
/// ([`ShellModel::announce_pictures`]). The views know a stream by who
/// shares it and what it is.
#[derive(Clone)]
pub struct StreamSurface {
    /// Who shares the stream.
    pub owner: UserId,
    /// A screen or a camera.
    pub source: StreamSource,
    /// The picture. Two surfaces with the same picture are the same.
    pub image: ImageData,
}

impl PartialEq for StreamSurface {
    fn eq(&self, other: &Self) -> bool {
        self.owner == other.owner
            && self.source == other.source
            && self.image.id() == other.image.id()
    }
}

impl std::fmt::Debug for StreamSurface {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("StreamSurface")
            .field("owner", &self.owner)
            .field("source", &self.source)
            .field("size", &(self.image.width(), self.image.height()))
            .finish_non_exhaustive()
    }
}

/// What the view model holds of the live pictures.
pub(super) struct StreamPictures {
    surfaces: Signal<Vec<StreamSurface>>,
    /// Counts the pictures drawn into the surfaces.
    drawn: Signal<u64>,
}

impl StreamPictures {
    pub(super) fn new() -> Self {
        Self {
            surfaces: Signal::new(Vec::new()),
            drawn: Signal::new(0),
        }
    }
}

impl ShellModel {
    /// The live pictures of the streams on show, by themselves.
    ///
    /// A surface is not part of the state: its pixels change with every
    /// frame of its stream, in place. This is written when a stream comes
    /// on show or leaves, and when the size of its picture changes, which
    /// makes a new picture; the views that draw a stream are drawn again
    /// then, and only then. May be called from any thread.
    pub fn set_stream_surfaces(&self, surfaces: Vec<StreamSurface>) {
        set_if_changed(&self.inner.stream_pictures.surfaces, surfaces);
    }

    /// The live picture of a stream, when it has one. A view that reads it
    /// is drawn again when the surfaces change.
    pub fn stream_surface(&self, owner: UserId, source: StreamSource) -> Option<ImageData> {
        self.inner.stream_pictures.surfaces.with(|surfaces| {
            surfaces
                .iter()
                .find(|surface| surface.owner == owner && surface.source == source)
                .map(|surface| surface.image.clone())
        })
    }

    /// The live pictures there are, as an owner of the state or a test
    /// reads them: nothing follows this read.
    pub fn stream_surfaces(&self) -> Vec<StreamSurface> {
        self.inner.stream_pictures.surfaces.get_untracked()
    }

    /// Says that `count` new pictures were drawn into the surfaces. The
    /// owner of the surfaces calls it after the pictures are in them, never
    /// before: the frame that follows has to find them. May be called from
    /// any thread.
    ///
    /// It is there for the window of a popped-out stream. lurq 0.87.0 draws
    /// its main window again for a new picture by itself, and a second
    /// window only when something of its tree changed. It can go when lurq
    /// draws both alike.
    pub fn announce_pictures(&self, count: u64) {
        let drawn = &self.inner.stream_pictures.drawn;
        drawn.update(|drawn| *drawn = drawn.wrapping_add(count));
    }

    /// How many pictures were drawn into the surfaces so far, as a test
    /// reads it: nothing follows this read.
    pub fn pictures_drawn(&self) -> u64 {
        self.inner.stream_pictures.drawn.get_untracked()
    }

    /// The count of [`Self::pictures_drawn`], to be followed. Only the
    /// picture in the window of a popped-out stream does: in the main
    /// window it would be a second reason to draw next to the toolkit's
    /// own, and cost frames.
    pub(crate) fn pictures_drawn_signal(&self) -> Signal<u64> {
        self.inner.stream_pictures.drawn.clone()
    }
}
