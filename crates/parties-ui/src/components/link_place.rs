//! Which link of a text is under a point, for a press the toolkit does not
//! say it of.
//!
//! A left press on a link is the link's: the toolkit finds it by the letters
//! it drew. The right one goes past the links up to the text, and nothing
//! public says which of them it went past. What the toolkit does say is
//! where the caret before a byte stands. This module makes of that the box
//! the toolkit gives a link on a row, from its first letter there to its
//! last, so that both buttons mean the same link.
//!
//! Three things make a caret say less than it seems to:
//!
//! - A byte within a shape that is drawn as one (a flag, a letter with a
//!   mark, a ligature) has none. The toolkit answers with a place all such
//!   bytes share ([`Letters::ends`] leaves them out).
//! - Where a row was broken, the byte has the caret at the end of the row
//!   before. So a letter is on the row its end is on.
//! - Where the direction of reading turns, two carets belong to one byte
//!   and the toolkit gives one of them, which may stand at the far side of
//!   the word beside the letter. The letters of a row stand edge to edge:
//!   a letter whose carets do not fit it stands at the one of them where no
//!   other letter is ([`Letters::boxes`]).

use std::ops::Range;

use unicode_segmentation::UnicodeSegmentation;

/// How far two edges that are the same may be apart, in pixels: the width
/// of a letter alone and in a word differ by less.
const SAME: f32 = 1.0;

/// The most letters that are drawn as one shape, an arrow of `-` and `>` or
/// a word of an Arabic script.
const LONGEST_SHAPE: usize = 24;

/// A text as it is laid out.
pub(super) struct Letters<'a> {
    pub(super) text: &'a str,
    /// Its links, by their bytes. The first of them always has a caret: no
    /// letter before an address is drawn as one with it.
    pub(super) links: &'a [Range<usize>],
    /// The caret before a byte: how far along its row, and the middle of the
    /// row, from the corner of the text.
    pub(super) caret: &'a dyn Fn(usize) -> Option<(f32, f32)>,
    /// Half as high as a row.
    pub(super) half_row: f32,
    /// How wide a piece of the text is.
    pub(super) width: &'a dyn Fn(&str) -> f32,
}

/// A byte a letter ends at or begins at, and its caret.
#[derive(Clone, Copy)]
struct End {
    byte: usize,
    x: f32,
    row: f32,
}

/// A letter, or what is drawn as one, on the row that was asked for.
struct Letter {
    bytes: Range<usize>,
    left: f32,
    right: f32,
}

impl Letters<'_> {
    /// The link at a point of the text, by its place among the links.
    pub(super) fn link_at(&self, (x, y): (f32, f32)) -> Option<usize> {
        let (rows, ends) = self.rows_at(y)?;
        rows.into_iter().find_map(|row| self.link_on(row, &ends, x))
    }

    /// The link that far along a row.
    fn link_on(&self, row: f32, ends: &[End], x: f32) -> Option<usize> {
        let boxes = self.boxes(ends, row);
        self.links.iter().position(|link| {
            // What is drawn as one is the link's it begins in.
            let of_link = || {
                boxes
                    .iter()
                    .filter(|letter| link.contains(&letter.bytes.start))
            };
            let left = of_link().map(|letter| letter.left).reduce(f32::min);
            let right = of_link().map(|letter| letter.right).reduce(f32::max);
            left.zip(right)
                .is_some_and(|(left, right)| (left..right).contains(&x))
        })
    }

    /// The rows at a height, and the ends of their letters. They are two
    /// where one ends and the next begins, the upper one first: to the
    /// toolkit both edges of a row are the row's, and of two links the first
    /// is pressed. The rows go down with the text, so only a few carets of
    /// the others are asked for: the toolkit goes through all it has for each.
    fn rows_at(&self, y: f32) -> Option<(Vec<f32>, Vec<End>)> {
        let len = self.text.len();
        let bytes = self.bounds();
        // Where the toolkit says a byte is that has no caret: at the last.
        let within_a_letter = (0..len).find(|at| !self.text.is_char_boundary(*at));
        let (nowhere, _) = (self.caret)(within_a_letter.unwrap_or(len))?;

        // How far down the byte at a place is, by the next one that has a
        // caret for certain.
        let down = |place: usize| {
            let shape = bytes[place..].iter().take(LONGEST_SHAPE);
            let mut carets = shape.filter_map(|at| (self.caret)(*at));
            let own = carets.find(|(x, _)| *x != nowhere);
            let own = own.or_else(|| (self.caret)(bytes[place]));
            own.map_or(f32::INFINITY, |(_, row)| row)
        };
        let places: Vec<usize> = (0..bytes.len()).collect();
        let first = places.partition_point(|place| down(*place) < y - self.half_row);
        let past = places.partition_point(|place| down(*place) <= y + self.half_row);
        // The first letter of the row begins at the end of the one before.
        let of_row = first.saturating_sub(1)..past.saturating_add(1).min(bytes.len());
        let ends = self.ends(bytes.get(of_row)?, nowhere);
        let away = |row: f32| (row - y).abs();
        let nearest = ends
            .iter()
            .map(|end| end.row)
            .min_by(|one, other| away(*one).total_cmp(&away(*other)))
            .filter(|row| away(*row) < self.half_row + SAME)?;
        let mut rows: Vec<f32> = ends
            .iter()
            .map(|end| end.row)
            .filter(|row| *row == nearest || away(*row) <= self.half_row)
            .collect();
        rows.dedup();
        Some((rows, ends))
    }

    /// Where a letter may begin or end: the bounds of what a reader takes
    /// for one, however many characters it is made up of, and of the links.
    fn bounds(&self) -> Vec<usize> {
        let mut bounds: Vec<usize> = self
            .text
            .grapheme_indices(true)
            .map(|(at, _)| at)
            .chain(self.links.iter().flat_map(|link| [link.start, link.end]))
            .chain([self.text.len()])
            .collect();
        bounds.sort_unstable();
        bounds.dedup();
        bounds
    }

    /// Those of `bytes` that have a caret of their own, which the ones the
    /// toolkit places `nowhere` have not.
    ///
    /// A letter may well stand there. It makes no difference but at the end
    /// of a link: anywhere else it is one with the letter before it. So only
    /// there is anything measured, and nothing twice, however long a text
    /// goes without a caret.
    fn ends(&self, bytes: &[usize], nowhere: f32) -> Vec<End> {
        let mut ends: Vec<End> = Vec::with_capacity(bytes.len());
        for &byte in bytes {
            let Some((x, row)) = (self.caret)(byte) else {
                continue;
            };
            let own = x != nowhere
                || byte == self.text.len()
                || self.links.iter().any(|link| link.start == byte)
                || (self.links.iter().any(|link| link.end == byte)
                    && ends.last().is_some_and(|before| {
                        // As far from the one before it as that one is wide.
                        let wide = (self.width)(&self.text[before.byte..byte]);
                        before.row == row && ((x - before.x).abs() - wide).abs() < SAME
                    }));
            if own {
                ends.push(End { byte, x, row });
            }
        }
        ends
    }

    /// The letters of a row: all whose carets fit them, and of the others
    /// those of the links.
    fn boxes(&self, ends: &[End], row: f32) -> Vec<Letter> {
        let mut edges: Vec<f32> = ends
            .iter()
            .filter(|end| end.row == row)
            .map(|end| end.x)
            .collect();
        edges.sort_by(f32::total_cmp);
        let on_row = || {
            ends.windows(2)
                .filter(|pair| pair[1].row == row)
                .map(|pair| (pair[0], pair[1]))
        };
        let fits = |begin: End, end: End| {
            let (left, right) = (begin.x.min(end.x), begin.x.max(end.x));
            // No other letter begins or ends between the two.
            let next = edges.partition_point(|edge| *edge < left + SAME / 2.0);
            let alone = edges
                .get(next)
                .is_none_or(|edge| *edge > right - SAME / 2.0);
            (begin.row == row && alone).then_some((left, right))
        };
        let mut boxes: Vec<Letter> = on_row()
            .filter_map(|(begin, end)| {
                let (left, right) = fits(begin, end)?;
                let bytes = begin.byte..end.byte;
                Some(Letter { bytes, left, right })
            })
            .collect();
        for (begin, end) in on_row().filter(|(begin, end)| fits(*begin, *end).is_none()) {
            let bytes = begin.byte..end.byte;
            if !self.links.iter().any(|link| link.contains(&bytes.start)) {
                continue;
            }
            let wide = (self.width)(&self.text[bytes.clone()]);
            // Read from the left, then from the right.
            let mut places = vec![end.x - wide, end.x];
            if begin.row == row {
                places.extend([begin.x, begin.x - wide]);
            }
            let free = places.into_iter().find(|left| {
                *left > -SAME
                    && boxes
                        .iter()
                        .all(|letter| letter.right.min(left + wide) - letter.left.max(*left) < SAME)
            });
            if let Some(left) = free {
                let right = left + wide;
                boxes.push(Letter { bytes, left, right });
            }
        }
        boxes
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use parties_proto::links::links;

    use super::*;

    const LETTER: f32 = 8.0;
    const HALF_ROW: f32 = 10.0;

    /// What was asked of the toolkit to find a link.
    struct Asked {
        link: Option<usize>,
        carets: usize,
        measured: usize,
    }

    /// `text` with a row for each line and every letter as wide as the
    /// others, however many characters it is written with.
    fn press(text: &str, at: (f32, f32)) -> Asked {
        let mut carets: Vec<Option<(f32, f32)>> = vec![None; text.len() + 1];
        let (mut x, mut row, mut end) = (0.0, HALF_ROW, (0.0, HALF_ROW));
        for (byte, letter) in text.grapheme_indices(true) {
            carets[byte] = Some((x, row));
            x += LETTER;
            if letter == "\n" {
                (x, row) = (0.0, row + 2.0 * HALF_ROW);
            }
            end = (x, row);
        }
        carets[text.len()] = Some(end);
        let (asked, measured) = (Cell::new(0), Cell::new(0));
        let letters = Letters {
            text,
            links: &links(text),
            half_row: HALF_ROW,
            // One without a caret is where the last is, on the row of the
            // toolkit's own.
            caret: &|byte| {
                asked.set(asked.get() + 1);
                Some(carets[byte].unwrap_or((end.0, HALF_ROW)))
            },
            width: &|piece| {
                measured.set(measured.get() + piece.len());
                piece.graphemes(true).count() as f32 * LETTER
            },
        };
        Asked {
            link: letters.link_at(at),
            carets: asked.get(),
            measured: measured.get(),
        }
    }

    /// A press asks for no more than the text is long, whatever it is made
    /// up of. Measured from a letter to every byte behind it, any of these
    /// with a letter of thousands of characters held the window for seconds.
    #[test]
    fn a_press_costs_no_more_than_the_text_is_long() {
        let address = "https://a.example/1";
        for piece in [
            "\u{1f468}\u{200d}",
            "\u{301}",
            "\u{1f1fa}\u{1f1e6}",
            "\u{200b}",
            "\n",
            "->",
            "a ",
        ] {
            let many = piece.repeat(3_900 / piece.chars().count());
            for text in [
                format!("e{many} {address}"),
                format!("{address} e{many}"),
                format!("{address}/e{many}"),
                format!("{address} e{many}\n{address}"),
            ] {
                for at in [(4.0, 5.0), (60.0, 5.0), (4.0, 1_005.0), (60.0, 25.0)] {
                    let asked = press(&text, at);
                    let most = 4 * text.len();
                    assert!(asked.carets < most, "{piece:?}: {}", asked.carets);
                    assert!(asked.measured < most, "{piece:?}: {}", asked.measured);
                }
            }
        }
    }

    #[test]
    fn a_link_is_found_on_its_own_row_only() {
        let text = "https://a.b\n\n\nand https://c.d so\n\n\u{200b}";
        for (at, link) in [
            // Both edges of a row are the row's.
            ((1.0, 0.0), Some(0)),
            ((1.0, 20.0), Some(0)),
            ((1.0, 40.0), None),
            ((33.0, 60.0), Some(1)),
            ((33.0, 80.0), Some(1)),
            ((1.0, 1.0), Some(0)),
            ((87.0, 19.0), Some(0)),
            ((89.0, 10.0), None),
            // The rows with nothing on them.
            ((1.0, 30.0), None),
            ((40.0, 50.0), None),
            ((31.0, 70.0), None),
            ((33.0, 61.0), Some(1)),
            ((119.0, 79.0), Some(1)),
            ((121.0, 70.0), None),
            ((40.0, 90.0), None),
        ] {
            assert_eq!(press(text, at).link, link, "{at:?}");
        }
    }

    /// The edge between two rows is of the upper one, as a left press has it,
    /// and of the lower one where the upper has no link.
    #[test]
    fn the_first_link_is_pressed_between_two_rows() {
        let text = "https://a.b\nhttps://c.d/longer";
        for (at, link) in [
            ((1.0, 19.0), Some(0)),
            ((1.0, 20.0), Some(0)),
            ((1.0, 21.0), Some(1)),
            ((100.0, 19.0), None),
            ((100.0, 20.0), Some(1)),
        ] {
            assert_eq!(press(text, at).link, link, "{at:?}");
        }
    }

    /// Its end is where the last caret of the text is, one row up.
    #[test]
    fn a_link_ends_where_the_text_does_on_another_row() {
        let text = "https://a.b so\nabcdefghij\u{e9}";
        assert_eq!(press(text, (87.0, 10.0)).link, Some(0));
        assert_eq!(press(text, (89.0, 10.0)).link, None);
    }
}
