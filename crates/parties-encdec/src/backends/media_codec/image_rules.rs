//! What holds for the images a codec renders its pictures into, on every
//! system: how many of them are out at once, when they are given up, and
//! where the picture is in one.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use crate::frame::I420Frame;
use crate::limits::HARDWARE_BUFFER_IMAGES;

/// How many images of one reader are out: with the pictures that are alive.
/// A codec is told to render a picture only once a [`Slot`] was taken for it:
/// the reader hands out no more than [`HARDWARE_BUFFER_IMAGES`], and what it
/// cannot hand out would stay in it.
#[derive(Debug, Default)]
pub struct Slots {
    out: AtomicUsize,
}

impl Slots {
    /// A place for one more image; `None` when every image is out.
    #[must_use]
    pub fn take(self: &Arc<Self>) -> Option<Slot> {
        let one_more = |out: usize| (out < HARDWARE_BUFFER_IMAGES).then_some(out + 1);
        self.out
            .fetch_update(Ordering::AcqRel, Ordering::Acquire, one_more)
            .ok()?;
        Some(Slot(Arc::clone(self)))
    }

    /// How many are out now.
    #[must_use]
    pub fn out(&self) -> usize {
        self.out.load(Ordering::Acquire)
    }
}

/// The place of one image, free again when this is dropped.
#[derive(Debug)]
pub struct Slot(Arc<Slots>);

impl Drop for Slot {
    fn drop(&mut self) {
        self.0.out.fetch_sub(1, Ordering::AcqRel);
    }
}

/// How many pictures in a row are rendered without an image coming before
/// the images are given up. One may be late once; three are a reader the
/// codec does not work with.
const MAX_IMAGES_MISSED: u32 = 3;

/// How many pictures in a row were rendered and did not come.
#[derive(Debug, Default)]
pub struct MissedImages(u32);

impl MissedImages {
    /// Notes whether the image of a picture came. `true` when too many in a
    /// row did not.
    #[must_use]
    pub const fn gives_up(&mut self, came: bool) -> bool {
        self.0 = if came { 0 } else { self.0 + 1 };
        self.0 >= MAX_IMAGES_MISSED
    }
}

/// The part of an image that is the picture, as the system says it: the last
/// column and the last row do not belong to it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ImageCrop {
    /// The first column.
    pub left: i32,
    /// The first row.
    pub top: i32,
    /// The column after the last.
    pub right: i32,
    /// The row after the last.
    pub bottom: i32,
}

/// Where the picture is in its buffer, in pixels.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VisiblePart {
    /// The first column.
    pub x: u32,
    /// The first row.
    pub y: u32,
    /// The width of the picture.
    pub width: u32,
    /// The height of the picture.
    pub height: u32,
}

/// The first and the number of the pixels from `from` to `to`, when they are
/// within `len`.
fn within(from: i32, to: i32, len: u32) -> Option<(u32, u32)> {
    let (from, to) = (u32::try_from(from).ok()?, u32::try_from(to).ok()?);
    (to <= len).then_some((from, to.checked_sub(from)?))
}

/// Where the picture is in a buffer of `size`. All of it when nobody said
/// more: the system has an empty `crop` then. `None` when `crop` reaches out
/// of the buffer, or the picture has a size this crate has none of.
#[must_use]
pub fn visible_part(crop: ImageCrop, size: (u32, u32)) -> Option<VisiblePart> {
    let ((x, width), (y, height)) = if crop == ImageCrop::default() {
        ((0, size.0), (0, size.1))
    } else {
        (
            within(crop.left, crop.right, size.0)?,
            within(crop.top, crop.bottom, size.1)?,
        )
    };
    I420Frame::check_size(width, height).ok()?;
    Some(VisiblePart {
        x,
        y,
        width,
        height,
    })
}
