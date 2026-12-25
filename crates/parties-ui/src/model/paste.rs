//! What a paste into the chat attaches, and when it is only a text.
//!
//! The clipboard often holds the same thing in several forms, and nothing
//! says which one the user means. One rule decides ([`Pasted::of`]):
//!
//! 1. Files are attached, whatever lies beside them: a file manager adds
//!    their names as text, and an icon as a picture.
//! 2. A picture is attached when there is no text with it, or when the
//!    text only says where the picture is: the address of an image, or the
//!    markup of one, as a browser puts beside a picture it copied. An
//!    address that does not end in the name of an image is a text.
//! 3. Everything else is text and goes where the caret is. A copy out of a
//!    document or a table has a picture of itself beside its text; the text
//!    is what was meant.

use std::path::PathBuf;
use std::sync::Arc;

use super::{FileKind, Layer, ShellState};

/// The most pixels a side of a pasted picture may have: four screens of 4K
/// beside each other.
pub const MAX_PASTED_PICTURE_SIDE: u32 = 16_384;

/// The most memory the pixels of a pasted picture may take, four bytes
/// each: a screenshot of an 8K screen.
pub const MAX_PASTED_PICTURE_BYTES: usize = 128 * 1024 * 1024;

/// A picture from the clipboard: pixels another program put there.
#[derive(Clone, PartialEq)]
pub struct PastedPicture {
    width: u32,
    height: u32,
    /// Red, green, blue and alpha of each pixel, rows from the top.
    rgba: Arc<[u8]>,
}

impl PastedPicture {
    /// The picture of `width` by `height` pixels. `None` for one without
    /// pixels, one beyond [`MAX_PASTED_PICTURE_SIDE`] or
    /// [`MAX_PASTED_PICTURE_BYTES`], and one whose bytes are not those of
    /// its size: nothing is copied then.
    pub fn new(width: u32, height: u32, rgba: &[u8]) -> Option<Self> {
        let sides = 1..=MAX_PASTED_PICTURE_SIDE;
        let taken = (width as usize)
            .checked_mul(height as usize)
            .and_then(|pixels| pixels.checked_mul(4));
        (sides.contains(&width)
            && sides.contains(&height)
            && taken == Some(rgba.len())
            && rgba.len() <= MAX_PASTED_PICTURE_BYTES)
            .then(|| Self {
                width,
                height,
                rgba: rgba.into(),
            })
    }

    pub fn width(&self) -> u32 {
        self.width
    }

    pub fn height(&self) -> u32 {
        self.height
    }

    /// Red, green, blue and alpha of each pixel, rows from the top.
    pub fn rgba(&self) -> &[u8] {
        &self.rgba
    }
}

/// The pixels are the user's: only their number is written.
impl std::fmt::Debug for PastedPicture {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PastedPicture")
            .field("width", &self.width)
            .field("height", &self.height)
            .finish_non_exhaustive()
    }
}

/// What a paste attaches to the message being written.
#[derive(Clone, Debug, PartialEq)]
pub enum Pasted {
    /// Files copied in a file manager.
    Files(Vec<PathBuf>),
    /// A picture that is no file: a screenshot, a picture of a web page.
    Picture(PastedPicture),
    /// A picture beyond the bounds of [`PastedPicture`].
    PictureTooLarge,
}

impl Pasted {
    /// What a clipboard with this `text`, this `picture` (its width, its
    /// height and its pixels) and these `files` attaches, by the rule of
    /// this module. `None` when the paste is a text, or nothing.
    pub fn of(
        text: Option<&str>,
        picture: Option<(u32, u32, &[u8])>,
        files: &[PathBuf],
    ) -> Option<Self> {
        if !files.is_empty() {
            return Some(Self::Files(files.to_vec()));
        }
        let (width, height, rgba) = picture?;
        if !text.is_none_or(is_about_a_picture) {
            return None;
        }
        Some(PastedPicture::new(width, height, rgba).map_or(Self::PictureTooLarge, Self::Picture))
    }
}

/// Whether a text beside a picture says only which picture it is.
fn is_about_a_picture(text: &str) -> bool {
    let text = text.trim();
    text.is_empty() || is_address_of_an_image(text) || is_image_markup(text)
}

/// Whether `text` is one address and nothing else, and the address is that
/// of an image: its path ends in the name of one, or it is the image itself
/// (`data:image/`). Any other address may be what was copied, as the link in
/// a cell of a table is.
fn is_address_of_an_image(text: &str) -> bool {
    const PLACES: [&str; 3] = ["http://", "https://", "file://"];
    if text.contains(char::is_whitespace) {
        return false;
    }
    if after(text, "data:image/").is_some() {
        return true;
    }
    let Some(place) = PLACES.iter().find_map(|scheme| after(text, scheme)) else {
        return false;
    };
    let path = place.split(['?', '#']).next().unwrap_or_default();
    // What stands before the first slash is the server.
    path.split_once('/')
        .is_some_and(|(_, path)| FileKind::of(path, "") == FileKind::Image)
}

/// What follows `start` in `text`, whatever case it is written in.
fn after<'a>(text: &'a str, start: &str) -> Option<&'a str> {
    let (begins, rest) = text.split_at_checked(start.len())?;
    begins.eq_ignore_ascii_case(start).then_some(rest)
}

/// Whether `text` is markup that shows an image and no word: nothing but
/// white space is outside the tags.
fn is_image_markup(text: &str) -> bool {
    let mut rest = text;
    let mut image = false;
    while let Some(tag) = rest.trim_start().strip_prefix('<') {
        let Some((name, after)) = tag.split_once('>') else {
            return false;
        };
        image |= name
            .get(..3)
            .is_some_and(|name| name.eq_ignore_ascii_case("img"));
        rest = after;
    }
    image && rest.trim().is_empty()
}

impl ShellState {
    /// Whether what is pasted while no text field has the keyboard is for
    /// the message being written: the chat is in view, and nothing lies
    /// over it that the keys are for.
    pub fn composer_takes_paste(&self) -> bool {
        let covered = |layer: &Layer| {
            matches!(
                layer,
                Layer::Popup(_) | Layer::Dialog(_) | Layer::PictureViewer
            )
        };
        self.on_chat() && self.emoji_picker.is_none() && !self.layers().iter().any(covered)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PIXELS: [u8; 8] = [10, 20, 30, 255, 40, 50, 60, 255];

    fn of(text: Option<&str>, picture: bool, files: &[&str]) -> Option<Pasted> {
        let files: Vec<PathBuf> = files.iter().map(PathBuf::from).collect();
        Pasted::of(text, picture.then_some((2, 1, &PIXELS[..])), &files)
    }

    fn picture() -> Option<Pasted> {
        PastedPicture::new(2, 1, &PIXELS).map(Pasted::Picture)
    }

    #[test]
    fn files_go_first_whatever_lies_beside_them() {
        let files = Some(Pasted::Files(vec!["a.txt".into(), "b.png".into()]));
        let names = ["a.txt", "b.png"];
        assert_eq!(of(None, false, &names), files);
        assert_eq!(of(Some("a.txt b.png"), false, &names), files);
        assert_eq!(of(Some("some words"), true, &names), files);
    }

    #[test]
    fn a_picture_is_attached_when_no_text_was_meant() {
        assert!(picture().is_some());
        for text in [
            None,
            Some(""),
            Some(" \r\n"),
            Some("https://example.org/cat.png?size=large"),
            Some("  HTTP://example.org/cat.png\n"),
            Some("file:///home/mila/cat.png"),
            Some("https://example.org/photos/cat.JPEG#top"),
            Some("https://example.org/cat.webp?from=https://example.org/list"),
            Some("data:image/png;base64,iVBORw0KGgo="),
            Some("<img src=\"https://example.org/cat.png\" alt=\"A cat, asleep\">"),
            Some("<html><body>\n<IMG src=\"cat.png\">\n</body></html>"),
        ] {
            assert_eq!(of(text, true, &[]), picture(), "{text:?}");
        }
    }

    #[test]
    fn a_text_stays_a_text() {
        for text in [
            // A document, a table, a list of addresses.
            "Quarterly report",
            "1\t2\r\n3\t4",
            "See https://example.org/cat.png",
            "https://example.org/a\nhttps://example.org/b",
            "ftp:example",
            "ftp://example.org/cat.png",
            // A link in the cell of a table.
            "https://example.org/reports/december",
            "https://example.org",
            "https://example.png",
            "https://example.org/list?show=cat.png",
            "https://example.org/list#cat.png",
            "https://example.org/cat.png/details",
            "https://example.org/notes.pdf",
            "blob:https://example.org/3f2a",
            "data:text/plain,cat.png",
            "<b>words</b>",
            "<img src=\"cat.png\"> and words",
            "words <img src=\"cat.png\">",
            "<img src=\"cat.png\"",
            "<p></p>",
            "<",
            "\u{e9}\u{e9}\u{e9}\u{e9}\u{e9}\u{e9}\u{e9}",
        ] {
            assert_eq!(of(Some(text), true, &[]), None, "{text:?}");
        }
        // And nothing without a picture or a file is attached.
        assert_eq!(of(Some("https://example.org/cat.png"), false, &[]), None);
        assert_eq!(of(None, false, &[]), None);
    }

    #[test]
    fn a_picture_has_the_bytes_of_its_size_and_is_within_the_bounds() {
        let side = MAX_PASTED_PICTURE_SIDE;
        let line = vec![0; side as usize * 4];
        assert!(PastedPicture::new(side, 1, &line).is_some());
        assert!(PastedPicture::new(1, side, &line).is_some());
        let longer = vec![0; (side as usize + 1) * 4];
        assert!(PastedPicture::new(side + 1, 1, &longer).is_none());
        assert!(PastedPicture::new(1, side + 1, &longer).is_none());
        // Its bytes are not those of its size.
        assert!(PastedPicture::new(2, 1, &PIXELS[..7]).is_none());
        assert!(PastedPicture::new(1, 1, &PIXELS).is_none());
        assert!(PastedPicture::new(0, 0, &[]).is_none());
        assert!(PastedPicture::new(u32::MAX, u32::MAX, &PIXELS).is_none());
        // As many bytes as may be, and a row more.
        let rows = u32::try_from(MAX_PASTED_PICTURE_BYTES / 4 / 8192).unwrap();
        let bytes = vec![0; MAX_PASTED_PICTURE_BYTES + 8192 * 4];
        assert!(PastedPicture::new(8192, rows, &bytes[..MAX_PASTED_PICTURE_BYTES]).is_some());
        assert!(PastedPicture::new(8192, rows + 1, &bytes).is_none());
        // One beyond them is not taken for a text.
        assert_eq!(
            Pasted::of(None, Some((side + 1, 1, &longer)), &[]),
            Some(Pasted::PictureTooLarge)
        );
        // What it shows is nobody's to read in a log.
        let small = PastedPicture::new(2, 1, &PIXELS).unwrap();
        assert_eq!(
            format!("{small:?}"),
            "PastedPicture { width: 2, height: 1, .. }"
        );
    }
}
