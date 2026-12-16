//! A picture that fills its block: which part of it is drawn.
//!
//! The still of a stream on its tile is never squeezed. It is scaled, the
//! same in both directions, until it covers the whole block, and what then
//! reaches past the block is cut off, the same on both sides: of a picture
//! wider than its block the left and the right, of one higher the top and
//! the bottom. A picture in the shape of its block is drawn whole. A
//! picture smaller than the block is scaled up by the same rule.
//!
//! [`cover`] is that rule as arithmetic, apart from the toolkit. The
//! toolkit draws the still (`Image::cover`), and
//! `tests/stream_previews.rs` holds what it paints to what this function
//! says.

/// A part of a picture, in the pixels of the picture: a rectangle with
/// its left and top edge and its size.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PicturePart {
    /// The left edge.
    pub x: f32,
    /// The top edge.
    pub y: f32,
    /// The width.
    pub width: f32,
    /// The height.
    pub height: f32,
}

impl PicturePart {
    /// The whole of a picture of this size.
    #[must_use]
    pub const fn whole((width, height): (f32, f32)) -> Self {
        Self {
            x: 0.0,
            y: 0.0,
            width,
            height,
        }
    }

    /// The part as fractions of a picture of `size`: its top left and its
    /// bottom right corner, each from (0, 0) at the top left of the
    /// picture to (1, 1) at its bottom right. This is how a renderer
    /// names a part of a texture.
    #[must_use]
    pub fn corners(&self, (width, height): (f32, f32)) -> ([f32; 2], [f32; 2]) {
        if !(width > 0.0 && height > 0.0) {
            return ([0.0, 0.0], [1.0, 1.0]);
        }
        (
            [self.x / width, self.y / height],
            [
                (self.x + self.width) / width,
                (self.y + self.height) / height,
            ],
        )
    }
}

/// The part of a picture of `picture` (width, height) that a block of
/// `block` shows when the picture fills it: the largest part in the
/// proportions of the block, from the middle of the picture. Drawn over
/// the whole block, it is scaled the same in both directions.
///
/// A size that is not a positive number (a block that was not laid out
/// yet, a picture without pixels) gives the whole picture: there is
/// nothing to cut.
#[must_use]
pub fn cover(picture: (f32, f32), block: (f32, f32)) -> PicturePart {
    let (width, height) = picture;
    let (block_width, block_height) = block;
    let positive = |value: f32| value.is_finite() && value > 0.0;
    if !(positive(width) && positive(height) && positive(block_width) && positive(block_height)) {
        return PicturePart::whole(picture);
    }
    // Compared as products: no division, so two shapes that are the same
    // are found to be the same.
    let picture_wider = width * block_height > height * block_width;
    let picture_higher = width * block_height < height * block_width;
    if picture_wider {
        // The whole height shows; the sides are cut off.
        let shown = height * block_width / block_height;
        PicturePart {
            x: (width - shown) / 2.0,
            y: 0.0,
            width: shown,
            height,
        }
    } else if picture_higher {
        // The whole width shows; the top and the bottom are cut off.
        let shown = width * block_height / block_width;
        PicturePart {
            x: 0.0,
            y: (height - shown) / 2.0,
            width,
            height: shown,
        }
    } else {
        PicturePart::whole(picture)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The shapes of a stream: a screen, two wide screens, an old screen,
    /// a square, a phone held upright.
    const PICTURES: [(&str, (f32, f32)); 6] = [
        ("16:9", (640.0, 360.0)),
        ("21:9", (630.0, 270.0)),
        ("32:9", (640.0, 180.0)),
        ("4:3", (480.0, 360.0)),
        ("1:1", (360.0, 360.0)),
        ("9:16", (202.0, 360.0)),
    ];

    /// A tile in the shape of a picture, and a square one.
    const BLOCKS: [(&str, (f32, f32)); 2] = [("16:9", (410.0, 230.625)), ("1:1", (300.0, 300.0))];

    fn close(a: f32, b: f32) -> bool {
        (a - b).abs() <= 0.001 * a.abs().max(b.abs()).max(1.0)
    }

    #[test]
    fn the_part_has_the_shape_of_the_block_and_comes_from_the_middle() {
        for (picture_name, picture) in PICTURES {
            for (block_name, block) in BLOCKS {
                let what = format!("a {picture_name} picture in a {block_name} block");
                let part = cover(picture, block);
                // Inside the picture.
                assert!(part.x >= 0.0 && part.y >= 0.0, "{what}: {part:?}");
                assert!(
                    part.x + part.width <= picture.0 + 0.001
                        && part.y + part.height <= picture.1 + 0.001,
                    "{what}: {part:?}"
                );
                // In the proportions of the block: drawn over the block,
                // no side is stretched.
                assert!(
                    close(part.width * block.1, part.height * block.0),
                    "{what}: {part:?}"
                );
                let (across, down) = (block.0 / part.width, block.1 / part.height);
                assert!(close(across, down), "{what}: scaled {across} by {down}");
                // From the middle: as much is cut off on one side as on
                // the other.
                assert!(
                    close(part.x, picture.0 - part.x - part.width),
                    "{what}: {part:?}"
                );
                assert!(
                    close(part.y, picture.1 - part.y - part.height),
                    "{what}: {part:?}"
                );
                // As much of the picture as the shape allows: one side of
                // it shows whole.
                assert!(
                    close(part.width, picture.0) || close(part.height, picture.1),
                    "{what}: {part:?}"
                );
            }
        }
    }

    #[test]
    fn a_wide_picture_loses_its_sides_and_a_high_one_its_top_and_bottom() {
        // A widescreen preview in a tile of 16:9: the whole height, the
        // middle half of the width.
        let part = cover((640.0, 180.0), (320.0, 180.0));
        assert_eq!(
            part,
            PicturePart {
                x: 160.0,
                y: 0.0,
                width: 320.0,
                height: 180.0
            }
        );
        assert_eq!(part.corners((640.0, 180.0)), ([0.25, 0.0], [0.75, 1.0]));
        // A phone held upright in the same tile: the whole width, a strip
        // from the middle of the height.
        let part = cover((180.0, 320.0), (320.0, 180.0));
        assert_eq!((part.x, part.width), (0.0, 180.0));
        assert!(
            close(part.height, 101.25) && close(part.y, 109.375),
            "{part:?}"
        );
        // The shape of the block: all of the picture.
        assert_eq!(
            cover((640.0, 360.0), (320.0, 180.0)),
            PicturePart::whole((640.0, 360.0))
        );
        assert_eq!(
            PicturePart::whole((640.0, 360.0)).corners((640.0, 360.0)),
            ([0.0, 0.0], [1.0, 1.0])
        );
    }

    #[test]
    fn a_picture_smaller_than_its_block_is_scaled_up_to_fill_it() {
        // 160 by 90 in a block of 640 by 480: the part is smaller than the
        // block in both directions, by the same factor.
        let part = cover((160.0, 90.0), (640.0, 480.0));
        assert_eq!((part.y, part.height), (0.0, 90.0));
        assert!(close(part.width, 120.0) && close(part.x, 20.0), "{part:?}");
        let (across, down) = (640.0 / part.width, 480.0 / part.height);
        assert!(close(across, down) && across > 5.0, "{across} by {down}");
    }

    #[test]
    fn a_size_that_is_none_cuts_nothing() {
        for (picture, block) in [
            ((640.0, 360.0), (0.0, 0.0)),
            ((640.0, 360.0), (-1.0, 200.0)),
            ((640.0, 360.0), (f32::NAN, 200.0)),
            ((640.0, 360.0), (f32::INFINITY, 200.0)),
            ((0.0, 360.0), (300.0, 200.0)),
        ] {
            assert_eq!(cover(picture, block), PicturePart::whole(picture));
        }
        assert_eq!(
            PicturePart::whole((0.0, 0.0)).corners((0.0, 0.0)),
            ([0.0, 0.0], [1.0, 1.0])
        );
    }
}
