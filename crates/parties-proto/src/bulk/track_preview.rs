//! The preview picture of a video track as the parts of its page
//! (`docs/architecture/03-protocol-v2.md` section 6.6).

use bytes::{Bytes, BytesMut};
use thiserror::Error;

use crate::limits::{MAX_TRACK_PREVIEW_LEN, PICTURE_PART_LEN};
use crate::v2::TrackPreviewPage;

/// The page that carries the preview of a track: the PNG `data` cut into
/// parts of [`PICTURE_PART_LEN`] bytes, slices of `data` and not copies.
/// `width` and `height` are what the header of the PNG states
/// ([`crate::preview::check`]).
///
/// A picture that is empty or longer than [`MAX_TRACK_PREVIEW_LEN`] gives
/// the page that says there is none: the server never holds one.
#[must_use]
pub fn track_preview_page(version: u32, width: u32, height: u32, data: &Bytes) -> TrackPreviewPage {
    let Ok(size) = u32::try_from(data.len()) else {
        return no_track_preview();
    };
    if version == 0 || data.is_empty() || data.len() > MAX_TRACK_PREVIEW_LEN {
        return no_track_preview();
    }
    TrackPreviewPage {
        version,
        width,
        height,
        size,
        parts: (0..data.len())
            .step_by(PICTURE_PART_LEN)
            .map(|start| data.slice(start..data.len().min(start + PICTURE_PART_LEN)))
            .collect(),
    }
}

/// The page that says the server holds no preview of the track.
#[must_use]
pub fn no_track_preview() -> TrackPreviewPage {
    TrackPreviewPage::default()
}

/// Why the page of a `FetchTrackPreview` result is not a preview.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Error)]
pub enum TrackPreviewPageError {
    /// The page says there is no preview and carries one all the same.
    #[error("a page without a version carries a picture")]
    Unversioned,
    /// The parts are not of the lengths the chunking rule gives them: every
    /// part but the last carries [`PICTURE_PART_LEN`] bytes, and the parts
    /// together carry the size announced.
    #[error("the preview has a part of the wrong length")]
    BadPart,
    /// The bytes are not a preview, or not the one the page describes.
    #[error(transparent)]
    Picture(#[from] crate::preview::TrackPreviewError),
    /// The page states another size in pixels than the header of its PNG.
    #[error("the page states another size than its picture")]
    SizeMismatch,
}

/// The preview of a track as it was fetched.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FetchedTrackPreview {
    /// Which preview of the track this is.
    pub version: u32,
    /// The width in pixels the header of the PNG states.
    pub width: u32,
    /// The height in pixels the header of the PNG states.
    pub height: u32,
    /// The PNG.
    pub data: Bytes,
}

/// Joins the parts of a `FetchTrackPreview` result into the picture, and
/// checks it as the server did ([`crate::preview::check`]): `None` when
/// the server holds no preview of the track.
///
/// A picture that came in one part is a slice of the frame that carried
/// it; a longer one is copied once into a buffer of its announced size.
///
/// # Errors
///
/// A [`TrackPreviewPageError`] when the page breaks the rules of
/// [`TrackPreviewPage`]: the result is then not to be used.
pub fn track_preview(
    page: TrackPreviewPage,
) -> Result<Option<FetchedTrackPreview>, TrackPreviewPageError> {
    let TrackPreviewPage {
        version,
        width,
        height,
        size,
        mut parts,
    } = page;
    if version == 0 {
        let empty = width == 0 && height == 0 && size == 0 && parts.is_empty();
        return if empty {
            Ok(None)
        } else {
            Err(TrackPreviewPageError::Unversioned)
        };
    }
    let size = usize::try_from(size).unwrap_or(usize::MAX);
    if size == 0 || size > MAX_TRACK_PREVIEW_LEN {
        return Err(crate::preview::TrackPreviewError::BadLength {
            len: size,
            max: MAX_TRACK_PREVIEW_LEN,
        }
        .into());
    }
    let chunked = parts.len() == size.div_ceil(PICTURE_PART_LEN)
        && parts.iter().enumerate().all(|(place, part)| {
            let start = place * PICTURE_PART_LEN;
            part.len() == size.saturating_sub(start).min(PICTURE_PART_LEN)
        });
    if !chunked {
        return Err(TrackPreviewPageError::BadPart);
    }
    let data = if parts.len() == 1 {
        parts.pop().unwrap_or_default()
    } else {
        let mut whole = BytesMut::with_capacity(size);
        for part in &parts {
            whole.extend_from_slice(part);
        }
        whole.freeze()
    };
    if crate::preview::check(&data)? != (width, height) {
        return Err(TrackPreviewPageError::SizeMismatch);
    }
    Ok(Some(FetchedTrackPreview {
        version,
        width,
        height,
        data,
    }))
}
