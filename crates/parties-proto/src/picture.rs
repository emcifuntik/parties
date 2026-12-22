//! The size a picture file states in its header, read without decoding it.
//!
//! The server checks an uploaded picture with these, and the client checks
//! what it uploads, what it fetched and what its cache kept. Both sides must
//! read a file alike: a picture that the server takes and the clients refuse
//! is one that nobody sees and everybody fetches again.
//!
//! ```
//! use parties_proto::picture;
//!
//! assert_eq!(picture::png_size(b"GIF89a"), None);
//! assert_eq!(picture::jpeg_size(b"GIF89a"), None);
//! ```

/// The eight bytes every PNG starts with.
const PNG_SIGNATURE: [u8; 8] = *b"\x89PNG\r\n\x1a\n";

fn be16(data: &[u8], at: usize) -> Option<u16> {
    let bytes = data.get(at..at.checked_add(2)?)?;
    Some(u16::from_be_bytes(bytes.try_into().ok()?))
}

fn be32(data: &[u8], at: usize) -> Option<u32> {
    let bytes = data.get(at..at.checked_add(4)?)?;
    Some(u32::from_be_bytes(bytes.try_into().ok()?))
}

/// The width and the height the header of a PNG states, when `data` starts
/// as a PNG does: the signature, then the header chunk.
#[must_use]
pub fn png_size(data: &[u8]) -> Option<(u32, u32)> {
    if !data.starts_with(&PNG_SIGNATURE) || data.get(12..16)? != b"IHDR" {
        return None;
    }
    Some((be32(data, 16)?, be32(data, 20)?))
}

/// The width and the height the first frame header of a JPEG states. The
/// segments before it are skipped by their lengths; nothing is read past
/// the end of `data`, and a walk takes at most one step per byte.
#[must_use]
pub fn jpeg_size(data: &[u8]) -> Option<(u32, u32)> {
    if !data.starts_with(&[0xFF, 0xD8]) {
        return None;
    }
    let mut at = 2_usize;
    loop {
        if *data.get(at)? != 0xFF {
            return None;
        }
        match *data.get(at + 1)? {
            // Fill bytes before a marker.
            0xFF => at += 1,
            // Markers without a segment.
            0x01 | 0xD0..=0xD7 => at += 2,
            // A second start of an image, its end, or the start of the scan:
            // no frame header came.
            0xD8..=0xDA => return None,
            // A frame header: its length, the precision, height and width.
            0xC0..=0xC3 | 0xC5..=0xC7 | 0xC9..=0xCB | 0xCD..=0xCF => {
                let height = be16(data, at + 5)?;
                let width = be16(data, at + 7)?;
                return Some((u32::from(width), u32::from(height)));
            }
            _ => {
                // The length counts its own two bytes.
                let len = usize::from(be16(data, at + 2)?);
                if len < 2 {
                    return None;
                }
                at = at.checked_add(2 + len)?;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A start of an image, a segment of 16 bytes, then a frame header.
    fn jpeg(width: u16, height: u16) -> Vec<u8> {
        let mut data = vec![0xFF, 0xD8, 0xFF, 0xE0, 0x00, 0x10];
        data.extend_from_slice(&[0; 14]);
        data.extend_from_slice(&[0xFF, 0xC0, 0x00, 0x11, 0x08]);
        data.extend_from_slice(&height.to_be_bytes());
        data.extend_from_slice(&width.to_be_bytes());
        data
    }

    #[test]
    fn the_first_frame_header_states_the_size() {
        assert_eq!(jpeg_size(&jpeg(256, 128)), Some((256, 128)));
        // Fill bytes and a marker without a segment before it.
        let mut filled = vec![0xFF, 0xD8, 0xFF, 0xFF, 0x01];
        filled.extend_from_slice(&jpeg(7, 9)[2..]);
        assert_eq!(jpeg_size(&filled), Some((7, 9)));
    }

    #[test]
    fn a_walk_never_reads_past_the_data() {
        let full = jpeg(256, 256);
        for len in 0..full.len() {
            assert_eq!(jpeg_size(&full[..len]), None);
        }
        assert_eq!(jpeg_size(&[0xFF, 0xD8, 0xFF, 0xE0, 0xFF, 0xFF]), None);
        assert_eq!(jpeg_size(&[0xFF, 0xD8, 0xFF, 0xFF, 0xFF]), None);
    }

    #[test]
    fn what_no_decoder_reads_has_no_size() {
        // A second start of an image, and a segment shorter than its length.
        for odd in [&[0xFF, 0xD8][..], &[0xFF, 0xE0, 0, 0], &[0xFF, 0xE0, 0, 1]] {
            let mut data = vec![0xFF, 0xD8];
            data.extend_from_slice(odd);
            data.extend_from_slice(&jpeg(256, 256)[2..]);
            assert_eq!(jpeg_size(&data), None, "{odd:?}");
        }
    }
}
