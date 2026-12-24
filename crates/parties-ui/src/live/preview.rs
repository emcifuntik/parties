//! The picture of an image in a message: from the file the engine fetched
//! to the small copy the window draws.
//!
//! The file is whatever a member uploaded and whatever a server sent for
//! it. Its bytes have the hash of its record, and that is all that is
//! known: the name and the media type of the record are words of a
//! server. So:
//!
//! - **What it is, is read from its bytes.** The first bytes say whether it
//!   is a PNG, a JPEG, a GIF or a WebP ([`kind_of`]), and it is decoded as
//!   that or not at all. A file that says "image/png" and is something
//!   else gets no picture.
//! - **Decoding is bounded.** A file that states more than
//!   [`MAX_PREVIEW_SIDE`] pixels a side, or whose pixels would take more
//!   than [`MAX_PREVIEW_DECODE_BYTES`], is not decoded ([`allowed`]); the
//!   decoder is held to the same bounds, so a header that lies does not
//!   get further than its first allocation.
//! - **What is kept is small.** The picture is cut to the shape of the
//!   frame a message draws it in, around its middle, and scaled down to
//!   [`PREVIEW_BOX`]; it is never scaled up. The copy is encoded again, as
//!   a PNG when it has transparency and fits, as a JPEG otherwise, in at
//!   most [`MAX_PREVIEW_PICTURE_BYTES`]. The window is given that copy and
//!   never the file.
//! - **An animation is its first picture.**
//! - **A picture that says how it is to be turned is turned** (the
//!   orientation of EXIF), before it is cut.
//!
//! The picture of the viewer is made by the same rules, at its own size as
//! far as [`MAX_FULL_PICTURE_BYTES`] allow ([`make_full`]).
//!
//! Both decode, so they are for a thread that may work for a while: the
//! driver calls them on the blocking pool. Each is called for one file at a
//! time, and the two may run at the same time.

use std::io::Cursor;

use image::codecs::jpeg::JpegEncoder;
use image::codecs::png::PngEncoder;
use image::metadata::Orientation;
use image::{DynamicImage, ImageDecoder, ImageFormat, ImageReader, Limits, RgbaImage, imageops};

use super::limits::{
    MAX_FULL_PICTURE_BYTES, MAX_PREVIEW_DECODE_BYTES, MAX_PREVIEW_PICTURE_BYTES, MAX_PREVIEW_SIDE,
    PREVIEW_BOX, SMALLEST_FULL_SIDE,
};
use super::picture::{has_transparency, on_white};
use crate::model::Picture;

/// The qualities a JPEG is tried at, best first, until it fits.
const JPEG_QUALITIES: [u8; 4] = [85, 70, 55, 40];

/// The kind of picture the bytes of a file are, by their first bytes: one
/// of the four the window shows, or `None`.
pub fn kind_of(bytes: &[u8]) -> Option<ImageFormat> {
    image::guess_format(bytes).ok().filter(|format| {
        matches!(
            format,
            ImageFormat::Png | ImageFormat::Jpeg | ImageFormat::Gif | ImageFormat::WebP
        )
    })
}

/// Whether a picture of this size is decoded: no side is empty or longer
/// than [`MAX_PREVIEW_SIDE`], and its pixels take no more than
/// [`MAX_PREVIEW_DECODE_BYTES`].
pub fn allowed(width: u32, height: u32, decoded_bytes: u64) -> bool {
    (1..=MAX_PREVIEW_SIDE).contains(&width)
        && (1..=MAX_PREVIEW_SIDE).contains(&height)
        && decoded_bytes <= MAX_PREVIEW_DECODE_BYTES
}

/// The part of a picture of `width` by `height` pixels that is kept, and
/// the size it is scaled to: the largest part around the middle that has
/// the shape of the frame, at the size of [`PREVIEW_BOX`] or at its own
/// when it is smaller. Left, top, width and height of the part, then the
/// width and the height of the copy; none of them is ever 0.
pub fn kept_part(width: u32, height: u32) -> ((u32, u32, u32, u32), (u32, u32)) {
    let (width, height) = (u64::from(width.max(1)), u64::from(height.max(1)));
    let (box_width, box_height) = (u64::from(PREVIEW_BOX.0), u64::from(PREVIEW_BOX.1));
    // Wider than the frame: the whole height, and as much width as its
    // shape takes. Otherwise the whole width.
    let (part_width, part_height) = if width * box_height > height * box_width {
        ((height * box_width / box_height).max(1), height)
    } else {
        (width, (width * box_height / box_width).max(1))
    };
    let narrow = |value: u64| u32::try_from(value).unwrap_or(u32::MAX);
    let part = (
        narrow((width - part_width) / 2),
        narrow((height - part_height) / 2),
        narrow(part_width),
        narrow(part_height),
    );
    let copy = if part_width > box_width {
        PREVIEW_BOX
    } else {
        (part.2, part.3)
    };
    (part, copy)
}

fn limits() -> Limits {
    let mut limits = Limits::default();
    limits.max_image_width = Some(MAX_PREVIEW_SIDE);
    limits.max_image_height = Some(MAX_PREVIEW_SIDE);
    limits.max_alloc = Some(MAX_PREVIEW_DECODE_BYTES);
    limits
}

/// The pixels of a file, turned as the file says, when it is a picture
/// the window shows and within the bounds.
fn decode(bytes: &[u8]) -> Option<DynamicImage> {
    let mut reader = ImageReader::with_format(Cursor::new(bytes), kind_of(bytes)?);
    reader.limits(limits());
    let mut decoder = reader.into_decoder().ok()?;
    let (width, height) = decoder.dimensions();
    if !allowed(width, height, decoder.total_bytes()) {
        return None;
    }
    // A file that does not say is as its pixels lie.
    let orientation = decoder.orientation().unwrap_or(Orientation::NoTransforms);
    let mut picture = DynamicImage::from_decoder(decoder).ok()?;
    picture.apply_orientation(orientation);
    Some(picture)
}

/// The copy of `picture` a message draws, encoded: a PNG when it has
/// transparency and fits, a JPEG on white otherwise, at the best quality
/// that fits.
fn encode(picture: &RgbaImage) -> Option<Vec<u8>> {
    if has_transparency(picture) {
        let mut png = Vec::new();
        if DynamicImage::ImageRgba8(picture.clone())
            .write_with_encoder(PngEncoder::new(&mut png))
            .is_ok()
            && png.len() <= MAX_PREVIEW_PICTURE_BYTES
        {
            return Some(png);
        }
    }
    let flat = on_white(picture);
    JPEG_QUALITIES.into_iter().find_map(|quality| {
        let mut jpeg = Vec::new();
        flat.write_with_encoder(JpegEncoder::new_with_quality(&mut jpeg, quality))
            .ok()
            .filter(|()| jpeg.len() <= MAX_PREVIEW_PICTURE_BYTES)
            .map(|()| jpeg)
    })
}

/// Makes the picture a message draws for an image out of the bytes of its
/// file. `None` for a file that is no picture the window shows, whatever
/// its record says, and for one beyond the bounds: it stays a file card.
pub fn make(bytes: &[u8]) -> Option<Picture> {
    let picture = decode(bytes)?;
    let ((left, top, width, height), (copy_width, copy_height)) =
        kept_part(picture.width(), picture.height());
    let part = picture.crop_imm(left, top, width, height);
    let copy = if (copy_width, copy_height) == (width, height) {
        part
    } else {
        part.thumbnail_exact(copy_width, copy_height)
    };
    encode(&copy.into_rgba8()).map(Picture::from_bytes)
}

/// The sizes a picture of `size` is kept at for the viewer: its own, half
/// of it, half of that and so on down to [`SMALLEST_FULL_SIDE`]. No side is
/// ever 0.
fn halves(size: (u32, u32)) -> impl Iterator<Item = (u32, u32)> {
    core::iter::successors(Some(size), |(width, height)| {
        let (width, height) = (width / 2, height / 2);
        (width.max(height) >= SMALLEST_FULL_SIDE).then(|| (width.max(1), height.max(1)))
    })
}

/// The largest size a picture of `size` may have in the viewer: its own, or
/// the first half of it that takes no more than [`MAX_FULL_PICTURE_BYTES`]
/// with its own halves.
fn full_size(size: (u32, u32)) -> (u32, u32) {
    let taken = |size| {
        halves(size)
            .map(|(width, height)| u64::from(width) * u64::from(height) * 4)
            .sum::<u64>()
    };
    halves(size)
        .find(|half| taken(*half) <= MAX_FULL_PICTURE_BYTES)
        .unwrap_or((1, 1))
}

/// Makes the picture the viewer draws out of the bytes of a file: its
/// pixels, turned as the file says, and the same at half the size, at half
/// of that and so on, largest first and never none. All of them together
/// take no more than [`MAX_FULL_PICTURE_BYTES`]; a picture that would take
/// more has its half for the largest. `None` for a file that is no picture
/// the window shows and for one beyond the bounds of decoding, which are
/// those of [`make`].
///
/// The toolkit draws a picture from the nearest of its pixels, so a large
/// one is drawn from the copy that is a little larger than its place.
pub fn make_full(bytes: &[u8]) -> Option<Vec<RgbaImage>> {
    let decoded = decode(bytes)?;
    let own = (decoded.width(), decoded.height());
    let (width, height) = full_size(own);
    // Made smaller as the file has its pixels, before they take four bytes.
    let largest = if (width, height) == own {
        decoded
    } else {
        let smaller = decoded.thumbnail_exact(width, height);
        drop(decoded);
        smaller
    };
    let mut sizes = vec![largest.into_rgba8()];
    for (width, height) in halves((width, height)).skip(1) {
        let half = sizes
            .last()
            .map(|last| imageops::thumbnail(last, width, height));
        sizes.extend(half);
    }
    Some(sizes)
}

#[cfg(test)]
mod tests {
    use image::codecs::gif::{GifEncoder, Repeat};
    use image::{Delay, Frame, ImageEncoder, Rgba};

    use super::*;

    /// A picture of `width` by `height` pixels: red grows to the right,
    /// green downwards, and `alpha` is how solid every pixel is.
    fn gradient(width: u32, height: u32, alpha: u8) -> RgbaImage {
        RgbaImage::from_fn(width, height, |x, y| {
            Rgba([
                u8::try_from(x * 255 / width.max(2).saturating_sub(1)).unwrap_or(u8::MAX),
                u8::try_from(y * 255 / height.max(2).saturating_sub(1)).unwrap_or(u8::MAX),
                40,
                alpha,
            ])
        })
    }

    fn encoded(picture: RgbaImage, format: ImageFormat) -> Vec<u8> {
        let mut bytes = Vec::new();
        let picture = DynamicImage::ImageRgba8(picture);
        // A JPEG has no place for how solid a pixel is.
        let picture = if format == ImageFormat::Jpeg {
            DynamicImage::ImageRgb8(picture.into_rgb8())
        } else {
            picture
        };
        picture
            .write_to(&mut Cursor::new(&mut bytes), format)
            .expect("an encoded picture");
        bytes
    }

    fn shown(picture: &Picture) -> (ImageFormat, RgbaImage) {
        let format = image::guess_format(&picture.bytes).expect("a known format");
        let pixels = image::load_from_memory(&picture.bytes).expect("a picture");
        (format, pixels.into_rgba8())
    }

    #[test]
    fn the_middle_of_a_picture_is_kept_in_the_shape_of_the_frame() {
        // Wider than the frame: the whole height.
        assert_eq!(kept_part(2000, 560), ((504, 0, 992, 560), (496, 280)));
        // Taller: the whole width.
        assert_eq!(kept_part(992, 2000), ((0, 720, 992, 560), (496, 280)));
        // The shape of the frame already.
        assert_eq!(kept_part(496, 280), ((0, 0, 496, 280), (496, 280)));
        // Smaller than the frame: cut, and not scaled up.
        assert_eq!(kept_part(60, 40), ((0, 3, 60, 33), (60, 33)));
        // A line of pixels, either way, is still a picture.
        assert_eq!(kept_part(8192, 1), ((4095, 0, 1, 1), (1, 1)));
        assert_eq!(kept_part(1, 8192), ((0, 4095, 1, 1), (1, 1)));
        assert_eq!(kept_part(0, 0), ((0, 0, 1, 1), (1, 1)));
        // Whatever the size, the part lies inside the picture and the
        // copy inside the box.
        for (width, height) in [(1, 1), (17, 1000), (4096, 3), (8192, 8192), (497, 281)] {
            let ((left, top, part_width, part_height), (copy_width, copy_height)) =
                kept_part(width, height);
            assert!(part_width >= 1 && part_height >= 1, "{width}x{height}");
            assert!(left + part_width <= width && top + part_height <= height);
            assert!(copy_width <= PREVIEW_BOX.0 && copy_height <= PREVIEW_BOX.1);
            assert!(copy_width <= part_width && copy_height <= part_height);
        }
    }

    #[test]
    fn a_large_picture_becomes_a_small_copy_of_its_middle() {
        let file = encoded(gradient(1984, 560, 255), ImageFormat::Png);
        let picture = make(&file).expect("a picture");
        assert!(picture.bytes.len() <= MAX_PREVIEW_PICTURE_BYTES);
        let (format, pixels) = shown(&picture);
        // Nothing lets anything through: a JPEG.
        assert_eq!(format, ImageFormat::Jpeg);
        assert_eq!((pixels.width(), pixels.height()), PREVIEW_BOX);
        // The middle half of the width: red runs from a quarter to three
        // quarters, green the whole way down.
        let left = pixels.get_pixel(2, 140).0;
        let right = pixels.get_pixel(493, 140).0;
        assert!((50..=80).contains(&left[0]), "{left:?}");
        assert!((175..=205).contains(&right[0]), "{right:?}");
        assert!(pixels.get_pixel(248, 2).0[1] < 12);
        assert!(pixels.get_pixel(248, 277).0[1] > 243);
    }

    #[test]
    fn transparency_is_kept_and_a_small_picture_is_not_scaled_up() {
        let file = encoded(gradient(60, 40, 128), ImageFormat::Png);
        let (format, pixels) = shown(&make(&file).expect("a picture"));
        assert_eq!(format, ImageFormat::Png);
        assert_eq!((pixels.width(), pixels.height()), (60, 33));
        assert_eq!(pixels.get_pixel(10, 10).0[3], 128);
    }

    #[test]
    fn a_picture_that_does_not_compress_still_fits() {
        // Noise that lets some of what is behind it through: a pattern no
        // encoder finds anything in, and one a PNG is too large for.
        let mut state = 0x2545_f491_4f6c_dd1d_u64;
        let noise = RgbaImage::from_fn(1200, 700, |_, _| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            let bytes = state.to_le_bytes();
            Rgba([bytes[0], bytes[1], bytes[2], bytes[3] | 0x80])
        });
        let picture = make(&encoded(noise, ImageFormat::Png)).expect("a picture");
        assert!(
            picture.bytes.len() <= MAX_PREVIEW_PICTURE_BYTES,
            "{} bytes",
            picture.bytes.len()
        );
        let (_, pixels) = shown(&picture);
        assert_eq!((pixels.width(), pixels.height()), PREVIEW_BOX);
    }

    #[test]
    fn what_a_file_is_is_read_from_its_bytes() {
        // Each of the four kinds is one, whatever anybody calls the file.
        let jpeg = encoded(gradient(300, 200, 255), ImageFormat::Jpeg);
        assert_eq!(kind_of(&jpeg), Some(ImageFormat::Jpeg));
        assert!(make(&jpeg).is_some());
        let png = encoded(gradient(300, 200, 255), ImageFormat::Png);
        assert_eq!(kind_of(&png), Some(ImageFormat::Png));
        // Text, nothing, and the head of a picture with nothing behind it.
        assert_eq!(kind_of(b"just some text, called picture.png"), None);
        assert!(make(b"just some text, called picture.png").is_none());
        assert!(make(&[]).is_none());
        assert!(make(&png[..24]).is_none());
        // A picture of a kind the window does not show in a message: a
        // bitmap by its first bytes.
        let mut bitmap = b"BM".to_vec();
        bitmap.extend_from_slice(&[0; 64]);
        assert_eq!(kind_of(&bitmap), None);
        assert!(make(&bitmap).is_none());
        // A PNG that is broken behind its head is no picture either.
        let mut broken = png.clone();
        let middle = broken.len() / 2;
        broken.truncate(middle);
        assert!(make(&broken).is_none());
    }

    #[test]
    fn a_picture_beyond_the_bounds_is_not_decoded() {
        assert!(allowed(1, 1, 4));
        assert!(allowed(
            MAX_PREVIEW_SIDE,
            1,
            4 * u64::from(MAX_PREVIEW_SIDE)
        ));
        assert!(!allowed(0, 10, 0));
        assert!(!allowed(10, 0, 0));
        assert!(!allowed(MAX_PREVIEW_SIDE + 1, 1, 4));
        assert!(!allowed(1, MAX_PREVIEW_SIDE + 1, 4));
        assert!(allowed(4000, 3000, 4000 * 3000 * 3));
        assert!(!allowed(
            MAX_PREVIEW_SIDE,
            MAX_PREVIEW_SIDE,
            4 * u64::from(MAX_PREVIEW_SIDE) * u64::from(MAX_PREVIEW_SIDE)
        ));
        // A real file one pixel too wide: small to store, refused all the
        // same.
        let wide = encoded(gradient(MAX_PREVIEW_SIDE + 1, 1, 255), ImageFormat::Png);
        assert!(make(&wide).is_none());
        let fits = encoded(gradient(MAX_PREVIEW_SIDE, 1, 255), ImageFormat::Png);
        assert!(make(&fits).is_some());
    }

    #[test]
    fn the_viewer_is_given_all_of_a_picture_and_smaller_ones() {
        let sizes = |width, height| -> Vec<(u32, u32)> {
            let file = encoded(gradient(width, height, 255), ImageFormat::Png);
            let made = make_full(&file).expect("a picture");
            made.iter()
                .map(|size| (size.width(), size.height()))
                .collect()
        };
        assert_eq!(sizes(1376, 768), [(1376, 768), (688, 384), (344, 192)]);
        // A small one is there once, and a line keeps a side.
        assert_eq!(sizes(96, 40), [(96, 40)]);
        assert_eq!(sizes(1, 1100), [(1, 1100), (1, 550), (1, 275)]);
        // Whole: the corners are the corners of the file, in every size.
        let file = encoded(gradient(1984, 560, 255), ImageFormat::Png);
        for size in make_full(&file).expect("a picture") {
            let (right, bottom) = (size.width() - 1, size.height() - 1);
            let first = size.get_pixel(0, 0).0;
            let last = size.get_pixel(right, bottom).0;
            assert!(first[0] < 4 && first[1] < 4, "{first:?}");
            assert!(last[0] > 251 && last[1] > 251, "{last:?}");
        }
        // The bounds are those of the small copy, and so is what counts as
        // a picture.
        let wide = encoded(gradient(MAX_PREVIEW_SIDE + 1, 1, 255), ImageFormat::Png);
        assert!(make_full(&wide).is_none());
        assert!(make_full(b"just some text, called picture.png").is_none());
        assert!(make_full(&file[..file.len() / 2]).is_none());
    }

    /// A grey picture takes one byte a pixel in its file and four as the
    /// window is given it.
    #[test]
    fn a_large_grey_picture_is_kept_within_the_bound() {
        let (width, height) = (8192, 4096);
        let grey = image::GrayImage::from_pixel(width, height, image::Luma([90]));
        let mut file = Vec::new();
        DynamicImage::ImageLuma8(grey)
            .write_to(&mut Cursor::new(&mut file), ImageFormat::Png)
            .expect("an encoded picture");
        let made = make_full(&file).expect("a picture");
        let bytes: usize = made.iter().map(|size| size.as_raw().len()).sum();
        assert!(bytes as u64 <= MAX_FULL_PICTURE_BYTES, "{bytes}");
        // Half the size is there, and is the picture.
        assert_eq!((made[0].width(), made[0].height()), (4096, 2048));
        assert_eq!(made[0].get_pixel(4095, 2047).0, [90, 90, 90, 255]);
    }

    #[test]
    fn a_picture_is_kept_at_the_largest_size_that_fits_with_its_halves() {
        // A photograph of 24 megapixels, and one of 33.
        assert_eq!(full_size((6000, 4000)), (6000, 4000));
        assert_eq!(full_size((8192, 4096)), (4096, 2048));
        // The most pixels there may be, in one byte each.
        assert_eq!(full_size((8192, 8192)), (4096, 4096));
        // A line of pixels, and nothing that is ever empty.
        assert_eq!(full_size((8192, 1)), (8192, 1));
        assert!(halves((8192, 1)).all(|size| size.1 == 1));
        assert_eq!(halves((1024, 600)).last(), Some((256, 150)));
        assert_eq!(halves((1, 1)).count(), 1);
    }

    #[test]
    fn an_animation_is_its_first_picture() {
        let red = RgbaImage::from_pixel(64, 36, Rgba([255, 0, 0, 255]));
        let blue = RgbaImage::from_pixel(64, 36, Rgba([0, 0, 255, 255]));
        let mut file = Vec::new();
        {
            let mut encoder = GifEncoder::new(&mut file);
            encoder.set_repeat(Repeat::Infinite).expect("a repeat");
            let delay = Delay::from_numer_denom_ms(100, 1);
            for picture in [red, blue] {
                encoder
                    .encode_frame(Frame::from_parts(picture, 0, 0, delay))
                    .expect("a frame");
            }
        }
        assert_eq!(kind_of(&file), Some(ImageFormat::Gif));
        let (_, pixels) = shown(&make(&file).expect("a picture"));
        let middle = pixels.get_pixel(32, 18).0;
        assert!(middle[0] > 200 && middle[2] < 60, "{middle:?}");
    }

    /// The orientation of EXIF as the block a JPEG carries: one entry,
    /// tag 0x0112, a short.
    fn exif(orientation: u8) -> Vec<u8> {
        let mut block = b"II\x2a\x00\x08\x00\x00\x00".to_vec();
        block.extend_from_slice(&[1, 0]);
        block.extend_from_slice(&[0x12, 0x01, 3, 0, 1, 0, 0, 0, orientation, 0, 0, 0]);
        block.extend_from_slice(&[0, 0, 0, 0]);
        block
    }

    #[test]
    fn a_picture_is_turned_as_its_file_says() {
        // Red on the left, blue on the right, as the pixels lie.
        let lying = image::RgbImage::from_fn(400, 200, |x, _| {
            if x < 200 {
                image::Rgb([255, 0, 0])
            } else {
                image::Rgb([0, 0, 255])
            }
        });
        let file = |orientation: Option<u8>| {
            let mut bytes = Vec::new();
            let mut encoder = JpegEncoder::new_with_quality(&mut bytes, 95);
            if let Some(orientation) = orientation {
                encoder
                    .set_exif_metadata(exif(orientation))
                    .expect("the encoder takes EXIF");
            }
            encoder
                .write_image(&lying, 400, 200, image::ExtendedColorType::Rgb8)
                .expect("a JPEG");
            bytes
        };
        let red = |pixel: [u8; 4]| pixel[0] > 180 && pixel[2] < 80;
        let blue = |pixel: [u8; 4]| pixel[2] > 180 && pixel[0] < 80;

        // As it lies: red left, blue right.
        let (_, plain) = shown(&make(&file(None)).expect("a picture"));
        assert!(plain.width() > plain.height());
        assert!(red(plain.get_pixel(5, plain.height() / 2).0));
        assert!(blue(
            plain.get_pixel(plain.width() - 5, plain.height() / 2).0
        ));

        // Turned a quarter clockwise (6): what was left is on top. The
        // picture is upright then, and the frame keeps its middle.
        let (_, turned) = shown(&make(&file(Some(6))).expect("a picture"));
        let across = turned.width() / 2;
        assert!(red(turned.get_pixel(across, 2).0));
        assert!(blue(turned.get_pixel(across, turned.height() - 3).0));
    }
}
