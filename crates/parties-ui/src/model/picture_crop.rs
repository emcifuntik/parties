//! Fitting a chosen picture into the round frame of an avatar.

use super::Picture;

/// The "Adjust your picture" dialog: a picture the user chose, and which
/// square of it becomes their avatar.
#[derive(Clone, Debug, PartialEq)]
pub struct PictureCrop {
    /// The file the user chose.
    pub source: Picture,
    /// The size of the picture in pixels.
    pub width: u32,
    pub height: u32,
    /// How far the picture is zoomed in, in percent: at 100 the short side
    /// of the picture fills the frame. The slider of the dialog holds it.
    pub zoom: i32,
    /// The middle of the frame in the picture, as fractions of its width
    /// and height. Dragging the picture moves it.
    pub center: (f32, f32),
    /// The square becomes the picture of the party in view, not the
    /// user's own.
    pub for_party: bool,
}

/// The square of a picture that is kept, in pixels of the picture.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CropRegion {
    pub x: f32,
    pub y: f32,
    pub side: f32,
}

impl PictureCrop {
    pub const ZOOM_MIN: i32 = 100;
    pub const ZOOM_MAX: i32 = 400;
    /// What a press on the minus or the plus next to the slider changes.
    pub const ZOOM_STEP: i32 = 20;
    /// The side of the picture that is stored, in pixels.
    pub const SAVED_SIDE: u32 = 256;

    /// The whole short side of `source`, around its middle.
    pub fn new(source: Picture, (width, height): (u32, u32)) -> Self {
        Self {
            source,
            // A picture without a size cannot be shown; one pixel keeps the
            // arithmetic below finite.
            width: width.max(1),
            height: height.max(1),
            zoom: Self::ZOOM_MIN,
            center: (0.5, 0.5),
            for_party: false,
        }
    }

    /// The same dialog for the picture of the party in view (`true`), or
    /// for the user's own.
    #[must_use]
    pub const fn for_party(mut self, for_party: bool) -> Self {
        self.for_party = for_party;
        self
    }

    /// The same picture at `zoom` around `center`, both brought into what
    /// the picture allows: the frame never leaves the picture.
    pub fn at(mut self, zoom: i32, center: (f32, f32)) -> Self {
        self.zoom = zoom.clamp(Self::ZOOM_MIN, Self::ZOOM_MAX);
        let side = self.side();
        let clamp = |at: f32, length: u32| {
            let half = side / 2.0 / length as f32;
            // A value that is not a number is nowhere: the middle.
            if at.is_finite() {
                at.clamp(half, 1.0 - half)
            } else {
                0.5
            }
        };
        self.center = (clamp(center.0, self.width), clamp(center.1, self.height));
        self
    }

    /// The side of the kept square, in pixels of the picture.
    pub fn side(&self) -> f32 {
        self.width.min(self.height) as f32 * Self::ZOOM_MIN as f32 / self.zoom as f32
    }

    /// The kept square.
    pub fn region(&self) -> CropRegion {
        let side = self.side();
        CropRegion {
            x: self.center.0 * self.width as f32 - side / 2.0,
            y: self.center.1 * self.height as f32 - side / 2.0,
            side,
        }
    }

    /// Where the middle is after the pointer dragged the picture by `dx`
    /// and `dy` on a screen where the frame is `frame` wide. The picture
    /// follows the pointer, so the frame moves the other way over it.
    pub fn dragged(&self, (dx, dy): (f32, f32), frame: f32) -> (f32, f32) {
        if frame <= 0.0 {
            return self.center;
        }
        let per_pixel = self.side() / frame;
        let moved = (
            self.center.0 - dx * per_pixel / self.width as f32,
            self.center.1 - dy * per_pixel / self.height as f32,
        );
        self.clone().at(self.zoom, moved).center
    }

    /// Whether anything was adjusted: the reset button has something to
    /// undo.
    pub fn adjusted(&self) -> bool {
        *self != Self::new(self.source.clone(), (self.width, self.height))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn crop(width: u32, height: u32) -> PictureCrop {
        PictureCrop::new(Picture::from_bytes(vec![1, 2, 3]), (width, height))
    }

    fn close(a: f32, b: f32) -> bool {
        (a - b).abs() < 0.001
    }

    #[test]
    fn a_new_crop_keeps_the_short_side_around_the_middle() {
        let wide = crop(600, 400);
        assert_eq!(
            wide.region(),
            CropRegion {
                x: 100.0,
                y: 0.0,
                side: 400.0
            }
        );
        assert!(!wide.adjusted());

        let tall = crop(300, 900).region();
        assert_eq!((tall.x, tall.y, tall.side), (0.0, 300.0, 300.0));
    }

    #[test]
    fn zooming_in_keeps_a_smaller_square_around_the_same_middle() {
        let zoomed = crop(600, 400).at(200, (0.5, 0.5));
        let region = zoomed.region();
        assert_eq!((region.x, region.y, region.side), (200.0, 100.0, 200.0));
        assert!(zoomed.adjusted());
    }

    #[test]
    fn the_zoom_stays_in_its_range() {
        assert_eq!(
            crop(600, 400).at(50, (0.5, 0.5)).zoom,
            PictureCrop::ZOOM_MIN
        );
        assert_eq!(
            crop(600, 400).at(4000, (0.5, 0.5)).zoom,
            PictureCrop::ZOOM_MAX
        );
    }

    #[test]
    fn the_frame_never_leaves_the_picture() {
        // Unzoomed, the short side has no room at all, the long side has
        // half the difference each way.
        let moved = crop(600, 400).at(100, (0.0, 0.0));
        let region = moved.region();
        assert!(close(region.x, 0.0) && close(region.y, 0.0));
        let moved = crop(600, 400).at(100, (1.0, 1.0));
        let region = moved.region();
        assert!(close(region.x, 200.0) && close(region.y, 0.0));

        // Zooming out pulls a frame at the edge back in.
        let corner = crop(600, 400).at(400, (1.0, 1.0));
        assert!(close(corner.region().x + corner.region().side, 600.0));
        let out = corner.clone().at(100, corner.center);
        assert!(close(out.region().x + out.region().side, 600.0));
        assert!(close(out.region().y, 0.0));

        // Nonsense is the middle.
        let nowhere = crop(600, 400).at(200, (f32::NAN, f32::INFINITY));
        assert_eq!(nowhere.center, (0.5, 0.5));
    }

    #[test]
    fn dragging_moves_the_picture_with_the_pointer() {
        // 400 pixels of picture in a frame 320 wide, zoomed in twice:
        // 200 / 320 pixels of picture for each pixel of screen.
        let zoomed = crop(600, 400).at(200, (0.5, 0.5));
        let center = zoomed.dragged((32.0, -16.0), 320.0);
        assert!(close(center.0, 0.5 - 20.0 / 600.0));
        assert!(close(center.1, 0.5 + 10.0 / 400.0));

        // The edge of the picture stops it.
        let center = zoomed.dragged((10_000.0, 10_000.0), 320.0);
        let stopped = zoomed.clone().at(200, center).region();
        assert!(close(stopped.x, 0.0) && close(stopped.y, 0.0));

        // A frame of no size moves nothing.
        assert_eq!(zoomed.dragged((5.0, 5.0), 0.0), zoomed.center);
    }

    #[test]
    fn a_picture_without_a_size_is_one_pixel() {
        let empty = crop(0, 0);
        assert_eq!((empty.width, empty.height), (1, 1));
        assert!(empty.region().side.is_finite());
    }
}
