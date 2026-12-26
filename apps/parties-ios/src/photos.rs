//! What becomes of a photo before it leaves the phone: which one is made into a
//! JPEG, which one loses the place it was taken at, and how large it may be.
//!
//! An iPhone takes photos in HEIC, which no other client can show, and writes
//! into each where it was taken. A photo from the library is sent without that
//! place, and as a JPEG if it was a HEIC. What the user chose in Files goes as
//! it is: whoever wants the photo itself to be sent chooses it there. A video
//! goes as it is too, with the place it may have in it.
//!
//! A photo is untrusted input like any file: its bytes are bounded before it is
//! opened, its pixels before it is decoded, and one from the library that
//! cannot be read is left out.
//!
//! What a file is, whoever hands it over says ([`Kind`]), and then its content.
//! Its name says nothing: the library lets a photo have any.

use std::path::{Path, PathBuf};
use std::{fs, io};

use parties_phone::files::Wanted;
use parties_ui::live::limits::MAX_PREVIEW_SIDE;

use crate::temporary::Temporary;

/// The longest photo that is opened. One of 48 megapixels as the camera's own
/// raw data has some hundred megabytes.
pub const MAX_PHOTO_BYTES: u64 = 256 * 1024 * 1024;

/// The most pixels of a photo that is made into a JPEG, for which it is decoded:
/// a wide panorama has some 60 million. Decoded, one of this size takes 400 MB.
/// A photo that is only copied without its place may have more.
pub const MAX_PHOTO_PIXELS: u64 = 100_000_000;

/// The most pixels of a JPEG that is made here: a photo of 12 megapixels as it
/// is. A larger one is made smaller, so that its file stays below what the
/// clients show inside a message by themselves (`MAX_PREVIEW_FILE_BYTES`).
pub const MAX_JPEG_PIXELS: u64 = 12_500_000;

/// What a chosen file is, by the word of whoever handed it over.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// A photo, says the library.
    Photo,
    /// A video, says the library.
    Video,
    /// Anything at all, chosen in Files.
    File,
}

/// What a chosen file asks for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Care {
    /// It goes as it is.
    None,
    /// Whatever shows it has to be able to: no HEIC.
    Shown,
    /// That, and nobody learns where it was taken.
    WithoutPlace,
}

impl Care {
    /// The care for a file of this kind.
    #[must_use]
    pub fn of(wanted: Wanted, kind: Kind) -> Self {
        match (wanted, kind) {
            // It is never opened as a picture.
            (_, Kind::Video) => Self::None,
            // It is cut to a square and encoded anew before it is sent.
            (Wanted::Picture, Kind::Photo | Kind::File) => Self::Shown,
            (Wanted::Files { .. }, Kind::Photo) => Self::WithoutPlace,
            (Wanted::Files { .. }, Kind::File) => Self::None,
        }
    }
}

/// What the head of a picture says of it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Head {
    /// The type of the file as Apple names it: "public.heic".
    pub kind: String,
    pub width: u64,
    pub height: u64,
    /// It says where it was taken.
    pub has_place: bool,
}

/// What the system does with a picture. None of it trusts the file.
pub trait Images: Send + Sync {
    /// The head of the file; none if it is no picture the system knows.
    fn head(&self, file: &Path) -> Option<Head>;

    /// Writes the picture to `to` with the same pixels and without its place.
    /// Whether it could: not for every type of file.
    fn copy_without_place(&self, file: &Path, to: &Path) -> bool;

    /// Writes the picture to `to` as an upright JPEG, whose longer side has no
    /// more than `side` pixels, and which says nothing but its colours. Whether
    /// it could.
    fn write_jpeg(&self, file: &Path, to: &Path, side: u32) -> bool;
}

/// Why there is no photo to send.
#[derive(Debug, thiserror::Error)]
pub enum NotPrepared {
    /// It is broken, or none the system knows.
    #[error("the picture could not be read")]
    Unreadable,
    /// It is beyond [`MAX_PHOTO_BYTES`] or [`MAX_PHOTO_PIXELS`].
    #[error("the picture is too large")]
    TooLarge,
    /// There is no place for the new file.
    #[error("the picture could not be written: {0}")]
    NotWritten(#[from] io::Error),
}

/// The file to send for the chosen `file`: itself, or another one that is made
/// of it, beside the other temporary files.
///
/// # Errors
///
/// It is left out.
pub fn prepared(
    images: &dyn Images,
    temporary: &Temporary,
    care: Care,
    file: &Path,
) -> Result<PathBuf, NotPrepared> {
    if care == Care::None {
        return Ok(file.to_owned());
    }
    let name = file
        .file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned();
    if fs::metadata(file)
        .map_err(|_| NotPrepared::Unreadable)?
        .len()
        > MAX_PHOTO_BYTES
    {
        return Err(NotPrepared::TooLarge);
    }
    let Some(head) = images.head(file) else {
        // A photo that cannot be read might still hold its place. What the user
        // takes for their own picture is judged by the window, which has the
        // words.
        return if care == Care::WithoutPlace {
            Err(NotPrepared::Unreadable)
        } else {
            Ok(file.to_owned())
        };
    };
    if !is_heif(&head.kind) {
        if care == Care::Shown {
            return Ok(file.to_owned());
        }
        let to = temporary.place(&name)?;
        if images.copy_without_place(file, &to) && says_no_place(images, &to) {
            return Ok(to);
        }
        temporary.forget(&to);
        if !head.has_place {
            return Ok(file.to_owned());
        }
    }
    let side = jpeg_side(head.width, head.height)?;
    let to = temporary.place(&jpeg_name(&name))?;
    if images.write_jpeg(file, &to, side) && says_no_place(images, &to) {
        return Ok(to);
    }
    temporary.forget(&to);
    Err(NotPrepared::Unreadable)
}

fn says_no_place(images: &dyn Images, file: &Path) -> bool {
    images.head(file).is_some_and(|head| !head.has_place)
}

/// Whether Apple's name of a type is one of HEIF: a photo, a sequence of them,
/// or one with the pictures of another codec in the same container.
fn is_heif(kind: &str) -> bool {
    matches!(
        kind,
        "public.heic" | "public.heics" | "public.heif" | "public.heifs" | "public.avci"
    )
}

/// The name of the JPEG that is made of the file `name`.
fn jpeg_name(name: &str) -> String {
    let stem = Path::new(name).file_stem().unwrap_or_default();
    format!("{}.jpg", stem.to_string_lossy())
}

/// The most pixels the longer side of the JPEG may have that is made of a photo
/// of this size.
fn jpeg_side(width: u64, height: u64) -> Result<u32, NotPrepared> {
    let pixels = width.checked_mul(height).ok_or(NotPrepared::TooLarge)?;
    if pixels == 0 {
        return Err(NotPrepared::Unreadable);
    }
    if pixels > MAX_PHOTO_PIXELS {
        return Err(NotPrepared::TooLarge);
    }
    let (long, short) = (width.max(height), width.min(height));
    // As large as fits, with the shorter side rounded up as nobody promises to
    // round it down. Both products are below 2^64: no side is longer than
    // `MAX_PHOTO_PIXELS`.
    let fits = |side: u64| side * (side * short).div_ceil(long) <= MAX_JPEG_PIXELS;
    let (mut side, mut beyond) = (1, long.min(u64::from(MAX_PREVIEW_SIDE)) + 1);
    while beyond - side > 1 {
        let middle = side.midpoint(beyond);
        if fits(middle) {
            side = middle;
        } else {
            beyond = middle;
        }
    }
    u32::try_from(side).map_err(|_| NotPrepared::TooLarge)
}

#[cfg(test)]
mod tests;
