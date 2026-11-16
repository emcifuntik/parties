//! The user's picture: from the file they chose to the square that is
//! kept.
//!
//! The engine takes a profile picture cropped and encoded: 256 by 256
//! pixels, JPEG or PNG, at most 128 KiB. This module makes that out of the
//! file the user chose and of what the "Adjust your picture" dialog holds.
//! The arithmetic of the square ([`kept_square`]) is apart from the pixels
//! ([`cut`]), so that it is tested without a picture.
//!
//! The decoder and the two encoders are those of the `image` crate, which
//! the window draws pictures with already.
//!
//! A file is untrusted input here as everywhere: it may be none of what its
//! name says. Its length is bounded before it is read
//! ([`MAX_PICTURE_FILE_BYTES`]), its size in pixels before it is decoded
//! ([`MAX_PICTURE_FILE_SIDE`]), and decoding it never takes more memory
//! than [`MAX_DECODE_BYTES`].

use std::io::Cursor;
use std::path::Path;

use image::codecs::jpeg::JpegEncoder;
use image::codecs::png::PngEncoder;
use image::imageops::FilterType;
use image::{DynamicImage, ImageReader, Limits, RgbImage, RgbaImage};
use parties_proto::limits::MAX_PICTURE_LEN;

use super::limits::{MAX_DECODE_BYTES, MAX_PICTURE_FILE_BYTES, MAX_PICTURE_FILE_SIDE};
use crate::model::{Picture, PictureCrop};

/// The sentence for a file that is no picture.
const NOT_A_PICTURE: &str = "That file is not a picture this client can read.";

/// The qualities a JPEG is tried at, best first, until it fits.
const JPEG_QUALITIES: [u8; 5] = [90, 80, 70, 55, 40];

fn limits() -> Limits {
    let mut limits = Limits::default();
    limits.max_image_width = Some(MAX_PICTURE_FILE_SIDE);
    limits.max_image_height = Some(MAX_PICTURE_FILE_SIDE);
    limits.max_alloc = Some(MAX_DECODE_BYTES);
    limits
}

fn reader(bytes: &[u8]) -> Result<ImageReader<Cursor<&[u8]>>, String> {
    let mut reader = ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .map_err(|_| NOT_A_PICTURE.to_owned())?;
    reader.limits(limits());
    Ok(reader)
}

/// The size of a picture in pixels, from the head of its file.
///
/// # Errors
///
/// The sentence the window shows for a file that is no picture, or one
/// with more pixels than the client decodes.
pub fn size_of(bytes: &[u8]) -> Result<(u32, u32), String> {
    let (width, height) = reader(bytes)?
        .into_dimensions()
        .map_err(|_| NOT_A_PICTURE.to_owned())?;
    if width == 0 || height == 0 {
        return Err(NOT_A_PICTURE.to_owned());
    }
    if width > MAX_PICTURE_FILE_SIDE || height > MAX_PICTURE_FILE_SIDE {
        return Err(format!(
            "That picture is too large: {width} by {height} pixels. The most is \
             {MAX_PICTURE_FILE_SIDE} a side."
        ));
    }
    Ok((width, height))
}

/// Reads the file the user chose: the picture, and its size in pixels.
///
/// # Errors
///
/// The sentence the window shows for a file that cannot be read, is too
/// long, or is no picture.
pub fn read(path: &Path) -> Result<(Picture, (u32, u32)), String> {
    let unreadable = || "That file could not be read.".to_owned();
    let length = std::fs::metadata(path).map_err(|_| unreadable())?.len();
    if length > MAX_PICTURE_FILE_BYTES {
        return Err("That file is too large for a picture.".to_owned());
    }
    let bytes = std::fs::read(path).map_err(|_| unreadable())?;
    // The file may have grown since it was measured.
    if u64::try_from(bytes.len()).unwrap_or(u64::MAX) > MAX_PICTURE_FILE_BYTES {
        return Err("That file is too large for a picture.".to_owned());
    }
    let size = size_of(&bytes)?;
    Ok((Picture::from_bytes(bytes), size))
}

/// The square of a picture that is kept, in whole pixels: its left edge,
/// its top edge and its side. It lies inside the picture whatever the
/// dialog holds, and is never empty.
pub fn kept_square(crop: &PictureCrop) -> (u32, u32, u32) {
    let (width, height) = (crop.width.max(1), crop.height.max(1));
    let region = crop.region();
    let short = width.min(height);
    // A value that is not a number is nowhere: the whole short side, from
    // the corner.
    let whole = |value: f32, most: u32| {
        if value.is_finite() {
            // In range by the clamp, so the cast cuts nothing off.
            value.round().clamp(0.0, most as f32) as u32
        } else {
            0
        }
    };
    let side = whole(region.side, short).max(1);
    (
        whole(region.x, width - side),
        whole(region.y, height - side),
        side,
    )
}

/// Whether any pixel lets what is behind it through.
pub(super) fn has_transparency(picture: &RgbaImage) -> bool {
    picture.pixels().any(|pixel| pixel.0[3] != u8::MAX)
}

/// The picture on white: what a format without transparency keeps of it.
pub(super) fn on_white(picture: &RgbaImage) -> RgbImage {
    let mut flat = RgbImage::new(picture.width(), picture.height());
    for (from, to) in picture.pixels().zip(flat.pixels_mut()) {
        let alpha = u32::from(from.0[3]);
        for channel in 0..3 {
            let mixed = (u32::from(from.0[channel]) * alpha + 255 * (255 - alpha) + 127) / 255;
            to.0[channel] = u8::try_from(mixed).unwrap_or(u8::MAX);
        }
    }
    flat
}

/// Cuts the square the dialog holds out of its picture, scales it to the
/// side a profile picture has, and encodes it: as a PNG when it has
/// transparency and fits, as a JPEG otherwise, at the best quality that
/// fits a profile picture.
///
/// # Errors
///
/// The sentence the window shows when the file is no picture after all, or
/// cannot be made small enough.
pub fn cut(crop: &PictureCrop) -> Result<Vec<u8>, String> {
    let decoded = reader(&crop.source.bytes)?
        .decode()
        .map_err(|_| NOT_A_PICTURE.to_owned())?;
    // The dialog measured the file it shows; the square is cut out of the
    // pixels that are really there.
    let measured = PictureCrop {
        width: decoded.width(),
        height: decoded.height(),
        ..crop.clone()
    };
    let (x, y, side) = kept_square(&measured);
    let saved = PictureCrop::SAVED_SIDE;
    let square: RgbaImage = decoded
        .crop_imm(x, y, side, side)
        .resize_exact(saved, saved, FilterType::CatmullRom)
        .into_rgba8();

    let too_large = || "The picture could not be made small enough.".to_owned();
    if has_transparency(&square) {
        let mut png = Vec::new();
        if DynamicImage::ImageRgba8(square.clone())
            .write_with_encoder(PngEncoder::new(&mut png))
            .is_ok()
            && png.len() <= MAX_PICTURE_LEN
        {
            return Ok(png);
        }
    }
    let flat = on_white(&square);
    for quality in JPEG_QUALITIES {
        let mut jpeg = Vec::new();
        if flat
            .write_with_encoder(JpegEncoder::new_with_quality(&mut jpeg, quality))
            .is_ok()
            && jpeg.len() <= MAX_PICTURE_LEN
        {
            return Ok(jpeg);
        }
    }
    Err(too_large())
}

#[cfg(test)]
mod tests {
    use image::{ImageFormat, Rgba};

    use super::*;

    fn crop(width: u32, height: u32) -> PictureCrop {
        PictureCrop::new(Picture::from_bytes(vec![1, 2, 3]), (width, height))
    }

    /// A picture of `width` by `height` pixels as a PNG: red grows to the
    /// right, green downwards, and `alpha` is how solid every pixel is.
    fn png(width: u32, height: u32, alpha: u8) -> Vec<u8> {
        let picture = RgbaImage::from_fn(width, height, |x, y| {
            Rgba([
                u8::try_from(x * 255 / width.max(2).saturating_sub(1)).unwrap_or(u8::MAX),
                u8::try_from(y * 255 / height.max(2).saturating_sub(1)).unwrap_or(u8::MAX),
                40,
                alpha,
            ])
        });
        let mut bytes = Vec::new();
        DynamicImage::ImageRgba8(picture)
            .write_to(&mut Cursor::new(&mut bytes), ImageFormat::Png)
            .expect("a PNG");
        bytes
    }

    fn decode(bytes: &[u8]) -> (ImageFormat, RgbaImage) {
        let format = image::guess_format(bytes).expect("a known format");
        let picture = image::load_from_memory(bytes).expect("a picture");
        (format, picture.into_rgba8())
    }

    #[test]
    fn the_whole_short_side_is_kept_around_the_middle() {
        assert_eq!(kept_square(&crop(600, 400)), (100, 0, 400));
        assert_eq!(kept_square(&crop(300, 900)), (0, 300, 300));
        assert_eq!(kept_square(&crop(256, 256)), (0, 0, 256));
    }

    #[test]
    fn zooming_and_moving_keep_the_square_inside_the_picture() {
        // Twice as close, around the middle.
        assert_eq!(
            kept_square(&crop(600, 400).at(200, (0.5, 0.5))),
            (200, 100, 200)
        );
        // Pushed into a corner, the frame stops at the edges.
        assert_eq!(
            kept_square(&crop(600, 400).at(400, (0.0, 0.0))),
            (0, 0, 100)
        );
        assert_eq!(
            kept_square(&crop(600, 400).at(400, (1.0, 1.0))),
            (500, 300, 100)
        );
        // Every place the dialog can reach is a square inside the picture.
        for zoom in [100, 130, 257, 400] {
            for center in [(0.0, 0.0), (0.31, 0.77), (1.0, 0.2), (0.5, 1.0)] {
                for (width, height) in [(601, 399), (17, 1000), (1, 1), (4096, 3)] {
                    let (x, y, side) = kept_square(&crop(width, height).at(zoom, center));
                    assert!(side >= 1, "{width}x{height} at {zoom}");
                    assert!(x + side <= width, "{width}x{height} at {zoom}: {x}+{side}");
                    assert!(y + side <= height, "{width}x{height} at {zoom}: {y}+{side}");
                }
            }
        }
    }

    #[test]
    fn nonsense_in_the_dialog_is_still_a_square_of_the_picture() {
        let mut broken = crop(600, 400);
        broken.center = (f32::NAN, f32::INFINITY);
        broken.zoom = 0;
        let (x, y, side) = kept_square(&broken);
        assert!(side >= 1 && x + side <= 600 && y + side <= 400);
        // A picture that claims no size is one pixel.
        let mut empty = crop(600, 400);
        empty.width = 0;
        empty.height = 0;
        assert_eq!(kept_square(&empty), (0, 0, 1));
    }

    #[test]
    fn a_file_says_its_size_and_what_is_no_picture_is_refused() {
        assert_eq!(size_of(&png(600, 400, 255)), Ok((600, 400)));
        assert_eq!(size_of(b"not a picture at all").unwrap_err(), NOT_A_PICTURE);
        assert_eq!(size_of(&[]).unwrap_err(), NOT_A_PICTURE);
        // The head of a PNG and nothing behind it.
        assert!(size_of(&png(600, 400, 255)[..12]).is_err());
    }

    #[test]
    fn the_kept_square_is_scaled_to_a_profile_picture() {
        let source = Picture::from_bytes(png(600, 400, 255));
        let whole = PictureCrop::new(source.clone(), (600, 400));
        let (format, picture) = decode(&cut(&whole).expect("a picture"));
        // A picture without transparency is a JPEG.
        assert_eq!(format, ImageFormat::Jpeg);
        assert_eq!(
            (picture.width(), picture.height()),
            (PictureCrop::SAVED_SIDE, PictureCrop::SAVED_SIDE)
        );
        // The middle of the picture: the square starts 100 pixels in, so
        // its left edge is as red as a sixth of the way across, and green
        // runs the whole way down.
        let left = picture.get_pixel(1, 128).0;
        let right = picture.get_pixel(254, 128).0;
        assert!((30..=60).contains(&left[0]), "{left:?}");
        assert!((195..=225).contains(&right[0]), "{right:?}");
        assert!(picture.get_pixel(128, 1).0[1] < 12);
        assert!(picture.get_pixel(128, 254).0[1] > 243);

        // Zoomed into the right bottom corner: red and green are both high.
        let corner = PictureCrop::new(source, (600, 400)).at(400, (1.0, 1.0));
        let (_, picture) = decode(&cut(&corner).expect("a picture"));
        let middle = picture.get_pixel(128, 128).0;
        assert!(middle[0] > 220 && middle[1] > 210, "{middle:?}");
    }

    #[test]
    fn a_picture_with_transparency_stays_a_png() {
        let source = Picture::from_bytes(png(300, 300, 128));
        let cut = cut(&PictureCrop::new(source, (300, 300))).expect("a picture");
        assert!(cut.len() <= MAX_PICTURE_LEN);
        let (format, picture) = decode(&cut);
        assert_eq!(format, ImageFormat::Png);
        assert_eq!(picture.get_pixel(10, 10).0[3], 128);
    }

    #[test]
    fn a_picture_that_does_not_compress_still_fits() {
        // Noise: a pattern no encoder finds anything in.
        let mut state = 0x2545_f491_4f6c_dd1d_u64;
        let noise = RgbaImage::from_fn(512, 512, |_, _| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            let bytes = state.to_le_bytes();
            Rgba([bytes[0], bytes[1], bytes[2], 255])
        });
        let mut bytes = Vec::new();
        DynamicImage::ImageRgba8(noise)
            .write_to(&mut Cursor::new(&mut bytes), ImageFormat::Png)
            .expect("a PNG");
        let source = Picture::from_bytes(bytes);
        let cut = cut(&PictureCrop::new(source, (512, 512))).expect("a picture");
        assert!(cut.len() <= MAX_PICTURE_LEN, "{} bytes", cut.len());
        let (_, picture) = decode(&cut);
        assert_eq!(picture.width(), PictureCrop::SAVED_SIDE);
    }

    #[test]
    fn the_dialog_may_be_wrong_about_the_size_of_the_file() {
        // The dialog says 6000 by 4000; the file is 60 by 40.
        let source = Picture::from_bytes(png(60, 40, 255));
        let wrong = PictureCrop::new(source, (6000, 4000)).at(300, (0.9, 0.9));
        let (_, picture) = decode(&cut(&wrong).expect("a picture"));
        assert_eq!(picture.height(), PictureCrop::SAVED_SIDE);
        // What is no picture is said so, not cut.
        let nothing = PictureCrop::new(Picture::from_bytes(vec![0; 64]), (10, 10));
        assert_eq!(cut(&nothing).unwrap_err(), NOT_A_PICTURE);
    }
}
