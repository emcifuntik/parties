//! The identifier in the signature of a disk image, read without a Mac.
//!
//! An image ends in a trailer of 512 bytes, which says where the signature
//! is. That is a list of parts, one of which, the *code directory*, has the
//! identifier `codesign --identifier` was given
//! ([`parties_update::mac::image_identifier`]). All numbers are big-endian.
//!
//! Nothing here says that a signature is good: that is asked of `codesign`
//! where the image is made, and by the client before it opens one.

/// The length of the trailer, and what it begins with.
const TRAILER_LEN: usize = 512;
const TRAILER: &[u8] = b"koly";
/// Where the trailer has the place and the length of the signature.
const SIGNATURE_AT: usize = 296;
const SIGNATURE_LEN_AT: usize = 304;

/// What the signature and the code directory begin with.
const SIGNATURE: u32 = 0xfade_0cc0;
const CODE_DIRECTORY: u32 = 0xfade_0c02;
/// The kind of the part that is the code directory.
const CODE_DIRECTORY_SLOT: u32 = 0;
/// The most parts a signature is looked through for.
const MAX_PARTS: usize = 64;
/// Where the code directory says where its identifier is.
const IDENTIFIER_AT: usize = 20;

/// The identifier in the signature of the disk image `image`. `None` when it
/// is no image, or one without a signature.
pub fn identifier(image: &[u8]) -> Option<&str> {
    let trailer = image.get(image.len().checked_sub(TRAILER_LEN)?..)?;
    if !trailer.starts_with(TRAILER) {
        return None;
    }
    let (at, length) = (
        long(trailer, SIGNATURE_AT)?,
        long(trailer, SIGNATURE_LEN_AT)?,
    );
    let signature = image.get(at..at.checked_add(length)?)?;
    if word(signature, 0)? != SIGNATURE {
        return None;
    }
    let parts = usize::try_from(word(signature, 8)?).ok()?.min(MAX_PARTS);
    let directory = (0..parts)
        .map(|part| 12 + part * 8)
        .find(|at| word(signature, *at) == Some(CODE_DIRECTORY_SLOT))
        .and_then(|at| signature.get(offset(signature, at + 4)?..))?;
    if word(directory, 0)? != CODE_DIRECTORY {
        return None;
    }
    let text = directory.get(offset(directory, IDENTIFIER_AT)?..)?;
    let end = text.iter().position(|byte| *byte == 0)?;
    core::str::from_utf8(&text[..end]).ok()
}

fn word(bytes: &[u8], at: usize) -> Option<u32> {
    let bytes = bytes.get(at..at.checked_add(4)?)?;
    Some(u32::from_be_bytes(bytes.try_into().ok()?))
}

fn offset(bytes: &[u8], at: usize) -> Option<usize> {
    usize::try_from(word(bytes, at)?).ok()
}

fn long(bytes: &[u8], at: usize) -> Option<usize> {
    let bytes = bytes.get(at..at.checked_add(8)?)?;
    usize::try_from(u64::from_be_bytes(bytes.try_into().ok()?)).ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::disk_image;

    #[test]
    fn the_identifier_is_found_and_nothing_else_is_one() {
        let image = disk_image(b"compressed", Some("org.parties.client.image.video"));
        assert_eq!(identifier(&image), Some("org.parties.client.image.video"));
        assert_eq!(identifier(&disk_image(b"compressed", None)), None);
        assert_eq!(identifier(b""), None);
        assert_eq!(identifier(&[0; 2000]), None);
        // Cut anywhere, or with any byte changed: another answer or none,
        // and never a panic.
        for length in 0..image.len() {
            assert_eq!(identifier(&image[..length]), None, "{length}");
        }
        for at in 0..image.len() {
            for flip in [0x01, 0x80, 0xff] {
                let mut bytes = image.clone();
                bytes[at] ^= flip;
                let _ = identifier(&bytes);
            }
        }
    }
}
