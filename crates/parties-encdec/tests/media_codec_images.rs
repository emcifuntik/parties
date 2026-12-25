//! What the MediaCodec backend decides about the images its pictures are
//! rendered into, without a phone.

use std::sync::Arc;

use parties_encdec::backends::media_codec::image_rules::{
    ImageCrop, MissedImages, Slots, VisiblePart, visible_part,
};
use parties_encdec::limits::{HARDWARE_BUFFER_IMAGES, MAX_FRAME_DIMENSION};

const fn crop(left: i32, top: i32, right: i32, bottom: i32) -> ImageCrop {
    ImageCrop {
        left,
        top,
        right,
        bottom,
    }
}

const fn part(x: u32, y: u32, width: u32, height: u32) -> Option<VisiblePart> {
    Some(VisiblePart {
        x,
        y,
        width,
        height,
    })
}

#[test]
fn no_more_images_are_out_than_a_reader_has() {
    let slots = Arc::<Slots>::default();
    let mut held: Vec<_> = (0..HARDWARE_BUFFER_IMAGES)
        .map(|_| slots.take().expect("a free image"))
        .collect();
    assert!(slots.take().is_none(), "one more than there are");
    assert_eq!(slots.out(), HARDWARE_BUFFER_IMAGES);
    // A refusal took nothing: one that comes back is one that is free.
    held.pop();
    let again = slots.take().expect("the one that came back");
    assert!(slots.take().is_none());
    drop((held, again));
    assert_eq!(slots.out(), 0);
}

/// One late image is no reason to copy every picture of the stream.
#[test]
fn images_are_given_up_after_three_in_a_row_that_did_not_come() {
    let mut missed = MissedImages::default();
    let seen = [false, false, true, false, false, false];
    let given_up = seen.map(|came| missed.gives_up(came));
    assert_eq!(given_up, [false, false, false, false, false, true]);
}

#[test]
fn a_picture_is_where_the_image_says() {
    // The coded picture of 1080 lines has 1088.
    let buffer = (1920, 1088);
    assert_eq!(
        visible_part(crop(0, 0, 1920, 1080), buffer),
        part(0, 0, 1920, 1080)
    );
    assert_eq!(
        visible_part(crop(8, 4, 1288, 724), buffer),
        part(8, 4, 1280, 720)
    );
    // The last column and row of the buffer are within it.
    assert_eq!(
        visible_part(crop(1919, 1087, 1920, 1088), buffer),
        part(1919, 1087, 1, 1)
    );
}

#[test]
fn a_picture_nobody_cropped_fills_its_buffer() {
    assert_eq!(
        visible_part(ImageCrop::default(), (854, 480)),
        part(0, 0, 854, 480)
    );
}

#[test]
fn a_crop_that_is_none_is_refused() {
    for (what, crop, buffer) in [
        ("left of the buffer", crop(-1, 0, 319, 180), (320, 180)),
        ("a column too wide", crop(0, 0, 321, 180), (320, 180)),
        ("a row too high", crop(0, 1, 320, 181), (320, 180)),
        ("no column", crop(10, 0, 10, 180), (320, 180)),
        ("the wrong way round", crop(0, 90, 320, 10), (320, 180)),
        ("a buffer of nothing", ImageCrop::default(), (0, 0)),
        (
            "larger than a frame may be",
            ImageCrop::default(),
            (MAX_FRAME_DIMENSION + 1, 16),
        ),
    ] {
        assert_eq!(visible_part(crop, buffer), None, "{what}");
    }
}
