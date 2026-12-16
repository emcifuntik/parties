//! The still picture of a stream: a small PNG of a captured frame, which
//! the members of the room see on the tile of the stream before they watch
//! it (`docs/rust-rewrite/03-protocol-v2.md` section 6.6,
//! `docs/rust-rewrite/08-client-design.md` section 5.1).
//!
//! Everything here is arithmetic on a picture in system memory: no device,
//! no thread, no clock. [`still_png`] is the whole of it, and the caller
//! runs it where it delays nobody: not on the capture thread and not on
//! the encoder's (`parties-core` runs it on its blocking pool, once a
//! minute for each share).
//!
//! 1. **The size** ([`still_size`]). The picture is fitted into the bounds
//!    with its proportions kept, and never made larger: a 3840 by 2160
//!    screen becomes 640 by 360, a 5120 by 1440 one 640 by 180, a camera
//!    held upright at 1080 by 1920 becomes 203 by 360, and a 320 by 180
//!    source stays as it is.
//! 2. **The pixels** ([`picture_of`]). Each plane is scaled with a box
//!    filter, which averages every sample of the source that falls into a
//!    pixel of the result: a text line of a 4K screen stays a grey line
//!    and does not flicker between two captures. Then BT.709 limited
//!    range becomes RGB, the matrix the window's shader uses for the same
//!    frames ([`crate::preview::bt709_limited`] is its inverse).
//! 3. **The file** ([`encode_png`]). An 8-bit RGB PNG without alpha.
//! 4. **The byte limit.** A picture whose PNG is over the limit is made
//!    smaller, to three quarters of each side a step, until it fits
//!    ([`STILL_STEP`], at most [`MAX_STILL_STEPS`] steps). A PNG is never
//!    much larger than its pixels, so a few steps always do; within the
//!    bounds of a track's preview one does, since the pixels of 480 by 270
//!    fit the limit as they are.
//!
//! A frame on the GPU is not read here: [`crate::preview::GpuPreview`]
//! reads one back for the user's own preview, and that picture is what a
//! still is made of.
//!
//! ```
//! use parties_video::still::{StillBounds, still_size};
//!
//! let bounds = StillBounds::TRACK_PREVIEW;
//! assert_eq!(still_size(3840, 2160, bounds), (640, 360));
//! assert_eq!(still_size(5120, 1440, bounds), (640, 180));
//! assert_eq!(still_size(320, 180, bounds), (320, 180));
//! ```

use bytes::Bytes;
use parties_encdec::{GpuFrame, Surface, SurfaceKind};
use parties_proto::limits::{
    MAX_TRACK_PREVIEW_HEIGHT, MAX_TRACK_PREVIEW_LEN, MAX_TRACK_PREVIEW_WIDTH,
};
use thiserror::Error;

/// What a picture that is over the byte limit is scaled by, a step, as a
/// fraction (numerator, denominator) of each side.
pub const STILL_STEP: (u32, u32) = (3, 4);

/// How many times at most a picture is made smaller for the byte limit.
/// Eight steps leave a tenth of each side: 64 by 36 pixels of the largest
/// preview, 7 KiB as plain pixels.
pub const MAX_STILL_STEPS: u32 = 8;

/// The bounds a still is made within.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StillBounds {
    /// The largest width in pixels.
    pub max_width: u32,
    /// The largest height in pixels.
    pub max_height: u32,
    /// The largest file in bytes.
    pub max_len: usize,
}

impl StillBounds {
    /// The bounds of the preview picture of a video track, as the server
    /// holds every publisher to them.
    pub const TRACK_PREVIEW: Self = Self {
        max_width: MAX_TRACK_PREVIEW_WIDTH,
        max_height: MAX_TRACK_PREVIEW_HEIGHT,
        max_len: MAX_TRACK_PREVIEW_LEN,
    };
}

/// Why no still was made of a frame.
#[derive(Debug, Error)]
pub enum StillError {
    /// The frame is on the GPU: a still is made of pixels in memory.
    #[error("a still is not made of a {0}")]
    NotInMemory(SurfaceKind),
    /// The frame or the bounds have a side of 0.
    #[error("a picture of {width} by {height} pixels has no still")]
    Empty {
        /// The width asked for.
        width: u32,
        /// The height asked for.
        height: u32,
    },
    /// A plane of the frame is shorter than its size says.
    #[error("the frame is shorter than its size says")]
    ShortFrame,
    /// The PNG encoder failed.
    #[error("the picture could not be encoded as a PNG: {0}")]
    Encode(#[from] png::EncodingError),
    /// The picture does not fit the byte limit after every step.
    #[error("the still has {len} bytes after {steps} steps; the limit is {max}")]
    TooLarge {
        /// The length of the smallest file made.
        len: usize,
        /// How many times the picture was made smaller.
        steps: u32,
        /// The byte limit.
        max: usize,
    },
}

/// A picture as 8-bit RGB, three bytes a pixel, rows from the top, no
/// padding.
#[derive(Clone, PartialEq, Eq)]
pub struct RgbPicture {
    width: u32,
    height: u32,
    data: Vec<u8>,
}

impl core::fmt::Debug for RgbPicture {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("RgbPicture")
            .field("width", &self.width)
            .field("height", &self.height)
            .finish_non_exhaustive()
    }
}

impl RgbPicture {
    /// A picture from its pixels; `None` when a side is 0 or `data` is not
    /// `3 * width * height` bytes.
    #[must_use]
    pub fn new(width: u32, height: u32, data: Vec<u8>) -> Option<Self> {
        let len = (width as usize)
            .checked_mul(height as usize)?
            .checked_mul(3)?;
        (width != 0 && height != 0 && data.len() == len).then_some(Self {
            width,
            height,
            data,
        })
    }

    /// The width in pixels.
    #[must_use]
    pub const fn width(&self) -> u32 {
        self.width
    }

    /// The height in pixels.
    #[must_use]
    pub const fn height(&self) -> u32 {
        self.height
    }

    /// The pixels: [`height`](Self::height) rows of
    /// `3 * `[`width`](Self::width) bytes.
    #[must_use]
    pub fn data(&self) -> &[u8] {
        &self.data
    }

    /// The pixel at (`x`, `y`) as red, green and blue; `None` outside the
    /// picture.
    #[must_use]
    pub fn pixel(&self, x: u32, y: u32) -> Option<(u8, u8, u8)> {
        if x >= self.width || y >= self.height {
            return None;
        }
        let at = (y as usize * self.width as usize + x as usize) * 3;
        let pixel = self.data.get(at..at + 3)?;
        Some((pixel[0], pixel[1], pixel[2]))
    }

    /// A copy scaled to `width` by `height` with the box filter.
    ///
    /// # Errors
    ///
    /// [`StillError::Empty`] when a side asked for is 0.
    pub fn scaled(&self, width: u32, height: u32) -> Result<Self, StillError> {
        if width == 0 || height == 0 {
            return Err(StillError::Empty { width, height });
        }
        let channel = |offset: usize| {
            let plane = Plane {
                data: &self.data,
                stride: self.width as usize * 3,
                step: 3,
                offset,
                width: self.width as usize,
                height: self.height as usize,
            };
            plane.scaled(width as usize, height as usize)
        };
        let (red, green, blue) = (channel(0)?, channel(1)?, channel(2)?);
        let mut data = Vec::with_capacity(red.len() * 3);
        for ((red, green), blue) in red.iter().zip(&green).zip(&blue) {
            data.extend_from_slice(&[*red, *green, *blue]);
        }
        Ok(Self {
            width,
            height,
            data,
        })
    }
}

/// A still as it is sent.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Still {
    /// The width in pixels.
    pub width: u32,
    /// The height in pixels.
    pub height: u32,
    /// The PNG.
    pub png: Bytes,
    /// How many times the picture was made smaller for the byte limit; 0
    /// for most pictures.
    pub steps: u32,
}

/// The size of the still of a `width` by `height` picture: fitted into the
/// bounds with its proportions kept, to the nearest pixel, and never
/// larger than the picture. A side is at least one pixel.
#[must_use]
pub fn still_size(width: u32, height: u32, bounds: StillBounds) -> (u32, u32) {
    let (max_width, max_height) = (bounds.max_width.max(1), bounds.max_height.max(1));
    let (width, height) = (width.max(1), height.max(1));
    if width <= max_width && height <= max_height {
        return (width, height);
    }
    let (w, h) = (u64::from(width), u64::from(height));
    let (mw, mh) = (u64::from(max_width), u64::from(max_height));
    // The side that overflows most decides; the other follows, rounded to
    // the nearest pixel.
    let (fit_w, fit_h) = if w * mh >= h * mw {
        (mw, (h * mw + w / 2) / w)
    } else {
        ((w * mh + h / 2) / h, mh)
    };
    let side = |value: u64, max: u32| u32::try_from(value).unwrap_or(max).clamp(1, max);
    (side(fit_w, max_width), side(fit_h, max_height))
}

/// One step smaller: [`STILL_STEP`] of each side, at least one pixel.
#[must_use]
pub fn smaller(width: u32, height: u32) -> (u32, u32) {
    let step = |side: u32| {
        let scaled = u64::from(side) * u64::from(STILL_STEP.0) / u64::from(STILL_STEP.1);
        u32::try_from(scaled).unwrap_or(side).max(1)
    };
    (step(width), step(height))
}

/// One plane of samples inside a buffer: `height` rows, `stride` bytes
/// from one row to the next, and in a row a sample every `step` bytes from
/// `offset`. A plane of I420 has step 1; the U samples of NV12 have step 2
/// and offset 0, the V samples offset 1; a channel of RGB has step 3.
#[derive(Clone, Copy)]
struct Plane<'a> {
    data: &'a [u8],
    stride: usize,
    step: usize,
    offset: usize,
    width: usize,
    height: usize,
}

/// The samples of the source that fall into sample `index` of `to`
/// samples: at least one. `from` and `to` are not 0.
const fn span(index: usize, from: usize, to: usize) -> (usize, usize) {
    let start = index * from / to;
    let end = (index + 1) * from / to;
    let end = if end > start { end } else { start + 1 };
    (start, if end > from { from } else { end })
}

impl Plane<'_> {
    /// The plane at `width` by `height` samples, each the mean of the
    /// samples of the source that fall into it (a box filter). A plane
    /// made larger repeats its samples.
    fn scaled(&self, width: usize, height: usize) -> Result<Vec<u8>, StillError> {
        if self.width == 0 || self.height == 0 || width == 0 || height == 0 {
            return Err(StillError::Empty {
                width: u32::try_from(width).unwrap_or(u32::MAX),
                height: u32::try_from(height).unwrap_or(u32::MAX),
            });
        }
        let columns: Vec<(usize, usize)> = (0..width).map(|x| span(x, self.width, width)).collect();
        let row_len = self.offset + (self.width - 1) * self.step + 1;
        let mut out = Vec::with_capacity(width * height);
        let mut sums = vec![0_u64; width];
        for y in 0..height {
            let (top, bottom) = span(y, self.height, height);
            sums.fill(0);
            for row in top..bottom {
                let start = row * self.stride;
                let samples = self
                    .data
                    .get(start..start + row_len)
                    .ok_or(StillError::ShortFrame)?;
                for (sum, &(left, right)) in sums.iter_mut().zip(&columns) {
                    let from = self.offset + left * self.step;
                    let to = self.offset + (right - 1) * self.step + 1;
                    // Within the row: `right` is at most the width.
                    let run = samples.get(from..to).ok_or(StillError::ShortFrame)?;
                    *sum += run
                        .iter()
                        .step_by(self.step)
                        .map(|sample| u64::from(*sample))
                        .sum::<u64>();
                }
            }
            let rows = bottom - top;
            out.extend(sums.iter().zip(&columns).map(|(sum, &(left, right))| {
                // At most 255 by construction: a mean of bytes.
                let count = (rows * (right - left)).max(1) as u64;
                u8::try_from((sum + count / 2) / count).unwrap_or(u8::MAX)
            }));
        }
        Ok(out)
    }
}

/// BT.709 limited-range Y, U and V as full-range red, green and blue: the
/// inverse of [`crate::preview::bt709_limited`], in 16-bit fixed point.
#[must_use]
pub fn rgb_of_bt709_limited(y: u8, u: u8, v: u8) -> (u8, u8, u8) {
    const SHIFT: i32 = 16;
    const HALF: i32 = 1 << (SHIFT - 1);
    // 255 / 219, then the BT.709 chroma terms times 255 / 224.
    const LUMA: i32 = 76_309;
    const RED_V: i32 = 117_489;
    const GREEN_U: i32 = 13_975;
    const GREEN_V: i32 = 34_925;
    const BLUE_U: i32 = 138_438;
    let (c, d, e) = (i32::from(y) - 16, i32::from(u) - 128, i32::from(v) - 128);
    let channel =
        |value: i32| u8::try_from(((value + HALF) >> SHIFT).clamp(0, 255)).unwrap_or(u8::MAX);
    (
        channel(LUMA * c + RED_V * e),
        channel(LUMA * c - GREEN_U * d - GREEN_V * e),
        channel(LUMA * c + BLUE_U * d),
    )
}

/// The picture of a frame in system memory at `width` by `height` pixels,
/// as RGB: every plane scaled with the box filter, then converted.
///
/// # Errors
///
/// [`StillError::NotInMemory`] for a frame on the GPU,
/// [`StillError::Empty`] for a side of 0.
pub fn picture_of(frame: &GpuFrame, width: u32, height: u32) -> Result<RgbPicture, StillError> {
    if width == 0 || height == 0 {
        return Err(StillError::Empty { width, height });
    }
    let (w, h) = (width as usize, height as usize);
    let (y, u, v) = match &frame.surface {
        Surface::I420(picture) => {
            let (luma_w, luma_h) = (picture.width() as usize, picture.height() as usize);
            let (chroma_w, chroma_h) = (
                picture.chroma_width() as usize,
                picture.chroma_height() as usize,
            );
            let plane = |data, width, height| Plane {
                data,
                stride: width,
                step: 1,
                offset: 0,
                width,
                height,
            };
            (
                plane(picture.y(), luma_w, luma_h).scaled(w, h)?,
                plane(picture.u(), chroma_w, chroma_h).scaled(w, h)?,
                plane(picture.v(), chroma_w, chroma_h).scaled(w, h)?,
            )
        }
        Surface::Nv12(picture) => {
            let stride = picture.stride();
            let luma = Plane {
                data: picture.y(),
                stride,
                step: 1,
                offset: 0,
                width: picture.width() as usize,
                height: picture.height() as usize,
            };
            let chroma = |offset| Plane {
                data: picture.uv(),
                stride,
                step: 2,
                offset,
                width: picture.width().div_ceil(2) as usize,
                height: picture.chroma_height() as usize,
            };
            (
                luma.scaled(w, h)?,
                chroma(0).scaled(w, h)?,
                chroma(1).scaled(w, h)?,
            )
        }
        other => return Err(StillError::NotInMemory(other.kind())),
    };
    let mut data = Vec::with_capacity(w * h * 3);
    for ((y, u), v) in y.iter().zip(&u).zip(&v) {
        let (red, green, blue) = rgb_of_bt709_limited(*y, *u, *v);
        data.extend_from_slice(&[red, green, blue]);
    }
    Ok(RgbPicture {
        width,
        height,
        data,
    })
}

/// The picture as a PNG: 8-bit RGB, no alpha, no further chunks.
///
/// # Errors
///
/// [`StillError::Encode`] when the encoder fails, which a picture in
/// memory and a buffer in memory give it no reason to.
pub fn encode_png(picture: &RgbPicture) -> Result<Vec<u8>, StillError> {
    // Half the pixels is a fair first guess for a screen.
    let mut out = Vec::with_capacity(picture.data.len() / 2);
    let mut encoder = png::Encoder::new(&mut out, picture.width, picture.height);
    encoder.set_color(png::ColorType::Rgb);
    encoder.set_depth(png::BitDepth::Eight);
    encoder.set_compression(png::Compression::Balanced);
    let mut writer = encoder.write_header()?;
    writer.write_image_data(&picture.data)?;
    writer.finish()?;
    Ok(out)
}

/// The still of a frame in system memory: scaled into the bounds, encoded
/// as a PNG, and made smaller in steps while the file is over the byte
/// limit.
///
/// # Errors
///
/// A [`StillError`]: the frame is on the GPU, has no pixels, or the file
/// is over the limit after [`MAX_STILL_STEPS`] steps.
pub fn still_png(frame: &GpuFrame, bounds: StillBounds) -> Result<Still, StillError> {
    if frame.width == 0 || frame.height == 0 {
        return Err(StillError::Empty {
            width: frame.width,
            height: frame.height,
        });
    }
    let (width, height) = still_size(frame.width, frame.height, bounds);
    let mut picture = picture_of(frame, width, height)?;
    let mut steps = 0;
    loop {
        let png = encode_png(&picture)?;
        if png.len() <= bounds.max_len {
            return Ok(Still {
                width: picture.width,
                height: picture.height,
                png: Bytes::from(png),
                steps,
            });
        }
        let (width, height) = smaller(picture.width, picture.height);
        if steps == MAX_STILL_STEPS || (width, height) == (picture.width, picture.height) {
            return Err(StillError::TooLarge {
                len: png.len(),
                steps,
                max: bounds.max_len,
            });
        }
        picture = picture.scaled(width, height)?;
        steps += 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::preview::bt709_limited;

    const BOUNDS: StillBounds = StillBounds::TRACK_PREVIEW;

    #[test]
    fn a_picture_is_fitted_with_its_proportions_and_never_enlarged() {
        // 16:9 at every size a screen has.
        assert_eq!(still_size(3840, 2160, BOUNDS), (640, 360));
        assert_eq!(still_size(2560, 1440, BOUNDS), (640, 360));
        assert_eq!(still_size(1920, 1080, BOUNDS), (640, 360));
        assert_eq!(still_size(1280, 720, BOUNDS), (640, 360));
        assert_eq!(still_size(640, 360, BOUNDS), (640, 360));
        // Wider than the bounds: the width decides.
        assert_eq!(still_size(5120, 1440, BOUNDS), (640, 180));
        assert_eq!(still_size(3440, 1440, BOUNDS), (640, 268));
        // Narrower: the height decides.
        assert_eq!(still_size(1080, 1920, BOUNDS), (203, 360));
        assert_eq!(still_size(1600, 1200, BOUNDS), (480, 360));
        assert_eq!(still_size(1000, 1000, BOUNDS), (360, 360));
        // Never larger than the picture.
        assert_eq!(still_size(320, 180, BOUNDS), (320, 180));
        assert_eq!(still_size(100, 300, BOUNDS), (100, 300));
        assert_eq!(still_size(640, 100, BOUNDS), (640, 100));
        // A side is at least one pixel.
        assert_eq!(still_size(8192, 2, BOUNDS), (640, 1));
        assert_eq!(still_size(0, 0, BOUNDS), (1, 1));
    }

    #[test]
    fn a_fitted_size_is_within_the_bounds_whatever_the_picture() {
        for width in (1..=8192).step_by(37) {
            for height in (1..=8192).step_by(53) {
                let (w, h) = still_size(width, height, BOUNDS);
                assert!((1..=640).contains(&w) && (1..=360).contains(&h));
                assert!(w <= width && h <= height, "{width}x{height}");
                // One side reaches its bound, or nothing was scaled.
                assert!(w == 640 || h == 360 || (w, h) == (width, height));
            }
        }
    }

    #[test]
    fn a_step_is_three_quarters_of_each_side() {
        assert_eq!(smaller(640, 360), (480, 270));
        assert_eq!(smaller(480, 270), (360, 202));
        assert_eq!(smaller(1, 1), (1, 1));
        // The steps there are leave a picture that fits as plain pixels.
        let (mut width, mut height) = (640, 360);
        for _ in 0..MAX_STILL_STEPS {
            (width, height) = smaller(width, height);
        }
        assert!((width as usize) * (height as usize) * 3 < BOUNDS.max_len / 8);
    }

    #[test]
    fn the_colours_come_back_from_bt709() {
        for (red, green, blue) in [
            (255, 255, 255),
            (0, 0, 0),
            (255, 0, 0),
            (0, 255, 0),
            (0, 0, 255),
            (128, 128, 128),
            (200, 100, 50),
        ] {
            let (y, u, v) = bt709_limited(red, green, blue);
            let (r, g, b) = rgb_of_bt709_limited(y, u, v);
            for (got, want) in [(r, red), (g, green), (b, blue)] {
                assert!(
                    got.abs_diff(want) <= 2,
                    "{red},{green},{blue} came back as {r},{g},{b}"
                );
            }
        }
        // Samples outside the nominal range do not wrap.
        assert_eq!(rgb_of_bt709_limited(0, 128, 128), (0, 0, 0));
        assert_eq!(rgb_of_bt709_limited(255, 128, 128), (255, 255, 255));
    }

    #[test]
    fn the_box_filter_averages_what_falls_into_a_pixel() {
        // Four by two samples become two by one: the mean of each square.
        let data = [10, 30, 100, 200, 20, 40, 100, 200];
        let plane = Plane {
            data: &data,
            stride: 4,
            step: 1,
            offset: 0,
            width: 4,
            height: 2,
        };
        assert_eq!(plane.scaled(2, 1).expect("scales"), [25, 150]);
        // The same size is a copy; a larger one repeats.
        assert_eq!(plane.scaled(4, 2).expect("scales"), data);
        assert_eq!(
            plane.scaled(8, 2).expect("scales")[..8],
            [10, 10, 30, 30, 100, 100, 200, 200]
        );
        // Interleaved samples: every second byte from an offset.
        let odd = Plane {
            step: 2,
            offset: 1,
            width: 2,
            ..plane
        };
        assert_eq!(odd.scaled(1, 1).expect("scales"), [118]);
        // A buffer shorter than its size is an error, not a panic.
        let short = Plane { height: 3, ..plane };
        assert!(matches!(short.scaled(2, 3), Err(StillError::ShortFrame)));
    }
}
