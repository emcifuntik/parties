//! The grid the stage of a voice room lays its tiles out in, whatever they
//! are: how high its rows are, and where it stands.
//!
//! A row is as high as its share of the stage and never higher than
//! [`TALLEST`], so that few tiles in a tall window keep the shape of a tile.
//! The grid stands in the middle of the stage. With more rows than the stage
//! has room for, each as low as it gets, the stage scrolls.

use lurq::{
    components::{Column, Grid, ScrollVertical},
    layout::{Alignment, grid::GridTrack, layout_kind::Justify},
    node::Element,
};

use super::surface::{FILL, scrollbar};
use crate::theme::Tokens;

/// Between two tiles.
pub(super) const GAP: f32 = 12.0;
/// The highest a row gets: a tile of half the stage has the shape of a
/// picture then.
const TALLEST: f32 = 285.0;

/// The height of each of `rows` rows in a stage of `height`, and never under
/// `least`.
pub(super) fn row_height(rows: usize, height: f32, least: f32) -> f32 {
    let rows = rows.max(1) as f32;
    ((height - GAP * (rows - 1.0)) / rows).clamp(least, TALLEST)
}

/// `grid` with `rows` rows of `row`, in the middle of a stage of `height`.
pub(super) fn in_the_middle(
    tokens: &Tokens,
    grid: Grid,
    (rows, row): (usize, f32),
    height: f32,
) -> Element {
    let tall = rows as f32 * row + GAP * (rows.max(1) - 1) as f32;
    let grid = grid
        .rows(vec![GridTrack::Px(row); rows])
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
}
