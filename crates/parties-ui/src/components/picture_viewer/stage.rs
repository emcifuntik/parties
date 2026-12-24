//! Where in the window the picture of the viewer stands, and how large.
//!
//! A picture has the [`stage`]: the window under its title bar, less the
//! buttons at its sides and the bar under it. It is as large as fits there
//! whole and never larger than it is: one pixel of the picture is at most
//! one pixel of the screen, whatever the scale of the screen, so that no
//! picture is ever blurred by being drawn larger.

use crate::theme::metrics::TITLE_BAR_HEIGHT;

/// Side of a button of the viewer.
pub(super) const BUTTON: f32 = 34.0;
/// Space between the edge of the window and a button or the bar, and
/// between those and the stage.
pub(super) const MARGIN: f32 = 12.0;
/// Height of the bar at the lower edge.
pub(super) const BAR: f32 = 46.0;

/// A rectangle of the window, in logical pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Place {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

impl Place {
    /// The height a button stands at to be in the middle of it.
    pub(super) fn middle(&self, height: f32) -> f32 {
        (self.y + (self.height - height) / 2.0).round()
    }
}

/// The room a picture has in a window of `window` logical pixels. The same
/// with one picture and with ten.
pub(super) fn stage(window: (f32, f32)) -> Place {
    let side = MARGIN + BUTTON + MARGIN;
    let (top, bottom) = (TITLE_BAR_HEIGHT + MARGIN, MARGIN + BAR + MARGIN);
    Place {
        x: side,
        y: top,
        width: (window.0 - 2.0 * side).max(1.0),
        height: (window.1 - top - bottom).max(1.0),
    }
}

/// Where a picture of `pixels` stands in a window of `window` logical
/// pixels on a screen that draws `density` pixels for each of them: in the
/// middle of the stage, whole, and on whole pixels of the screen.
pub(super) fn place_of(window: (f32, f32), pixels: (u32, u32), density: f32) -> Place {
    let stage = stage(window);
    // What a window is told before it is on a screen.
    let density = if density > 0.0 { density } else { 1.0 };
    let (width, height) = (pixels.0.max(1) as f32, pixels.1.max(1) as f32);
    let scale = (stage.width * density / width)
        .min(stage.height * density / height)
        .min(1.0);
    let whole = |length: f32| (length * scale).round().max(1.0) / density;
    let (drawn_width, drawn_height) = (whole(width), whole(height));
    let on_a_pixel = |at: f32| (at * density).round() / density;
    Place {
        x: on_a_pixel(stage.x + (stage.width - drawn_width) / 2.0),
        y: on_a_pixel(stage.y + (stage.height - drawn_height) / 2.0),
        width: drawn_width,
        height: drawn_height,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const WINDOW: (f32, f32) = (1280.0, 800.0);
    const SMALLEST: (f32, f32) = (1020.0, 640.0);

    fn size(window: (f32, f32), pixels: (u32, u32), density: f32) -> (f32, f32) {
        let place = place_of(window, pixels, density);
        (place.width, place.height)
    }

    /// The numbers of the design.
    #[test]
    fn a_picture_is_as_large_as_the_stage_lets_it_be() {
        let room = |window| {
            let stage = stage(window);
            (stage.x, stage.y, stage.width, stage.height)
        };
        assert_eq!(room(WINDOW), (58.0, 64.0, 1164.0, 666.0));
        assert_eq!(room(SMALLEST), (58.0, 64.0, 904.0, 506.0));
        for (pixels, wide, narrow) in [
            ((1376, 768), (1164.0, 650.0), (904.0, 505.0)),
            ((1472, 3149), (311.0, 666.0), (237.0, 506.0)),
            ((96, 96), (96.0, 96.0), (96.0, 96.0)),
        ] {
            assert_eq!(size(WINDOW, pixels, 1.0), wide, "{pixels:?}");
            assert_eq!(size(SMALLEST, pixels, 1.0), narrow, "{pixels:?}");
        }
    }

    #[test]
    fn a_picture_is_never_drawn_larger_than_its_own_pixels() {
        // On a screen that draws two pixels for one, a small picture takes
        // half the room, and one that fits its pixels stays as it is.
        assert_eq!(size(WINDOW, (96, 96), 2.0), (48.0, 48.0));
        assert_eq!(size(WINDOW, (1376, 768), 2.0), (688.0, 384.0));
        for density in [1.0, 1.25, 1.5, 1.75, 2.0, 3.0] {
            for pixels in [
                (1, 1),
                (97, 33),
                (1376, 768),
                (8192, 3),
                (3, 8192),
                (5000, 4000),
            ] {
                let place = place_of(WINDOW, pixels, density);
                let stage = stage(WINDOW);
                let case = format!("{pixels:?} at {density}: {place:?}");
                assert!(place.width * density <= pixels.0 as f32 + 0.01, "{case}");
                assert!(place.height * density <= pixels.1 as f32 + 0.01, "{case}");
                // Whole, inside the stage, up to the pixel it is rounded to.
                assert!(
                    place.x >= stage.x - 1.0 && place.y >= stage.y - 1.0,
                    "{case}"
                );
                assert!(place.width <= stage.width + 1.0, "{case}");
                assert!(place.height <= stage.height + 1.0, "{case}");
                // On whole pixels of the screen: nothing blurs an edge.
                for edge in [place.x, place.y, place.width, place.height] {
                    let device = edge * density;
                    assert!((device - device.round()).abs() < 0.01, "{case}");
                }
            }
        }
    }

    #[test]
    fn a_window_without_room_or_scale_breaks_nothing() {
        for window in [(0.0, 0.0), (100.0, 60.0)] {
            let place = place_of(window, (0, 0), 0.0);
            assert!(place.width >= 1.0 && place.height >= 1.0, "{place:?}");
        }
    }
}
