//! How the window is given the live pictures: the surfaces they are drawn
//! into, that a new picture was drawn into one, and how many were.
//!
//! None of it takes a turn of the driver. A host that applies on its own thread
//! ([`ApplyOn::Pump`]) is given all of it there.

use std::sync::atomic::Ordering;

use lurq::images::ImageData;

use super::super::ApplyOn;
use super::super::video::{PictureCounters, Surface};
use super::{Shared, lock};
use crate::view_model::{ShellModel, StreamSurface};

impl Shared {
    /// Gives the window the live pictures there are now.
    pub(super) fn show_surfaces(&self, model: &ShellModel, surfaces: Vec<StreamSurface>) {
        if self.options.apply == ApplyOn::Driver {
            model.set_stream_surfaces(surfaces);
        } else {
            *lock(&self.surfaces) = Some(surfaces);
            self.unapplied.store(true, Ordering::Release);
            self.wake_host();
        }
    }

    /// Says that `count` new pictures are in the surfaces, which the window
    /// of a popped-out stream is drawn again for
    /// ([`ShellModel::announce_pictures`]). Nothing of the state changed:
    /// a host that applies on its own thread is owed no turn for it.
    pub(super) fn announce_pictures(&self, model: &ShellModel, count: u64) {
        if self.options.apply == ApplyOn::Driver {
            model.announce_pictures(count);
        } else {
            self.pictures_unannounced
                .fetch_add(count, Ordering::Release);
            self.wake_host();
        }
    }

    /// Gives the window the picture of the camera preview, or takes it
    /// away.
    pub(super) fn show_preview(&self, model: &ShellModel, picture: Option<ImageData>) {
        if self.options.apply == ApplyOn::Driver {
            model.set_camera_preview_surface(picture);
        } else {
            *lock(&self.preview_surface) = Some(picture);
            self.unapplied.store(true, Ordering::Release);
            self.wake_host();
        }
    }

    fn wake_host(&self) {
        if let Some(wake) = &self.options.wake {
            wake();
        }
    }

    /// The surfaces and the pictures the driver left for the window's
    /// thread.
    pub(super) fn pump_surfaces(&self, model: &ShellModel) {
        // Taken before the surfaces and said after them: what is announced
        // is in the surfaces the window has by then.
        let announced = self.pictures_unannounced.swap(0, Ordering::AcqRel);
        if let Some(surfaces) = lock(&self.surfaces).take() {
            model.set_stream_surfaces(surfaces);
        }
        if announced > 0 {
            model.announce_pictures(announced);
        }
        if let Some(picture) = lock(&self.preview_surface).take() {
            model.set_camera_preview_surface(picture);
        }
    }

    /// Counts a picture `surface` has just drawn.
    pub(super) fn count_picture(&self, surface: &Surface) {
        let counter = if surface.on_card() {
            &self.pictures_on_card
        } else {
            &self.pictures_copied
        };
        counter.fetch_add(1, Ordering::Relaxed);
    }

    /// What became of the pictures of the streams on show so far.
    pub(in crate::live) fn picture_counters(&self) -> PictureCounters {
        PictureCounters {
            copied: self.pictures_copied.load(Ordering::Relaxed),
            on_card: self.pictures_on_card.load(Ordering::Relaxed),
            undrawable: self.pictures_undrawable.load(Ordering::Relaxed),
        }
    }
}
