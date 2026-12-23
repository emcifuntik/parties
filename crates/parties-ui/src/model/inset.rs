//! The camera of a member whose screen is on show: a small picture in a
//! corner of the stream's area, which the user can drag to another corner,
//! hide and bring back.
//!
//! The arithmetic of the drag is here and needs no window
//! ([`InsetFrame`]): where the picture rests in a corner, how far a drag
//! may take it, and which corner it goes to when it is let go.

/// A corner of the stream's area.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Corner {
    TopLeft,
    TopRight,
    BottomLeft,
    /// Where the picture is until the user moves it.
    #[default]
    BottomRight,
}

impl Corner {
    pub const ALL: [Self; 4] = [
        Self::TopLeft,
        Self::TopRight,
        Self::BottomLeft,
        Self::BottomRight,
    ];

    /// Whether the corner is on the left edge.
    pub const fn is_left(self) -> bool {
        matches!(self, Self::TopLeft | Self::BottomLeft)
    }

    /// Whether the corner is on the top edge.
    pub const fn is_top(self) -> bool {
        matches!(self, Self::TopLeft | Self::TopRight)
    }

    /// The corner that lies `right` and `down` of this one, one step being
    /// 1 as the arrow keys count: this one where there is none further.
    #[must_use]
    pub fn beside(self, (right, down): (f32, f32)) -> Self {
        let left = if right == 0.0 {
            self.is_left()
        } else {
            right < 0.0
        };
        let top = if down == 0.0 {
            self.is_top()
        } else {
            down < 0.0
        };
        match (left, top) {
            (true, true) => Self::TopLeft,
            (false, true) => Self::TopRight,
            (true, false) => Self::BottomLeft,
            (false, false) => Self::BottomRight,
        }
    }

    /// "top-left", "bottom-right": the corner in the id of an element.
    pub const fn slug(self) -> &'static str {
        match self {
            Self::TopLeft => "top-left",
            Self::TopRight => "top-right",
            Self::BottomLeft => "bottom-left",
            Self::BottomRight => "bottom-right",
        }
    }
}

/// The camera of the member whose screen is on show, as the stream view
/// draws it: a small picture in a corner. There is one only while that
/// member shares a screen and a camera both.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CameraInset {
    /// The user put the picture away. It is not drawn, and the camera is
    /// not watched; the button of the bar brings it back.
    pub hidden: bool,
    /// The corner the picture rests in.
    pub corner: Corner,
}

/// The room the small picture keeps to each edge of the stream's area
/// while it rests in a corner: more where something else lies on the
/// stream (who shares it along the top, the bar along the bottom).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct InsetMargins {
    pub left: f32,
    pub top: f32,
    pub right: f32,
    pub bottom: f32,
}

/// The stream's area and the small picture in it, in logical pixels: all a
/// drag needs to know. Positions are of the picture's top left corner,
/// counted from the top left corner of the area.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct InsetFrame {
    /// Width and height of the stream's area.
    pub area: (f32, f32),
    /// Width and height of the small picture.
    pub size: (f32, f32),
    /// The room it keeps to the edges while it rests.
    pub margins: InsetMargins,
}

impl InsetFrame {
    /// The narrowest and the widest the small picture is, and the share
    /// of the area's width it takes in between.
    pub const MIN_WIDTH: f32 = 160.0;
    pub const MAX_WIDTH: f32 = 320.0;
    pub const WIDTH_SHARE: f32 = 0.22;

    /// The size of the small picture in an area: about a fifth of its
    /// width, in the proportions of the camera's picture (`picture`, its
    /// width and height in pixels; 16 to 9 until a picture has arrived),
    /// and never more than half the area is high.
    pub fn size_in(area: (f32, f32), picture: Option<(u32, u32)>) -> (f32, f32) {
        let (wide, high) = match picture {
            Some((width, height)) if width > 0 && height > 0 => (width as f32, height as f32),
            _ => (16.0, 9.0),
        };
        // A picture that is far from the shape of a camera's is held to
        // one that fits a corner.
        let ratio = (high / wide).clamp(0.5, 1.5);
        let mut width = (area.0 * Self::WIDTH_SHARE).clamp(Self::MIN_WIDTH, Self::MAX_WIDTH);
        let tallest = (area.1 / 2.0).max(1.0);
        if width * ratio > tallest {
            width = tallest / ratio;
        }
        (width.max(1.0), (width * ratio).max(1.0))
    }

    /// How far right and down the picture can be: where its far edges
    /// meet those of the area. Zero in an area smaller than the picture.
    fn reach(&self) -> (f32, f32) {
        (
            (self.area.0 - self.size.0).max(0.0),
            (self.area.1 - self.size.1).max(0.0),
        )
    }

    /// Where the picture rests in `corner`: its margins from the two edges
    /// of that corner, and inside the area whatever the margins are.
    pub fn rest(&self, corner: Corner) -> (f32, f32) {
        let (right, bottom) = self.reach();
        let x = if corner.is_left() {
            self.margins.left
        } else {
            right - self.margins.right
        };
        let y = if corner.is_top() {
            self.margins.top
        } else {
            bottom - self.margins.bottom
        };
        (x.clamp(0.0, right), y.clamp(0.0, bottom))
    }

    /// Where a drag takes the picture: from `from` by `delta`, and no
    /// further than the edges of the area. The picture never leaves it.
    pub fn moved(&self, from: (f32, f32), delta: (f32, f32)) -> (f32, f32) {
        let (right, bottom) = self.reach();
        let along = |at: f32, by: f32, most: f32| {
            let to = at + by;
            // A position that is no number stays where it was.
            if to.is_finite() {
                to.clamp(0.0, most)
            } else {
                at.clamp(0.0, most)
            }
        };
        (
            along(from.0, delta.0, right),
            along(from.1, delta.1, bottom),
        )
    }

    /// The corner a picture that is let go at `position` goes to: the one
    /// whose resting place is nearest. Between two that are as near, the
    /// first in the order of [`Corner::ALL`].
    pub fn nearest(&self, position: (f32, f32)) -> Corner {
        let mut nearest = Corner::TopLeft;
        let mut least = f32::INFINITY;
        for corner in Corner::ALL {
            let rest = self.rest(corner);
            let distance = (position.0 - rest.0).powi(2) + (position.1 - rest.1).powi(2);
            if distance < least {
                least = distance;
                nearest = corner;
            }
        }
        nearest
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_arrow_goes_to_the_corner_it_points_at_and_stays_at_the_edge() {
        let (left, right, up, down) = ((-1.0, 0.0), (1.0, 0.0), (0.0, -1.0), (0.0, 1.0));
        assert_eq!(Corner::TopLeft.beside(right), Corner::TopRight);
        assert_eq!(Corner::TopRight.beside(down), Corner::BottomRight);
        assert_eq!(Corner::BottomRight.beside(left), Corner::BottomLeft);
        assert_eq!(Corner::BottomLeft.beside(up), Corner::TopLeft);
        assert_eq!(Corner::TopLeft.beside(left), Corner::TopLeft);
        assert_eq!(Corner::BottomRight.beside(down), Corner::BottomRight);
    }

    const MARGINS: InsetMargins = InsetMargins {
        left: 12.0,
        top: 54.0,
        right: 12.0,
        bottom: 66.0,
    };

    fn frame() -> InsetFrame {
        InsetFrame {
            area: (1000.0, 600.0),
            size: (220.0, 124.0),
            margins: MARGINS,
        }
    }

    #[test]
    fn the_picture_rests_in_its_corner_with_its_margins() {
        let frame = frame();
        assert_eq!(frame.rest(Corner::TopLeft), (12.0, 54.0));
        assert_eq!(frame.rest(Corner::TopRight), (768.0, 54.0));
        assert_eq!(frame.rest(Corner::BottomLeft), (12.0, 410.0));
        assert_eq!(frame.rest(Corner::BottomRight), (768.0, 410.0));
        // The picture starts at the bottom right.
        assert_eq!(Corner::default(), Corner::BottomRight);
    }

    #[test]
    fn a_drag_never_takes_the_picture_out_of_the_area() {
        let frame = frame();
        let from = frame.rest(Corner::BottomRight);
        // Within the area it follows the pointer.
        assert_eq!(frame.moved(from, (-100.0, -50.0)), (668.0, 360.0));
        // Beyond an edge it stops there, on every side.
        assert_eq!(frame.moved(from, (500.0, 500.0)), (780.0, 476.0));
        assert_eq!(frame.moved(from, (-5000.0, -5000.0)), (0.0, 0.0));
        assert_eq!(frame.moved(from, (-5000.0, 20.0)), (0.0, 430.0));
        // A delta that is no number moves nothing.
        assert_eq!(frame.moved(from, (f32::NAN, f32::INFINITY)), from);
    }

    #[test]
    fn a_picture_that_is_let_go_goes_to_the_nearest_corner() {
        let frame = frame();
        assert_eq!(frame.nearest((0.0, 0.0)), Corner::TopLeft);
        assert_eq!(frame.nearest((700.0, 10.0)), Corner::TopRight);
        assert_eq!(frame.nearest((100.0, 470.0)), Corner::BottomLeft);
        assert_eq!(frame.nearest((500.0, 300.0)), Corner::BottomRight);
        // Just left of the middle it goes left, just above it up.
        assert_eq!(frame.nearest((380.0, 300.0)), Corner::BottomLeft);
        assert_eq!(frame.nearest((500.0, 200.0)), Corner::TopRight);
        // Every resting place is its own nearest corner.
        for corner in Corner::ALL {
            assert_eq!(frame.nearest(frame.rest(corner)), corner);
        }
    }

    #[test]
    fn an_area_smaller_than_the_picture_keeps_it_at_its_corner() {
        let small = InsetFrame {
            area: (100.0, 60.0),
            ..frame()
        };
        for corner in Corner::ALL {
            assert_eq!(small.rest(corner), (0.0, 0.0));
        }
        assert_eq!(small.moved((0.0, 0.0), (40.0, 40.0)), (0.0, 0.0));
    }

    #[test]
    fn the_picture_is_sized_to_its_area_and_its_proportions() {
        // A fifth of the width or so, 16 to 9 until a picture arrived.
        let (width, height) = InsetFrame::size_in((1000.0, 600.0), None);
        assert!((width - 220.0).abs() < 0.01 && (height - 123.75).abs() < 0.01);
        // Never narrower or wider than its bounds.
        assert_eq!(InsetFrame::size_in((400.0, 600.0), None).0, 160.0);
        assert_eq!(InsetFrame::size_in((4000.0, 2000.0), None).0, 320.0);
        // A camera of 4 to 3.
        let (width, height) = InsetFrame::size_in((1000.0, 600.0), Some((640, 480)));
        assert!((height / width - 0.75).abs() < 0.001);
        // A picture standing on end is held to a shape that fits a corner,
        // and no picture takes more than half the height.
        let (width, height) = InsetFrame::size_in((1000.0, 300.0), Some((480, 1920)));
        assert!((height - 150.0).abs() < 0.01 && (width - 100.0).abs() < 0.01);
        // Sizes that are none read as 16 to 9.
        assert_eq!(
            InsetFrame::size_in((1000.0, 600.0), Some((0, 0))),
            InsetFrame::size_in((1000.0, 600.0), None)
        );
    }
}
