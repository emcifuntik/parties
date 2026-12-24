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

/// How far two edges that are the same may be apart, in pixels: the width
/// of a letter alone and in a word differ by less.
const SAME: f32 = 1.0;

/// A text as it is laid out.
pub(super) struct Letters<'a> {
    pub(super) text: &'a str,
    /// Its links, by their bytes. The first of them always has a caret: no
    /// letter before an address is drawn as one with it.
    pub(super) links: &'a [Range<usize>],
    /// The caret before a byte: how far along its row, and the middle of the
    /// row, from the corner of the text.
    pub(super) caret: &'a dyn Fn(usize) -> Option<(f32, f32)>,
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
        let (row, ends) = self.row_at(y)?;
        let boxes = self.boxes(&ends, row);
        // Between words that are read from the right, one link may stand
        // around another. The toolkit gives the press to the first of them.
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

    /// The row at a height, and the ends of its letters. The rows go down
    /// with the text, so only a few carets of the others are asked for: the
    /// toolkit goes through all it has for each.
    fn row_at(&self, y: f32) -> Option<(f32, Vec<End>)> {
        let len = self.text.len();
        let bytes: Vec<usize> = (0..=len)
            .filter(|at| self.text.is_char_boundary(*at))
            .collect();
        // Where the toolkit says a byte is that has no caret: at the last.
        let within_a_letter = (0..len).find(|at| !self.text.is_char_boundary(*at));
        let (nowhere, _) = (self.caret)(within_a_letter.unwrap_or(len))?;

        // The row of a byte, or of the next one with a caret.
        let row_from = |at: usize| {
            let after = self.text[at..]
                .char_indices()
                .map(|(offset, _)| at + offset);
            after
                .filter_map(self.caret)
                .find(|(x, _)| *x != nowhere)
                .or_else(|| (self.caret)(len))
                .map_or(f32::INFINITY, |(_, row)| row)
        };
        let below = bytes.partition_point(|at| row_from(*at) <= y);
        let row = [below.checked_sub(1), Some(below)]
            .into_iter()
            .flatten()
            .filter_map(|place| bytes.get(place))
            .map(|at| row_from(*at))
            .min_by(|one, other| (one - y).abs().total_cmp(&(other - y).abs()))?;
        // The first letter of the row begins at the end of the one before.
        let first = bytes.partition_point(|at| row_from(*at) < row);
        let past = bytes.partition_point(|at| row_from(*at) <= row);
        let bytes = &bytes[first.saturating_sub(1)..past.saturating_add(1).min(bytes.len())];
        Some((row, self.ends(bytes, nowhere)))
    }

    /// Those of `bytes` that have a caret of their own, which the ones the
    /// toolkit places `nowhere` have not.
    fn ends(&self, bytes: &[usize], nowhere: f32) -> Vec<End> {
        let mut ends: Vec<End> = Vec::with_capacity(bytes.len());
        for &byte in bytes {
            let Some((x, row)) = (self.caret)(byte) else {
                continue;
            };
            let own = x != nowhere
                || byte == self.text.len()
                || self.links.iter().any(|link| link.start == byte)
                // A letter may well stand there: then it is as far from the
                // one before it as that one is wide.
                || ends.last().is_some_and(|before| {
                    let wide = (self.width)(&self.text[before.byte..byte]);
                    before.row == row && ((x - before.x).abs() - wide).abs() < SAME
                });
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
