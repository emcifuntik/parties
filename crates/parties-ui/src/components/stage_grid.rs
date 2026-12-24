//! The grid the stage of a voice room lays its tiles out in, whatever they
//! are: how high its rows are, and where it stands.
//!
//! A row is as high as its share of the stage and never higher than
//! [`TALLEST`], so that few tiles in a tall window keep the shape of a tile.
//! The one screen or camera of a room is no such tile: its row has its whole
//! share, for the picture. The grid stands in the middle of the stage. With
//! more rows than the stage has room for, each as low as it gets, the stage
//! scrolls.

use lurq::{
    components::{Column, Grid, ScrollVertical},
    layout::{Alignment, grid::GridTrack, layout_kind::Justify},
    node::{Element, dimension::Dimension},
};

use super::surface::{FILL, scrollbar};
use crate::theme::Tokens;

/// Between two tiles.
pub(super) const GAP: f32 = 12.0;
/// The highest a row gets: a tile of half the stage has the shape of a
/// picture then.
const TALLEST: f32 = 285.0;

/// What each of `rows` rows has of a stage of `height`.
fn share(rows: usize, height: f32) -> f32 {
    let rows = rows.max(1) as f32;
    (height - GAP * (rows - 1.0)) / rows
}

/// The height of each of `rows` rows in a stage of `height`, and never under
/// `least`.
pub(super) fn row_height(rows: usize, height: f32, least: f32) -> f32 {
    share(rows, height).clamp(least, TALLEST)
}

/// The heights of `rows` rows of `row` in a stage of `height` when a stream
/// stands in the first: that one has its whole share. No more than that
/// where the others leave some: a still is cut to its tile, and a higher one
/// would show less of it.
pub(super) fn with_a_stream(rows: usize, row: f32, height: f32) -> Vec<f32> {
    let mut heights = vec![row; rows];
    if let Some(first) = heights.first_mut() {
        *first = first.max(share(rows, height));
    }
    heights
}

/// How wide the grid is that fills `columns` of the `most` columns of a
/// stage of `width`: few tiles are no wider than many, and stand in the
/// middle.
pub(super) fn width_of(columns: usize, most: usize, width: f32) -> Dimension {
    if columns >= most {
        return FILL;
    }
    let column = (width - GAP * (most - 1) as f32) / most as f32;
    let gaps = columns.saturating_sub(1) as f32 * GAP;
    Dimension::Px((columns as f32 * column + gaps).max(0.0))
}

/// `grid` with rows of the heights in `rows`, in the middle of a stage of
/// `height`.
pub(super) fn in_the_middle(tokens: &Tokens, grid: Grid, rows: Vec<f32>, height: f32) -> Element {
    let tall = rows.iter().sum::<f32>() + GAP * rows.len().saturating_sub(1) as f32;
    let grid = grid
        .rows(rows.into_iter().map(GridTrack::Px))
        .gap(GAP)
        .height(tall);
    // Half a pixel: the shares of a height do not add up to it exactly.
    if tall > height + 0.5 {
        return ScrollVertical::new(grid)
            .id("stage-scroll")
            .scrollbar(scrollbar(tokens))
            .width(FILL)
            .flex(1.0)
            .into();
    }
    Column::new()
        .width(FILL)
        .flex(1.0)
        .align_items(Alignment::Center)
        .justify(Justify::Center)
        .child(grid)
        .into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rows_share_the_stage_between_the_least_and_the_tallest() {
        // One row in a tall stage keeps the shape of a tile.
        assert_eq!(row_height(1, 1100.0, 112.0), TALLEST);
        assert_eq!(row_height(0, 1100.0, 112.0), TALLEST);
        // Two rows and the gap between them fill a lower one.
        assert_eq!(row_height(2, 492.0, 112.0), 240.0);
        // So many that they would be lower than a tile can be.
        assert_eq!(row_height(9, 492.0, 112.0), 112.0);
    }

    #[test]
    fn the_row_of_a_stream_has_its_whole_share() {
        assert_eq!(with_a_stream(1, TALLEST, 1100.0), [1100.0]);
        // The people under it are no higher than they are without it.
        assert_eq!(with_a_stream(2, TALLEST, 1100.0), [544.0, TALLEST]);
        assert_eq!(with_a_stream(2, 240.0, 492.0), [240.0, 240.0]);
        // And it is no lower than they are where the stage scrolls.
        assert_eq!(with_a_stream(5, 112.0, 492.0), [112.0; 5]);
        assert!(with_a_stream(0, TALLEST, 492.0).is_empty());
    }
}
