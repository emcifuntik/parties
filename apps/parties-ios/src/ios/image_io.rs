//! Photos through ImageIO: what one says of itself, a copy without the place it
//! was taken at, and a JPEG of it.
//!
//! What Apple's headers say and this relies on:
//!
//! - `CGImageDestinationCopyImageSource` copies the picture as it is encoded,
//!   changes only the metadata, writes the file by itself, and refuses types it
//!   cannot do that for.
//! - With `kCGImageMetadataShouldExcludeGPS` the copy has no position, neither
//!   in EXIF nor in the tags of EXIF in XMP. What a camera hides in its own
//!   notes ("MakerNote"), or an application in tags of its own, stays.
//! - A "thumbnail" made of the whole picture may be as large as the picture,
//!   and is turned upright if that is asked for. A picture that is added to a
//!   file without properties brings none.

#![allow(unsafe_code)]

use core::ptr::NonNull;
use std::path::Path;

use objc2::rc::autoreleasepool;
use objc2_core_foundation::{
    CFBoolean, CFDictionary, CFNumber, CFRetained, CFString, CFType, CFURL,
};

use crate::photos::{Head, Images};

/// How good the JPEG is, from 0 to 1.
const QUALITY: f64 = 0.9;

/// The type of a JPEG.
const JPEG: &str = "public.jpeg";

/// The position in the tags of EXIF, wherever the file keeps them.
const POSITIONS: [&str; 2] = ["exif:GPSLatitude", "exif:GPSLongitude"];

/// How many pictures of one file are asked where they were taken: one with many
/// is a moving one, which no camera makes.
const MAX_PICTURES_ASKED: usize = 32;

/// What a function with "Create" or "Copy" in its name answers: an object that
/// is ours, or null.
type Made = Option<NonNull<CFType>>;

#[link(name = "ImageIO", kind = "framework")]
unsafe extern "C" {
    static kCGImagePropertyPixelWidth: &'static CFString;
    static kCGImagePropertyPixelHeight: &'static CFString;
    static kCGImagePropertyGPSDictionary: &'static CFString;
    static kCGImageMetadataShouldExcludeGPS: &'static CFString;
    static kCGImageSourceShouldCache: &'static CFString;
    static kCGImageSourceCreateThumbnailFromImageAlways: &'static CFString;
    static kCGImageSourceCreateThumbnailWithTransform: &'static CFString;
    static kCGImageSourceThumbnailMaxPixelSize: &'static CFString;
    static kCGImageDestinationLossyCompressionQuality: &'static CFString;

    fn CGImageSourceCreateWithURL(url: &CFURL, options: Option<&CFDictionary>) -> Made;
    fn CGImageSourceGetType(source: &CFType) -> Option<NonNull<CFString>>;
    fn CGImageSourceGetCount(source: &CFType) -> usize;
    fn CGImageSourceGetPrimaryImageIndex(source: &CFType) -> usize;
    fn CGImageSourceCopyPropertiesAtIndex(
        source: &CFType,
        index: usize,
        options: Option<&CFDictionary>,
    ) -> Option<NonNull<CFDictionary>>;
    fn CGImageSourceCopyMetadataAtIndex(
        source: &CFType,
        index: usize,
        options: Option<&CFDictionary>,
    ) -> Made;
    fn CGImageSourceCreateThumbnailAtIndex(
        source: &CFType,
        index: usize,
        options: Option<&CFDictionary>,
    ) -> Made;
    fn CGImageMetadataCopyTagWithPath(
        metadata: &CFType,
        parent: Option<&CFType>,
        path: &CFString,
    ) -> Made;
    fn CGImageDestinationCreateWithURL(
        url: &CFURL,
        kind: &CFString,
        count: usize,
        options: Option<&CFDictionary>,
    ) -> Made;
    fn CGImageDestinationAddImage(
        destination: &CFType,
        image: &CFType,
        properties: Option<&CFDictionary>,
    );
    fn CGImageDestinationFinalize(destination: &CFType) -> bool;
    fn CGImageDestinationCopyImageSource(
        destination: &CFType,
        source: &CFType,
        options: Option<&CFDictionary>,
        error: *mut Made,
    ) -> bool;
}

/// The pictures of the phone's files.
#[derive(Clone, Copy, Debug)]
pub(super) struct ImageIo;

impl Images for ImageIo {
    fn head(&self, file: &Path) -> Option<Head> {
        autoreleasepool(|_| Source::open(file)?.head())
    }

    fn copy_without_place(&self, file: &Path, to: &Path) -> bool {
        let copied = autoreleasepool(|_| Source::open(file)?.copy_without_place(to));
        copied.is_some()
    }

    fn write_jpeg(&self, file: &Path, to: &Path, side: u32) -> bool {
        let written = autoreleasepool(|_| Source::open(file)?.write_jpeg(to, side));
        written.is_some()
    }
}

/// A picture that is open: a `CGImageSource`.
struct Source(CFRetained<CFType>);

impl Source {
    fn open(file: &Path) -> Option<Self> {
        let url = CFURL::from_file_path(file)?;
        // SAFETY: the address is a file's, and no options are allowed.
        owned(unsafe { CGImageSourceCreateWithURL(&url, None) }).map(Self)
    }

    /// The picture the file is of, where it has several.
    fn primary(&self) -> usize {
        // SAFETY: it is a `CGImageSource`, as [`Source`] says.
        unsafe { CGImageSourceGetPrimaryImageIndex(&self.0) }
    }

    fn count(&self) -> usize {
        // SAFETY: it is a `CGImageSource`, as [`Source`] says.
        unsafe { CGImageSourceGetCount(&self.0) }
    }

    fn kind(&self) -> Option<CFRetained<CFString>> {
        // SAFETY: it is a `CGImageSource`, as [`Source`] says.
        let kind = unsafe { CGImageSourceGetType(&self.0) }?;
        // SAFETY: by its name ("Get") the function answers a string the source
        // owns, which is there as long as the source: it is retained here.
        Some(unsafe { CFRetained::retain(kind) })
    }

    fn properties(&self, index: usize) -> Option<CFRetained<CFDictionary<CFString, CFType>>> {
        // SAFETY: it is a `CGImageSource`, as [`Source`] says. An index that
        // it does not have is answered with null.
        let properties = unsafe { CGImageSourceCopyPropertiesAtIndex(&self.0, index, None) }?;
        // SAFETY: a dictionary that is ours ("Copy"), whose keys are strings by
        // `CGImageProperties.h`, and its values objects.
        Some(unsafe { CFRetained::cast_unchecked(CFRetained::from_raw(properties)) })
    }

    fn head(&self) -> Option<Head> {
        let properties = self.properties(self.primary())?;
        // SAFETY: constants of ImageIO, which the program is linked with.
        let (width, height) = unsafe { (kCGImagePropertyPixelWidth, kCGImagePropertyPixelHeight) };
        let number = |key: &CFString| {
            let value = properties.get(key)?;
            u64::try_from(value.downcast_ref::<CFNumber>()?.as_i64()?).ok()
        };
        Some(Head {
            kind: self.kind()?.to_string(),
            width: number(width)?,
            height: number(height)?,
            has_place: self.has_place(),
        })
    }

    fn has_place(&self) -> bool {
        let first = 0..self.count().min(MAX_PICTURES_ASKED);
        first
            .chain([self.primary()])
            .any(|index| self.tells_its_place(index))
    }

    fn tells_its_place(&self, index: usize) -> bool {
        // SAFETY: a constant of ImageIO, which the program is linked with.
        let place = unsafe { kCGImagePropertyGPSDictionary };
        let properties = self.properties(index);
        if properties.is_some_and(|properties| properties.contains_key(place)) {
            return true;
        }
        // SAFETY: it is a `CGImageSource`, as [`Source`] says.
        let metadata = owned(unsafe { CGImageSourceCopyMetadataAtIndex(&self.0, index, None) });
        metadata.is_some_and(|metadata| {
            POSITIONS.iter().any(|path| {
                let path = CFString::from_str(path);
                // SAFETY: the metadata is what the function above answered, and
                // the path has its prefix, as it must without a parent.
                owned(unsafe { CGImageMetadataCopyTagWithPath(&metadata, None, &path) }).is_some()
            })
        })
    }

    fn copy_without_place(&self, to: &Path) -> Option<()> {
        let destination = destination(to, &*self.kind()?, self.count())?;
        // SAFETY: a constant of ImageIO, which the program is linked with.
        let without_place = unsafe { kCGImageMetadataShouldExcludeGPS };
        let options = options(&[without_place], &[CFBoolean::new(true).as_ref()]);
        // SAFETY: the two are what ImageIO made, the destination of the type of
        // the source, as it must be; the value of the option is a boolean, by
        // `CGImageDestination.h`. No error is asked for, which may be null.
        let copied = unsafe {
            CGImageDestinationCopyImageSource(
                &destination,
                &self.0,
                Some(options.as_opaque()),
                core::ptr::null_mut(),
            )
        };
        copied.then_some(())
    }

    fn write_jpeg(&self, to: &Path, side: u32) -> Option<()> {
        let image = self.upright(side)?;
        let destination = destination(to, &CFString::from_str(JPEG), 1)?;
        // SAFETY: a constant of ImageIO, which the program is linked with.
        let quality = unsafe { kCGImageDestinationLossyCompressionQuality };
        let properties = options(&[quality], &[CFNumber::new_f64(QUALITY).as_ref()]);
        // SAFETY: the destination takes one picture and gets one, which is a
        // `CGImage`; the value of the option is a number, by
        // `CGImageDestination.h`.
        let written = unsafe {
            CGImageDestinationAddImage(&destination, &image, Some(properties.as_opaque()));
            CGImageDestinationFinalize(&destination)
        };
        written.then_some(())
    }

    /// The decoded picture, a `CGImage`, turned as it is to be seen.
    fn upright(&self, side: u32) -> Option<CFRetained<CFType>> {
        // SAFETY: constants of ImageIO, which the program is linked with.
        let keys = unsafe {
            [
                kCGImageSourceCreateThumbnailFromImageAlways,
                kCGImageSourceCreateThumbnailWithTransform,
                kCGImageSourceShouldCache,
                kCGImageSourceThumbnailMaxPixelSize,
            ]
        };
        let side = CFNumber::new_i64(side.into());
        let (yes, no) = (CFBoolean::new(true), CFBoolean::new(false));
        let options = options(
            &keys,
            &[yes.as_ref(), yes.as_ref(), no.as_ref(), side.as_ref()],
        );
        // SAFETY: it is a `CGImageSource`, as [`Source`] says, and the values
        // are three booleans and a number, by `CGImageSource.h`.
        owned(unsafe {
            CGImageSourceCreateThumbnailAtIndex(&self.0, self.primary(), Some(options.as_opaque()))
        })
    }
}

/// A new file for `count` pictures of the type `kind`: a `CGImageDestination`.
fn destination(to: &Path, kind: &CFString, count: usize) -> Option<CFRetained<CFType>> {
    let url = CFURL::from_file_path(to)?;
    // SAFETY: the address is a file's, and no options are allowed.
    owned(unsafe { CGImageDestinationCreateWithURL(&url, kind, count, None) })
}

fn options(keys: &[&CFString], values: &[&CFType]) -> CFRetained<CFDictionary<CFString, CFType>> {
    CFDictionary::from_slices(keys, values)
}

fn owned(made: Made) -> Option<CFRetained<CFType>> {
    // SAFETY: only what a function with "Create" or "Copy" in its name answered
    // comes here, which is ours to release, by the rule of Core Foundation.
    made.map(|object| unsafe { CFRetained::from_raw(object) })
}
