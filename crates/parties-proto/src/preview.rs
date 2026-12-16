//! Preview pictures of video tracks
//! (`docs/rust-rewrite/03-protocol-v2.md` section 6.6): the rules a
//! preview keeps, checked by the server that takes one and by the client
//! that fetched one.
//!
//! A preview is a PNG of at most [`MAX_TRACK_PREVIEW_WIDTH`] by
//! [`MAX_TRACK_PREVIEW_HEIGHT`] pixels and [`MAX_TRACK_PREVIEW_LEN`]
//! bytes. Neither side decodes the picture to check it: the header of a
//! PNG states its size, and [`check`] reads that header and nothing else.
//! A file that lies in its header is no danger to the server, which only
//! stores and forwards the bytes; a client decodes with a bound of its
//! own.
//!
//! How a preview travels: its publisher sends it on a picture upload
//! stream ([`crate::transfer::check_preview_header`]), the server names it
//! in `TrackPreviewChanged` and in `Track.preview_version`, and a member
//! who may watch the track fetches it on a bulk stream
//! ([`crate::bulk::track_preview_page`], [`crate::bulk::track_preview`]).
//!
//! ```
//! use parties_proto::preview::{self, TrackPreviewError};
//!
//! assert_eq!(preview::check(b"GIF89a"), Err(TrackPreviewError::NotPng));
//! ```

use thiserror::Error;

use crate::limits::{MAX_TRACK_PREVIEW_HEIGHT, MAX_TRACK_PREVIEW_LEN, MAX_TRACK_PREVIEW_WIDTH};

/// The eight bytes every PNG starts with.
const PNG_SIGNATURE: [u8; 8] = *b"\x89PNG\r\n\x1a\n";

/// Where the header chunk of a PNG ends: the signature, the length and the
/// name of the chunk, then the width and the height.
const PNG_HEADER_END: usize = 24;

/// Why bytes are not the preview of a track.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Error)]
pub enum TrackPreviewError {
    /// There are no bytes, or more than [`MAX_TRACK_PREVIEW_LEN`].
    #[error("a preview of {len} bytes; it has 1 to {max}")]
    BadLength {
        /// How many bytes there are.
        len: usize,
        /// The most a preview may have.
        max: usize,
    },
    /// The bytes do not start as a PNG does.
    #[error("the preview is not a PNG")]
    NotPng,
    /// The header of the PNG states a side of 0, or a size above
    /// [`MAX_TRACK_PREVIEW_WIDTH`] by [`MAX_TRACK_PREVIEW_HEIGHT`].
    #[error("a preview of {width} by {height} pixels; the limit is {max_width} by {max_height}")]
    BadDimensions {
        /// The width the header states.
        width: u32,
        /// The height the header states.
        height: u32,
        /// The largest width.
        max_width: u32,
        /// The largest height.
        max_height: u32,
    },
}

/// The size in pixels the header of a PNG states, when `data` starts as a
/// PNG does: the signature, then the header chunk. Nothing is decoded.
#[must_use]
pub fn png_size(data: &[u8]) -> Option<(u32, u32)> {
    let header = data.get(..PNG_HEADER_END)?;
    if header.get(..8)? != PNG_SIGNATURE || header.get(12..16)? != b"IHDR" {
        return None;
    }
    let side = |at: usize| {
        let bytes = <[u8; 4]>::try_from(header.get(at..at + 4)?).ok()?;
        Some(u32::from_be_bytes(bytes))
    };
    Some((side(16)?, side(20)?))
}

/// Checks the bytes of a preview: their number, that they start as a PNG
/// does, and that the header states a size within the limit. Returns that
/// size, width first.
///
/// # Errors
///
/// A [`TrackPreviewError`].
pub fn check(data: &[u8]) -> Result<(u32, u32), TrackPreviewError> {
    if data.is_empty() || data.len() > MAX_TRACK_PREVIEW_LEN {
        return Err(TrackPreviewError::BadLength {
            len: data.len(),
            max: MAX_TRACK_PREVIEW_LEN,
        });
    }
    let (width, height) = png_size(data).ok_or(TrackPreviewError::NotPng)?;
    if !dimensions_allowed(width, height) {
        return Err(TrackPreviewError::BadDimensions {
            width,
            height,
            max_width: MAX_TRACK_PREVIEW_WIDTH,
            max_height: MAX_TRACK_PREVIEW_HEIGHT,
        });
    }
    Ok((width, height))
}

/// Whether a preview may have this size in pixels.
#[must_use]
pub const fn dimensions_allowed(width: u32, height: u32) -> bool {
    width != 0
        && height != 0
        && width <= MAX_TRACK_PREVIEW_WIDTH
        && height <= MAX_TRACK_PREVIEW_HEIGHT
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The first bytes of a PNG that states this size.
    fn png(width: u32, height: u32) -> Vec<u8> {
        let mut data = PNG_SIGNATURE.to_vec();
        data.extend_from_slice(&13_u32.to_be_bytes());
        data.extend_from_slice(b"IHDR");
        data.extend_from_slice(&width.to_be_bytes());
        data.extend_from_slice(&height.to_be_bytes());
        data.extend_from_slice(&[8, 2, 0, 0, 0]);
        data
    }

    #[test]
    fn the_header_of_a_png_states_its_size() {
        assert_eq!(png_size(&png(640, 360)), Some((640, 360)));
        assert_eq!(check(&png(640, 360)), Ok((640, 360)));
        assert_eq!(check(&png(1, 1)), Ok((1, 1)));
        assert_eq!(check(&png(202, 360)), Ok((202, 360)));
    }

    #[test]
    fn what_is_no_png_is_refused() {
        assert_eq!(
            check(b"\xff\xd8\xff\xe0 a JPEG"),
            Err(TrackPreviewError::NotPng)
        );
        // A PNG cut off inside its header.
        let whole = png(640, 360);
        for len in 1..PNG_HEADER_END {
            assert_eq!(
                check(&whole[..len]),
                Err(TrackPreviewError::NotPng),
                "{len}"
            );
        }
        // The signature of a PNG, and then another chunk than the header.
        let mut other = png(640, 360);
        other[12..16].copy_from_slice(b"IDAT");
        assert_eq!(check(&other), Err(TrackPreviewError::NotPng));
    }

    #[test]
    fn a_size_over_the_limit_is_refused() {
        for (width, height) in [(641, 360), (640, 361), (0, 360), (640, 0), (u32::MAX, 1)] {
            assert!(
                matches!(
                    check(&png(width, height)),
                    Err(TrackPreviewError::BadDimensions { .. })
                ),
                "{width}x{height}"
            );
        }
    }

    #[test]
    fn the_number_of_bytes_is_bounded() {
        assert!(matches!(
            check(&[]),
            Err(TrackPreviewError::BadLength { len: 0, .. })
        ));
        let mut long = png(640, 360);
        long.resize(MAX_TRACK_PREVIEW_LEN, 0);
        assert_eq!(check(&long), Ok((640, 360)));
        long.push(0);
        assert!(matches!(
            check(&long),
            Err(TrackPreviewError::BadLength { .. })
        ));
    }
}
