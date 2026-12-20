//! Small pictures of what can be shared, for the share picker: the plain
//! data, the bounds and the arithmetic. The platform takes the pictures
//! (`windows::thumbnail` on Windows); what a picture is, how large it may
//! be and what is done to its pixels is here, pure, and tested without a
//! screen.
//!
//! A thumbnail is not a capture of the kind a share is: it is one small
//! picture, taken about once a second while the picker is open, by
//! whoever lists the targets, on a thread that may block. Nothing here
//! keeps one: the picker owns what it shows.
//!
//! # The bounds
//!
//! - **The size** ([`thumbnail_size`]): a picture fits a box of
//!   [`THUMBNAIL_MAX_WIDTH`] x [`THUMBNAIL_MAX_HEIGHT`] with its aspect
//!   kept and is never enlarged. A tile of the picker shows a picture at
//!   204 by 112 logical pixels: the box is that tile on a display scaled
//!   to 200 %, and 414 KiB of RGBA at most.
//! - **The icon** of an application is [`ICON_SIDE`] pixels square.
//! - **What is captured from** has sides of at most
//!   [`MAX_THUMBNAIL_SOURCE_SIDE`] pixels; a larger window or display has
//!   no thumbnail ([`ThumbnailError::Unavailable`]).
//!
//! # What a picture cannot be had of
//!
//! | Case | What the platform says | What a picker shows |
//! |---|---|---|
//! | A minimised window | [`ThumbnailError::Minimised`]: there is nothing to capture | The picture it had before, or the application's icon |
//! | A window whose content the system keeps out of captures (protected video, a window excluded from capture) | [`ThumbnailError::Blank`]: the system gave black, and nothing else | The application's icon |
//! | A window that does not answer | [`ThumbnailError::Unresponsive`]: it is not asked | The picture it had before, or the icon |
//! | A window that was closed, a display that was unplugged | [`ThumbnailError::Gone`] | Nothing: the next list no longer has it |

use thiserror::Error;

use parties_encdec::I420Frame;

/// The widest thumbnail, in pixels. See the [module documentation](self).
pub const THUMBNAIL_MAX_WIDTH: u32 = 432;

/// The highest thumbnail, in pixels.
pub const THUMBNAIL_MAX_HEIGHT: u32 = 244;

/// The side of an application's icon, in pixels.
pub const ICON_SIDE: u32 = 48;

/// The longest side of a window or a display a thumbnail is taken of, in
/// pixels: twice an 8K display. Anything larger is not captured.
pub const MAX_THUMBNAIL_SOURCE_SIDE: u32 = 16_384;

/// How dark a pixel of a blank picture is at most, per channel: a picture
/// the system blacked out is 0 everywhere, and a scaled one may round.
const BLANK_LEVEL: u8 = 2;

/// A small picture in memory: `width` x `height` pixels of four bytes
/// each (red, green, blue, alpha; the alpha straight, not premultiplied),
/// row by row from the top, without padding.
#[derive(Clone, PartialEq, Eq)]
pub struct Thumbnail {
    width: u32,
    height: u32,
    rgba: Vec<u8>,
}

impl core::fmt::Debug for Thumbnail {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("Thumbnail")
            .field("width", &self.width)
            .field("height", &self.height)
            .finish_non_exhaustive()
    }
}

impl Thumbnail {
    /// A picture of `rgba`. `None` when a side is zero, or the bytes are
    /// not `width` x `height` pixels.
    #[must_use]
    pub fn new(width: u32, height: u32, rgba: Vec<u8>) -> Option<Self> {
        let pixels = (width as usize).checked_mul(height as usize)?;
        (pixels > 0 && pixels.checked_mul(4)? == rgba.len()).then_some(Self {
            width,
            height,
            rgba,
        })
    }

    /// The width, in pixels.
    #[must_use]
    pub const fn width(&self) -> u32 {
        self.width
    }

    /// The height, in pixels.
    #[must_use]
    pub const fn height(&self) -> u32 {
        self.height
    }

    /// The pixels.
    #[must_use]
    pub fn rgba(&self) -> &[u8] {
        &self.rgba
    }

    /// The pixels, given away.
    #[must_use]
    pub fn into_rgba(self) -> Vec<u8> {
        self.rgba
    }

    /// The pixel at `x`, `y`: red, green, blue, alpha. `None` outside the
    /// picture.
    #[must_use]
    pub fn pixel(&self, x: u32, y: u32) -> Option<[u8; 4]> {
        if x >= self.width || y >= self.height {
            return None;
        }
        let at = (y as usize * self.width as usize + x as usize) * 4;
        self.rgba.get(at..at + 4)?.try_into().ok()
    }
}

/// Why a target has no thumbnail right now. See the
/// [module documentation](self) for what a picker shows instead.
#[derive(Clone, Debug, PartialEq, Eq, Error)]
#[non_exhaustive]
pub enum ThumbnailError {
    /// This host takes no thumbnails of this kind of target.
    #[error("no thumbnail can be taken here: {0}")]
    Unavailable(&'static str),
    /// The target is gone: the window was closed, the display unplugged.
    #[error("what was to be pictured is gone")]
    Gone,
    /// The window is minimised: it draws nothing that could be pictured.
    #[error("the window is minimised")]
    Minimised,
    /// The system gave a picture that is black everywhere: the window
    /// keeps its content out of captures.
    #[error("the picture is blank")]
    Blank,
    /// The window does not answer, and is not asked for a picture.
    #[error("the window does not answer")]
    Unresponsive,
    /// A call into the platform failed.
    #[error("{operation} failed with code {code:#x}")]
    Platform {
        /// The call, by its name in the platform's documentation.
        operation: &'static str,
        /// The status it returned.
        code: i64,
    },
}

/// The size of the thumbnail of a picture of `width` x `height`: inside
/// [`THUMBNAIL_MAX_WIDTH`] x [`THUMBNAIL_MAX_HEIGHT`], the aspect kept,
/// never larger than the picture, no side below one pixel. `None` for a
/// picture without a size, and for one with a side beyond
/// [`MAX_THUMBNAIL_SOURCE_SIDE`].
#[must_use]
pub fn thumbnail_size(width: u32, height: u32) -> Option<(u32, u32)> {
    if width == 0
        || height == 0
        || width > MAX_THUMBNAIL_SOURCE_SIDE
        || height > MAX_THUMBNAIL_SOURCE_SIDE
    {
        return None;
    }
    let (w, h) = (u64::from(width), u64::from(height));
    let (box_w, box_h) = (
        u64::from(THUMBNAIL_MAX_WIDTH),
        u64::from(THUMBNAIL_MAX_HEIGHT),
    );
    if w <= box_w && h <= box_h {
        return Some((width, height));
    }
    // The other side, rounded to the nearest pixel and at least one.
    let scaled = |side: u64, num: u64, den: u64| ((side * num + den / 2) / den).max(1);
    let (out_w, out_h) = if w * box_h >= h * box_w {
        // Wider than the box: the width fills it.
        (box_w, scaled(h, box_w, w).min(box_h))
    } else {
        (scaled(w, box_h, h).min(box_w), box_h)
    };
    Some((u32::try_from(out_w).ok()?, u32::try_from(out_h).ok()?))
}

/// Turns pixels of blue, green, red and a fourth byte that means nothing
/// (what GDI writes into a 32-bit bitmap) into opaque red, green, blue,
/// alpha, in place. Bytes beyond the last whole pixel are left alone.
pub fn opaque_rgba_from_bgrx(pixels: &mut [u8]) {
    for pixel in pixels.chunks_exact_mut(4) {
        pixel.swap(0, 2);
        pixel[3] = u8::MAX;
    }
}

/// Whether a picture of opaque pixels is black everywhere: what the
/// system hands out for content it keeps out of captures. An empty
/// picture is blank.
#[must_use]
pub fn is_blank(rgba: &[u8]) -> bool {
    rgba.chunks_exact(4)
        .all(|pixel| pixel[0] <= BLANK_LEVEL && pixel[1] <= BLANK_LEVEL && pixel[2] <= BLANK_LEVEL)
}

/// The pixels of an icon from two drawings of it, one on black and one on
/// white (blue, green, red and a fourth byte, as GDI writes them): red,
/// green, blue and a straight alpha.
///
/// An icon drawn over black shows `colour x alpha`; over white it shows
/// that plus `255 x (1 - alpha)`. So the difference of the two is how
/// transparent a pixel is, whichever way the icon stores it (an alpha
/// channel, or a mask), and the drawing on black divided by the alpha is
/// its colour. `None` when the two are not the same number of whole
/// pixels.
#[must_use]
pub fn icon_from_two_drawings(on_black: &[u8], on_white: &[u8]) -> Option<Vec<u8>> {
    if on_black.len() != on_white.len() || !on_black.len().is_multiple_of(4) {
        return None;
    }
    let mut rgba = Vec::with_capacity(on_black.len());
    for (black, white) in on_black.chunks_exact(4).zip(on_white.chunks_exact(4)) {
        // The most transparent of the three channels says it: rounding
        // differs by one between them.
        let clear = (0..3)
            .map(|channel| white[channel].saturating_sub(black[channel]))
            .max()
            .unwrap_or(0);
        let alpha = u8::MAX - clear;
        let straight = |premultiplied: u8| {
            if alpha == 0 {
                0
            } else {
                let value =
                    (u32::from(premultiplied) * 255 + u32::from(alpha) / 2) / u32::from(alpha);
                u8::try_from(value.min(255)).unwrap_or(u8::MAX)
            }
        };
        rgba.extend_from_slice(&[
            straight(black[2]),
            straight(black[1]),
            straight(black[0]),
            alpha,
        ]);
    }
    Some(rgba)
}

/// The opaque RGBA pixels of an I420 picture (BT.709, limited range: what
/// the pipelines of this crate carry), at its own size. For the
/// thumbnail of a test pattern.
#[must_use]
pub fn thumbnail_from_i420(frame: &I420Frame) -> Option<Thumbnail> {
    let (width, height) = (frame.width(), frame.height());
    let (w, h) = (width as usize, height as usize);
    let chroma_w = frame.chroma_width() as usize;
    let (y, u, v) = (frame.y(), frame.u(), frame.v());
    let mut rgba = Vec::with_capacity(w.checked_mul(h)?.checked_mul(4)?);
    let byte = |value: f32| value.round().clamp(0.0, 255.0) as u8;
    for row in 0..h {
        for col in 0..w {
            let luma = f32::from(*y.get(row * w + col)?);
            let at = (row / 2) * chroma_w + col / 2;
            let (cb, cr) = (
                f32::from(*u.get(at)?) - 128.0,
                f32::from(*v.get(at)?) - 128.0,
            );
            let level = (luma - 16.0) * (255.0 / 219.0);
            rgba.extend_from_slice(&[
                byte(level + 1.5748 * (255.0 / 224.0) * cr),
                byte(level - 0.1873 * (255.0 / 224.0) * cb - 0.4681 * (255.0 / 224.0) * cr),
                byte(level + 1.8556 * (255.0 / 224.0) * cb),
                u8::MAX,
            ]);
        }
    }
    Thumbnail::new(width, height, rgba)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_thumbnail_fits_the_box_with_its_aspect_and_is_never_enlarged() {
        // 16:9 fills the box to a pixel of its height.
        assert_eq!(thumbnail_size(3840, 2160), Some((432, 243)));
        assert_eq!(thumbnail_size(1920, 1080), Some((432, 243)));
        // Ultrawide: the width fills it.
        assert_eq!(thumbnail_size(3440, 1440), Some((432, 181)));
        assert_eq!(thumbnail_size(5120, 1440), Some((432, 122)));
        // Portrait and 4:3: the height.
        assert_eq!(thumbnail_size(1080, 1920), Some((137, 244)));
        assert_eq!(thumbnail_size(1600, 1200), Some((325, 244)));
        // A small window is taken as it is.
        assert_eq!(thumbnail_size(300, 200), Some((300, 200)));
        assert_eq!(thumbnail_size(432, 244), Some((432, 244)));
        assert_eq!(thumbnail_size(1, 1), Some((1, 1)));
        // A sliver keeps a pixel of its short side.
        assert_eq!(thumbnail_size(16_000, 2), Some((432, 1)));
        assert_eq!(thumbnail_size(2, 16_000), Some((1, 244)));
        // Nothing of nothing, and nothing of what is too large to read.
        assert_eq!(thumbnail_size(0, 100), None);
        assert_eq!(thumbnail_size(100, 0), None);
        assert_eq!(thumbnail_size(MAX_THUMBNAIL_SOURCE_SIDE + 1, 100), None);
        assert_eq!(thumbnail_size(u32::MAX, u32::MAX), None);
    }

    #[test]
    fn every_size_is_inside_the_box() {
        for (width, height) in [
            (3840, 2160),
            (2560, 1600),
            (1366, 768),
            (433, 245),
            (431, 300),
            (16_384, 16_384),
            (16_384, 1),
        ] {
            let (w, h) = thumbnail_size(width, height).expect("a size");
            assert!((1..=THUMBNAIL_MAX_WIDTH).contains(&w), "{width}x{height}");
            assert!((1..=THUMBNAIL_MAX_HEIGHT).contains(&h), "{width}x{height}");
            assert!(w <= width && h <= height, "never enlarged");
        }
    }

    #[test]
    fn a_picture_is_its_pixels_or_nothing() {
        let picture = Thumbnail::new(2, 1, vec![1, 2, 3, 4, 5, 6, 7, 8]).expect("two pixels");
        assert_eq!((picture.width(), picture.height()), (2, 1));
        assert_eq!(picture.pixel(1, 0), Some([5, 6, 7, 8]));
        assert_eq!(picture.pixel(2, 0), None);
        assert_eq!(picture.pixel(0, 1), None);
        assert_eq!(picture.rgba().len(), 8);
        // The wrong number of bytes, and no pixels at all.
        assert!(Thumbnail::new(2, 1, vec![0; 7]).is_none());
        assert!(Thumbnail::new(0, 1, Vec::new()).is_none());
        assert!(Thumbnail::new(u32::MAX, u32::MAX, Vec::new()).is_none());
        // No pixel is in the debug text.
        assert!(!format!("{picture:?}").contains("rgba"));
    }

    #[test]
    fn gdi_pixels_become_opaque_rgba() {
        let mut pixels = vec![10, 20, 30, 0, 200, 100, 50, 77, 9];
        opaque_rgba_from_bgrx(&mut pixels);
        assert_eq!(pixels, [30, 20, 10, 255, 50, 100, 200, 255, 9]);
    }

    #[test]
    fn a_blacked_out_picture_is_blank_and_one_with_a_light_pixel_is_not() {
        assert!(is_blank(&[0, 0, 0, 255].repeat(64)));
        assert!(is_blank(&[2, 1, 0, 255].repeat(64)));
        assert!(is_blank(&[]));
        let mut picture = [0, 0, 0, 255].repeat(64);
        picture[4 * 40 + 1] = 90;
        assert!(!is_blank(&picture));
    }

    #[test]
    fn an_icon_is_read_from_its_two_drawings() {
        // Blue, green, red, unused: an opaque red pixel, a clear one, and
        // a half transparent green one, each drawn on black and on white.
        let on_black = [0, 0, 255, 0, 0, 0, 0, 0, 0, 128, 0, 0];
        let on_white = [0, 0, 255, 0, 255, 255, 255, 0, 127, 255, 127, 0];
        let rgba = icon_from_two_drawings(&on_black, &on_white).expect("three pixels");
        assert_eq!(&rgba[0..4], &[255, 0, 0, 255], "opaque red");
        assert_eq!(&rgba[4..8], &[0, 0, 0, 0], "clear");
        assert_eq!(rgba[11], 128, "half transparent");
        assert_eq!(&rgba[8..11], &[0, 255, 0], "green at full strength");
        // Two drawings of different sizes, or half a pixel, are no icon.
        assert!(icon_from_two_drawings(&on_black, &on_white[..8]).is_none());
        assert!(icon_from_two_drawings(&[1, 2, 3], &[1, 2, 3]).is_none());
    }

    #[test]
    fn a_test_pattern_becomes_a_picture_of_its_size() {
        let frame = crate::source::synthetic::render(3, 96, 64).expect("a pattern");
        let picture = thumbnail_from_i420(&frame).expect("a picture");
        assert_eq!((picture.width(), picture.height()), (96, 64));
        assert!(picture.rgba().chunks_exact(4).all(|pixel| pixel[3] == 255));
        assert!(!is_blank(picture.rgba()));
    }

    #[test]
    fn the_colours_of_a_picture_are_read_as_bt709_in_limited_range() {
        // Two pixels by two of one colour each time: white, black, red,
        // green and a blue, as an encoder would write them.
        for ((y, u, v), want) in [
            ((235, 128, 128), [255, 255, 255]),
            ((16, 128, 128), [0, 0, 0]),
            ((63, 102, 240), [255, 0, 0]),
            ((173, 42, 26), [0, 255, 0]),
            ((74, 205, 112), [40, 60, 230]),
        ] {
            let frame = I420Frame::from_planes(2, 2, &[y; 4], 2, &[u], &[v], 1).expect("a frame");
            let picture = thumbnail_from_i420(&frame).expect("a picture");
            for (x, y) in [(0, 0), (1, 1)] {
                let got = picture.pixel(x, y).expect("inside");
                assert_eq!(got[3], 255);
                for channel in 0..3 {
                    assert!(
                        got[channel].abs_diff(want[channel]) <= 3,
                        "{got:?} for {want:?}"
                    );
                }
            }
        }
    }
}
