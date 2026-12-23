//! The window of a stream that was popped out: where it is on the screen,
//! and the arithmetic that keeps it in the shape of its picture.
//!
//! Nothing here opens a window. The window itself is the shell's
//! (`crate::window`); what it must compute is here, where it can be
//! tested: the place a first window gets, the size that fits a picture,
//! and what a drag of an edge may make of the window.

/// The proportions of a picture: its width to its height.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Proportions {
    width: u32,
    height: u32,
}

impl Default for Proportions {
    /// 16 to 9: what a window is given until the first picture says
    /// otherwise.
    fn default() -> Self {
        Self::WIDE
    }
}

impl Proportions {
    /// 16 to 9, as a constant: [`Proportions::default`].
    pub const WIDE: Self = Self {
        width: 16,
        height: 9,
    };

    /// The widest and the tallest a window follows its picture: beyond
    /// four to one, either way, the window stays at that and the picture
    /// has bars.
    pub const MOST_ELONGATED: u32 = 4;

    /// The proportions of a picture of `width` by `height` pixels. A size
    /// that is none (a side of zero) is 16 to 9.
    pub fn of(width: u32, height: u32) -> Self {
        if width == 0 || height == 0 {
            return Self::default();
        }
        let most = Self::MOST_ELONGATED;
        if u64::from(width) > u64::from(height) * u64::from(most) {
            return Self {
                width: most,
                height: 1,
            };
        }
        if u64::from(height) > u64::from(width) * u64::from(most) {
            return Self {
                width: 1,
                height: most,
            };
        }
        Self { width, height }
    }

    /// The height that goes with `width`, rounded, and at least one pixel.
    pub fn height_for(self, width: u32) -> u32 {
        scaled(width, self.height, self.width)
    }

    /// The width that goes with `height`, rounded, and at least one pixel.
    pub fn width_for(self, height: u32) -> u32 {
        scaled(height, self.width, self.height)
    }

    /// Whether a window of `width` by `height` has these proportions, to
    /// the pixel rounding leaves.
    pub fn fits(self, width: u32, height: u32) -> bool {
        self.height_for(width).abs_diff(height) <= 1 || self.width_for(height).abs_diff(width) <= 1
    }
}

/// `value * numerator / denominator`, rounded to the nearest whole number,
/// at least 1 and never beyond what a `u32` holds.
fn scaled(value: u32, numerator: u32, denominator: u32) -> u32 {
    let denominator = u64::from(denominator.max(1));
    let scaled = (u64::from(value) * u64::from(numerator) + denominator / 2) / denominator;
    u32::try_from(scaled).unwrap_or(u32::MAX).max(1)
}

/// The edge or the corner of the window a drag holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Edge {
    Left,
    Right,
    Top,
    Bottom,
    TopLeft,
    TopRight,
    BottomLeft,
    BottomRight,
}

impl Edge {
    pub const ALL: [Self; 8] = [
        Self::Left,
        Self::Right,
        Self::Top,
        Self::Bottom,
        Self::TopLeft,
        Self::TopRight,
        Self::BottomLeft,
        Self::BottomRight,
    ];

    /// Whether the drag moves the left edge of the window: the right one
    /// then stays where it is.
    pub const fn moves_left(self) -> bool {
        matches!(self, Self::Left | Self::TopLeft | Self::BottomLeft)
    }

    /// Whether the drag moves the top edge: the bottom one then stays.
    pub const fn moves_top(self) -> bool {
        matches!(self, Self::Top | Self::TopLeft | Self::TopRight)
    }

    /// Whether the height the drag asks for decides the size: the top and
    /// the bottom edge. Everywhere else the width does.
    pub const fn led_by_height(self) -> bool {
        matches!(self, Self::Top | Self::Bottom)
    }
}

/// A rectangle of the screen in physical pixels: the top left corner and
/// the size of what a window draws. The window of a popped-out stream is
/// remembered as one for as long as the client runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PopOutPlace {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
}

impl PopOutPlace {
    /// The width a first window has, in logical pixels: the shell scales
    /// it to the screen the main window is on.
    pub const WIDTH: u32 = 480;
    /// The narrowest a drag of an edge makes the window, and the widest,
    /// in pixels of the screen: what the platform holds a drag to.
    pub const MIN_WIDTH: u32 = 240;
    pub const MAX_WIDTH: u32 = 3840;
    /// How far inside the corner of the main window a first window opens,
    /// in logical pixels.
    pub const INSET: u32 = 24;

    /// The place of a window that opens for the first time: `width` wide,
    /// in `proportions`, inside the bottom right corner of the main
    /// window `main`, `inset` from its edges. All in physical pixels. A
    /// main window smaller than that has it at its top left corner.
    pub fn first(main: Self, proportions: Proportions, width: u32, inset: u32) -> Self {
        let width = width.max(1);
        let height = proportions.height_for(width);
        let within = |start: i32, length: u32, size: u32| {
            let room = i64::from(length) - i64::from(size) - i64::from(inset);
            let place = i64::from(start) + room.max(0);
            i32::try_from(place).unwrap_or(i32::MAX)
        };
        Self {
            x: within(main.x, main.width, width),
            y: within(main.y, main.height, height),
            width,
            height,
        }
    }

    /// The same window in other proportions: as wide as it is, as high as
    /// its picture now asks, its top left corner where it was. For a
    /// picture that changed its shape while its window is open.
    pub fn fitted(self, proportions: Proportions) -> Self {
        Self {
            height: proportions.height_for(self.width),
            ..self
        }
    }

    /// How far an arrow key moves the window, and how much wider or
    /// narrower Shift and an arrow make it, in pixels of the screen.
    pub const KEY_STEP: u32 = 24;

    /// The window after an arrow key moved it: `right` and `down` as the
    /// key points, one step being 1.
    #[must_use]
    pub fn moved_by_key(self, (right, down): (f32, f32)) -> Self {
        let step = Self::KEY_STEP as f32;
        Self {
            x: self.x.saturating_add((right * step) as i32),
            y: self.y.saturating_add((down * step) as i32),
            ..self
        }
    }

    /// The window after Shift and an arrow key: the ones to the right and
    /// down make it larger, the others smaller, in `proportions` and with
    /// its top left corner where it was.
    #[must_use]
    pub fn sized_by_key(self, (right, down): (f32, f32), proportions: Proportions) -> Self {
        let width = if right + down > 0.0 {
            self.width.saturating_add(Self::KEY_STEP)
        } else {
            self.width.saturating_sub(Self::KEY_STEP)
        };
        Self { width, ..self }.sized(Edge::Right, proportions, Self::MIN_WIDTH, Self::MAX_WIDTH)
    }

    /// What a drag of `edge` makes of the window. `self` is the rectangle
    /// the drag asks for; the answer has the proportions of the picture,
    /// is between `min_width` and `max_width` wide, and keeps the edges
    /// the drag does not hold where they are.
    ///
    /// The width the drag asks for decides, and the height follows; a
    /// drag of the top or the bottom edge alone decides by the height.
    pub fn sized(
        self,
        edge: Edge,
        proportions: Proportions,
        min_width: u32,
        max_width: u32,
    ) -> Self {
        let min_width = min_width.max(1);
        let max_width = max_width.max(min_width);
        let asked = if edge.led_by_height() {
            proportions.width_for(self.height)
        } else {
            self.width
        };
        let width = asked.clamp(min_width, max_width);
        let height = proportions.height_for(width);
        // The edges the drag does not hold stay: the far ones are found
        // from what was asked, before the size was brought into shape.
        let far = |start: i32, length: u32| i64::from(start) + i64::from(length);
        let from_far = |far: i64, size: u32| {
            i32::try_from(far - i64::from(size)).unwrap_or(if far < 0 {
                i32::MIN
            } else {
                i32::MAX
            })
        };
        Self {
            x: if edge.moves_left() {
                from_far(far(self.x, self.width), width)
            } else {
                self.x
            },
            y: if edge.moves_top() {
                from_far(far(self.y, self.height), height)
            } else {
                self.y
            },
            width,
            height,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const WIDE: Proportions = Proportions {
        width: 16,
        height: 9,
    };

    fn place(x: i32, y: i32, width: u32, height: u32) -> PopOutPlace {
        PopOutPlace {
            x,
            y,
            width,
            height,
        }
    }

    #[test]
    fn proportions_come_from_the_picture_and_stay_within_bounds() {
        assert_eq!(Proportions::of(1920, 1080).height_for(480), 270);
        assert_eq!(Proportions::of(640, 480).height_for(480), 360);
        assert_eq!(Proportions::of(640, 480).width_for(360), 480);
        // No picture yet: 16 to 9.
        assert_eq!(Proportions::of(0, 1080), Proportions::default());
        assert_eq!(Proportions::default().height_for(480), 270);
        // A strip is held to four to one, lying or standing.
        assert_eq!(Proportions::of(8000, 100).height_for(400), 100);
        assert_eq!(Proportions::of(100, 8000).height_for(100), 400);
        // Nothing is ever zero high or wide, and nothing overflows.
        assert_eq!(Proportions::of(1920, 1080).height_for(0), 1);
        assert_eq!(Proportions::of(1, 4).height_for(u32::MAX), u32::MAX);
        assert!(WIDE.fits(480, 270));
        assert!(WIDE.fits(481, 270));
        assert!(!WIDE.fits(480, 300));
    }

    #[test]
    fn a_first_window_opens_inside_the_corner_of_the_main_window() {
        let main = place(100, 50, 1440, 900);
        assert_eq!(
            PopOutPlace::first(main, WIDE, 480, 24),
            place(100 + 1440 - 480 - 24, 50 + 900 - 270 - 24, 480, 270)
        );
        // A main window on a screen left of the main one.
        let left = place(-1900, 20, 1440, 900);
        assert_eq!(PopOutPlace::first(left, WIDE, 480, 24).x, -1900 + 936);
        // A main window smaller than the pop-out: at its corner.
        let small = place(10, 10, 300, 100);
        assert_eq!(
            PopOutPlace::first(small, WIDE, 480, 24),
            place(10, 10, 480, 270)
        );
    }

    #[test]
    fn a_drag_of_an_edge_keeps_the_proportions_and_the_other_edges() {
        let limits = (240, 3840);
        let sized = |asked: PopOutPlace, edge| asked.sized(edge, WIDE, limits.0, limits.1);
        // From 480 x 270 at (100, 100): the right edge pulled out by 160.
        // The height follows, the top left corner stays.
        assert_eq!(
            sized(place(100, 100, 640, 270), Edge::Right),
            place(100, 100, 640, 360)
        );
        // The bottom edge pulled down by 90: the width follows.
        assert_eq!(
            sized(place(100, 100, 480, 360), Edge::Bottom),
            place(100, 100, 640, 360)
        );
        // The left edge pulled out by 160: the right edge (at 580) stays.
        assert_eq!(
            sized(place(-60, 100, 640, 270), Edge::Left),
            place(-60, 100, 640, 360)
        );
        // The top edge pulled up by 90: the bottom edge (at 370) stays.
        assert_eq!(
            sized(place(100, 10, 480, 360), Edge::Top),
            place(100, 10, 640, 360)
        );
        // The top left corner pulled out: the bottom right corner (at
        // 580, 370) stays, and the width decides.
        assert_eq!(
            sized(place(-60, 40, 640, 330), Edge::TopLeft),
            place(-60, 10, 640, 360)
        );
        // The bottom right corner: the top left corner stays.
        assert_eq!(
            sized(place(100, 100, 320, 500), Edge::BottomRight),
            place(100, 100, 320, 180)
        );
        // Whatever the drag, the answer is in proportion.
        for edge in Edge::ALL {
            let answer = sized(place(7, 9, 733, 411), edge);
            assert!(WIDE.fits(answer.width, answer.height), "{edge:?}");
        }
    }

    #[test]
    fn a_drag_stops_at_the_narrowest_and_the_widest_window() {
        let sized = |asked: PopOutPlace, edge| asked.sized(edge, WIDE, 240, 1920);
        // Narrower than the narrowest: it stays there, and the edge the
        // drag does not hold does not move.
        assert_eq!(
            sized(place(100, 100, 50, 270), Edge::Right),
            place(100, 100, 240, 135)
        );
        // The right edge was at 580: pushed in from the left it stays.
        assert_eq!(
            sized(place(530, 100, 50, 270), Edge::Left),
            place(340, 100, 240, 135)
        );
        assert_eq!(
            sized(place(0, 0, 9000, 270), Edge::Right),
            place(0, 0, 1920, 1080)
        );
        // By the height as well: 10 high is narrower than the narrowest.
        assert_eq!(
            sized(place(0, 0, 480, 10), Edge::Bottom),
            place(0, 0, 240, 135)
        );
        // Bounds that contradict each other do not panic.
        let odd = place(0, 0, 500, 500).sized(Edge::Right, WIDE, 800, 100);
        assert_eq!((odd.width, odd.height), (800, 450));
    }

    #[test]
    fn the_arrows_move_the_window_and_size_it_in_its_proportions() {
        let window = PopOutPlace {
            x: 100,
            y: 50,
            width: 480,
            height: 270,
        };
        let step = PopOutPlace::KEY_STEP;
        let moved = window.moved_by_key((-1.0, 0.0));
        assert_eq!((moved.x, moved.y), (100 - step as i32, 50));
        let moved = window.moved_by_key((0.0, 1.0));
        assert_eq!((moved.x, moved.y), (100, 50 + step as i32));

        let larger = window.sized_by_key((1.0, 0.0), WIDE);
        assert_eq!((larger.x, larger.y, larger.width), (100, 50, 480 + step));
        assert_eq!(larger.height, WIDE.height_for(larger.width));
        let mut smaller = window;
        for _ in 0..100 {
            smaller = smaller.sized_by_key((0.0, -1.0), WIDE);
        }
        assert_eq!(smaller.width, PopOutPlace::MIN_WIDTH);
    }

    #[test]
    fn a_window_follows_a_picture_that_changed_its_shape() {
        let window = place(40, 60, 480, 270);
        assert_eq!(
            window.fitted(Proportions::of(640, 480)),
            place(40, 60, 480, 360)
        );
        assert_eq!(window.fitted(WIDE), window);
    }
}
