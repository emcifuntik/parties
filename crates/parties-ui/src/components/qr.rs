//! A QR code drawn from rectangles: the join link as a picture a phone can
//! scan.

use lurq::{
    components::{Rect, Row, Stack},
    layout::Alignment,
    node::color::Color,
};
use qrcode::{Color as Module, EcLevel, QrCode};

use super::surface::FILL;
use crate::msg;
use crate::theme::{TextRole, Tokens, typography::text};

/// The modules of a QR code: `side` of them in each direction, row by
/// row; `true` is a dark one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Modules {
    pub side: usize,
    pub dark: Vec<bool>,
}

impl Modules {
    /// The code of `text`, with the error correction a screen needs: it is
    /// scanned off a clean display, so the lowest level keeps the modules
    /// large. `None` when the text is too long for a QR code.
    pub(crate) fn of(text: &str) -> Option<Self> {
        let code = QrCode::with_error_correction_level(text.as_bytes(), EcLevel::L).ok()?;
        Some(Self {
            side: code.width(),
            dark: code
                .to_colors()
                .into_iter()
                .map(|module| module == Module::Dark)
                .collect(),
        })
    }

    /// The runs of dark modules of row `row`: where each starts and how
    /// many modules it has. A run is one rectangle on the screen.
    pub(crate) fn runs(&self, row: usize) -> Vec<(usize, usize)> {
        let line = &self.dark[row * self.side..(row + 1) * self.side];
        let mut runs = Vec::new();
        let mut start = None;
        for (column, dark) in line.iter().enumerate() {
            match (dark, start) {
                (true, None) => start = Some(column),
                (false, Some(from)) => {
                    runs.push((from, column - from));
                    start = None;
                }
                _ => {}
            }
        }
        if let Some(from) = start {
            runs.push((from, self.side - from));
        }
        runs
    }
}

/// The quiet zone around the code, in modules: scanners want four.
const QUIET: f32 = 4.0;
/// A scanner reads dark on light whatever the window's light is.
const PAPER: Color = Color::new(0xFF, 0xFF, 0xFF, 0xFF);
const INK: Color = Color::new(0x0B, 0x0E, 0x12, 0xFF);

/// The QR code of `data` on a white card `size` wide. When the text does
/// not fit a code the card says so.
pub(crate) fn qr_code(tokens: &Tokens, data: &str, size: f32) -> Stack {
    let card = Stack::new()
        .id("qr-code")
        .size(size, size)
        .rounded(12.0)
        .background(PAPER)
        .clip();
    let Some(modules) = Modules::of(data) else {
        return card.child(
            Row::new()
                .width(FILL)
                .height(FILL)
                .align_items(Alignment::Center)
                .justify(lurq::layout::layout_kind::Justify::Center)
                .child(text(
                    TextRole::Caption,
                    tokens.text_muted,
                    msg::qr_too_long(),
                )),
        );
    };
    let module = size / (modules.side as f32 + QUIET * 2.0);
    let mut card = card;
    for row in 0..modules.side {
        for (start, length) in modules.runs(row) {
            // A hair of overlap, so that neighbours leave no light seam
            // between them where the module is not a whole pixel.
            let (width, height) = (length as f32 * module + 0.5, module + 0.5);
            card = card.child(
                Rect::new(width, height)
                    .absolute(
                        (QUIET + start as f32) * module,
                        (QUIET + row as f32) * module,
                        width,
                        height,
                    )
                    .background(INK)
                    .pointer_events_none(),
            );
        }
    }
    card
}

#[cfg(test)]
mod tests {
    use super::*;

    const LINK: &str = "parties://night.example.org:7800/j/7KQ2M-9X01T#h=uwl8jNWgdnlHzw-g8k9uyw";

    #[test]
    fn a_link_becomes_a_square_of_modules_with_its_three_finders() {
        let modules = Modules::of(LINK).expect("a link fits a code");
        assert_eq!(modules.dark.len(), modules.side * modules.side);
        // Versions are 21, 25, 29... modules wide.
        assert_eq!((modules.side - 21) % 4, 0);
        // The finder patterns: a dark 7 by 7 frame in three corners, so
        // their outer corners are dark and the fourth corner has none.
        let at = |row: usize, column: usize| modules.dark[row * modules.side + column];
        let last = modules.side - 1;
        assert!(at(0, 0) && at(0, last) && at(last, 0));
        for offset in 0..7 {
            assert!(at(0, offset) && at(offset, 0), "the top left frame");
            assert!(at(0, last - offset), "the top right frame");
            assert!(at(last, offset), "the bottom left frame");
        }
        // The same text gives the same code.
        assert_eq!(Modules::of(LINK), Some(modules));
    }

    #[test]
    fn the_runs_of_a_row_cover_its_dark_modules_and_nothing_else() {
        let modules = Modules::of(LINK).expect("a link fits a code");
        for row in 0..modules.side {
            let mut covered = vec![false; modules.side];
            for (start, length) in modules.runs(row) {
                assert!(length > 0);
                for cell in &mut covered[start..start + length] {
                    assert!(!*cell, "runs do not overlap");
                    *cell = true;
                }
            }
            assert_eq!(
                covered,
                modules.dark[row * modules.side..(row + 1) * modules.side]
            );
        }
        // The top row starts with the seven modules of a finder.
        assert_eq!(modules.runs(0)[0], (0, 7));
    }

    #[test]
    fn a_text_too_long_for_a_code_gives_none() {
        assert_eq!(Modules::of(&"x".repeat(8_000)), None);
    }
}
