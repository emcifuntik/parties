//! Rows of known heights, of which a long list builds only those near its
//! view.
//!
//! The virtualized list of the toolkit is a container that scrolls by
//! itself, and each of its rows stands alone. Here one scroll goes around
//! several panels, a panel lies whole under its rows, and so does the block
//! of the room the user is in. Every height is known beforehand, so nothing
//! has to be measured either: a row stands where it would stand if all of
//! them were built.

use std::{
    ops::Range,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
};

use lurq::{
    app::{ctx::Ctx, events::ScrollEvent},
    components::{Column, ScrollVertical, Stack},
    core::Signal,
    layout::{
        layout_kind::ScrollState,
        scrollbar::{ScrollBarStyle, ScrollBarVisibility},
    },
    node::{Element, FocusRows},
};

use crate::{
    components::{control::Grouped, surface::FILL},
    theme::{Animated, Tokens, tokens::RADIUS_PANEL},
};

/// The longest list that is built whole, and the most tiles.
const WHOLE: usize = 50;
const WHOLE_TILES: usize = 60;
/// How far above and below the view of a longer one rows are built.
const AROUND: f32 = 256.0;
/// How far the view goes before the rows around it are built anew: they
/// reach twice as far.
const DRIFT: f32 = AROUND / 2.0;

/// Space between the scroll bar and the edge it runs along.
const BAR_IN: f32 = 3.0;

/// Something of a list, with its place in it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Placed<T> {
    pub(super) item: T,
    pub(super) top: f32,
    pub(super) height: f32,
    /// Where it begins across the list and how wide it is, if not as wide as
    /// the list.
    across: Option<(f32, f32)>,
}

impl<T> Placed<T> {
    pub(super) fn bottom(&self) -> f32 {
        self.top + self.height
    }
}

/// Puts `items`, each with its height, under each other with `gap` between
/// them.
pub(super) fn placed<T>(items: impl IntoIterator<Item = (T, f32)>, gap: f32) -> Vec<Placed<T>> {
    let mut top = 0.0;
    items
        .into_iter()
        .map(|(item, height)| {
            let here = Placed {
                item,
                top,
                height,
                across: None,
            };
            top += height + gap;
            here
        })
        .collect()
}

/// Puts `items`, all of one `size`, beside each other in `columns` and in rows
/// under each other, with `gap` between them both ways.
pub(super) fn in_columns<T>(
    items: impl IntoIterator<Item = T>,
    columns: usize,
    size: (f32, f32),
    gap: f32,
) -> Vec<Placed<T>> {
    let columns = columns.max(1);
    (0..)
        .zip(items)
        .map(|(number, item): (usize, T)| Placed {
            item,
            top: (number / columns) as f32 * (size.1 + gap),
            height: size.1,
            across: Some(((number % columns) as f32 * (size.0 + gap), size.0)),
        })
        .collect()
}

/// The height of a list.
pub(super) fn height<T>(rows: &[Placed<T>]) -> f32 {
    rows.last().map_or(0.0, Placed::bottom)
}

/// Where the view of a list is, and which rows that takes.
pub(super) struct LongList {
    stops: Arc<Stops>,
    built: Arc<Built>,
    /// Goes up when other rows have to be built.
    moved: Signal<u32>,
    /// Where the next layout puts the view.
    goes_to: Mutex<Option<f32>>,
}

impl LongList {
    pub(super) fn new(ctx: &mut Ctx) -> Self {
        Self {
            stops: Arc::default(),
            built: Arc::default(),
            moved: ctx.signal(0),
            goes_to: Mutex::default(),
        }
    }

    pub(super) fn scroll(&self) -> &ScrollState {
        &self.stops.scroll
    }

    fn goes_to(&self) -> MutexGuard<'_, Option<f32>> {
        self.goes_to.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Where the view is, or where the next layout puts it.
    pub(super) fn view(&self) -> f32 {
        self.goes_to().unwrap_or_else(|| self.scroll().scroll_y())
    }

    /// Puts the view at `view` with what is drawn now: a render that says it
    /// before it builds the list has the rows built that are seen there.
    pub(super) fn go_to(&self, view: f32) {
        *self.goes_to() = Some(view);
        self.scroll().set_scroll_pending(0.0, view);
    }

    /// Every render of a component with a list begins with this: it may draw
    /// none, and then no other rows are ever to be built.
    pub(super) fn begin(&self) {
        *self.built.at() = None;
    }

    /// The rows to build of `rows`, whose list begins `above` under the
    /// start of what scrolls, in a window `window` high. Up to `whole` are
    /// all built.
    fn near<T>(
        &self,
        rows: &[Placed<T>],
        whole: usize,
        (above, window): (f32, f32),
    ) -> Range<usize> {
        if rows.len() <= whole {
            return 0..rows.len();
        }
        self.moved.get();
        let view = self.view();
        *self.built.at() = Some(view);
        // A list that lost rows is shorter than the view was far: what is
        // laid out next shows its end.
        let view = view.min((above + height(rows) - window).max(0.0));
        let from = view - above - AROUND;
        let to = view - above + window + AROUND;
        let first = rows.partition_point(|row| row.bottom() < from);
        let end = rows.partition_point(|row| row.top <= to);
        first..end.max(first)
    }

    /// What scrolls, around `content`.
    pub(super) fn scrolls(&self, tokens: &Tokens, content: impl Into<Element>) -> ScrollVertical {
        let (moved, built) = (self.moved.clone(), Arc::clone(&self.built));
        let scroll = self.scroll().clone();
        ScrollVertical::new(content.into())
            .with_scroll_state(scroll.clone())
            .scrollbar(indicator(tokens))
            .width(FILL)
            .on_scroll(move |event: ScrollEvent| {
                // The handler runs before the view moves.
                let view = (scroll.scroll_y() - event.delta_y).max(0.0);
                if built.drifted(view) {
                    moved.update(|times| *times = times.wrapping_add(1));
                }
            })
    }

    /// The list of `rows`: one stop of Tab, whose arrows go through the rows
    /// that `is_stop`, built or not. `draw` makes a row, which has a key,
    /// from the number it says with `focus_row` if it is one of those. The
    /// list begins `above` under the start of what scrolls, in a window
    /// `window` high. A render that asks runs again when the view takes
    /// other rows.
    pub(super) fn list<T>(
        &self,
        rows: &[Placed<T>],
        around: (f32, f32),
        is_stop: impl Fn(&T) -> bool,
        draw: impl Fn(&T, usize) -> (String, Element),
    ) -> Column {
        self.list_with(None, rows, around, is_stop, draw)
    }

    /// [`Self::list`] with the row `kept` built wherever the view is: what
    /// is to get the focus has to be there.
    pub(super) fn list_with<T>(
        &self,
        kept: Option<usize>,
        rows: &[Placed<T>],
        around: (f32, f32),
        is_stop: impl Fn(&T) -> bool,
        draw: impl Fn(&T, usize) -> (String, Element),
    ) -> Column {
        let near = self.near(rows, WHOLE, around);
        let is_built = |index| near.contains(&index) || kept == Some(index);
        let stack = Stack::new();
        self.build(stack, rows, around.0, is_built, is_stop, |row, stop| {
            let (key, element) = draw(&row.item, stop);
            Column::new()
                .key(key)
                .absolute(0.0, row.top, FILL, row.height)
                .child(element)
                .into()
        })
    }

    /// [`Self::list`] of tiles from [`in_columns`]. While all of them are
    /// built ([`Self::all_tiles`]) one that is taken away leaves in its own
    /// way: `draw` gives it one.
    pub(super) fn tiles<T>(
        &self,
        tiles: &[Placed<T>],
        around: (f32, f32),
        is_stop: impl Fn(&T) -> bool,
        draw: impl Fn(&T, usize) -> (String, Stack),
    ) -> Column {
        let near = self.near(tiles, WHOLE_TILES, around);
        let is_built = |index| near.contains(&index);
        let stack = Stack::new().keeps_leaving();
        self.build(stack, tiles, around.0, is_built, is_stop, |place, stop| {
            let (key, tile) = draw(&place.item, stop);
            let (left, width) = place.across.unwrap_or_default();
            tile.key(key)
                .absolute(left, place.top, width, place.height)
                .into()
        })
    }

    /// Whether `count` tiles are all built, wherever the view is.
    pub(super) const fn all_tiles(count: usize) -> bool {
        count <= WHOLE_TILES
    }

    /// Fills `stack` with those of `rows` that are built, as `draw` makes them
    /// from the row and the number of the stop it is.
    fn build<T>(
        &self,
        stack: Stack,
        rows: &[Placed<T>],
        above: f32,
        is_built: impl Fn(usize) -> bool,
        is_stop: impl Fn(&T) -> bool,
        draw: impl Fn(&Placed<T>, usize) -> Element,
    ) -> Column {
        let mut stack = stack.width(FILL).height(height(rows));
        let mut tops = Vec::new();
        for (index, row) in rows.iter().enumerate() {
            if is_built(index) {
                stack = stack.child(draw(row, tops.len()));
            }
            if is_stop(&row.item) {
                tops.push(above + row.top);
            }
        }
        *self.stops.tops() = tops;
        Column::new()
            .width(FILL)
            .arrows()
            .focus_rows(self.stops.clone())
            .child(stack)
    }

    /// Asks for other rows where the view went without a scroll that was
    /// heard of. A component with a list calls it after its layout.
    pub(super) fn after_layout(&self) {
        *self.goes_to() = None;
        if self.built.drifted(self.scroll().scroll_y()) {
            self.moved.update(|times| *times = times.wrapping_add(1));
        }
    }
}

/// The bar of what scrolls: seen while it does and a little after, inside the
/// edge of its panel and clear of the corners.
pub(super) fn indicator(tokens: &Tokens) -> ScrollBarStyle {
    ScrollBarStyle {
        thumb_color: tokens.text_faint,
        ..ScrollBarStyle::indicator()
    }
    .insets(BAR_IN, RADIUS_PANEL)
}

/// The bar of what a finger moves without being told that it can.
pub(super) fn no_bar() -> ScrollBarStyle {
    ScrollBarStyle {
        visible: ScrollBarVisibility::Never,
        ..ScrollBarStyle::indicator()
    }
}

/// Where the view was when rows of a list too long to be built whole were
/// built last. Nowhere while there is no such list.
#[derive(Default)]
struct Built(Mutex<Option<f32>>);

impl Built {
    fn at(&self) -> MutexGuard<'_, Option<f32>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Whether a view that begins at `view` takes other rows.
    fn drifted(&self, view: f32) -> bool {
        self.at().is_some_and(|built| (built - view).abs() > DRIFT)
    }
}

/// Where the rows the arrows go through stand in what scrolls, built or not.
#[derive(Default)]
struct Stops {
    scroll: ScrollState,
    tops: Mutex<Vec<f32>>,
}

impl Stops {
    fn tops(&self) -> MutexGuard<'_, Vec<f32>> {
        self.tops.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl FocusRows for Stops {
    fn count(&self) -> usize {
        self.tops().len()
    }

    fn label(&self, _row: usize) -> Option<String> {
        None
    }

    /// Brings the row about into the view: that builds it, and the toolkit
    /// brings what takes the focus in whole.
    fn reveal(&self, row: usize) {
        if let Some(top) = self.tops().get(row).copied() {
            let middle = self.scroll.viewport_height() / 2.0;
            self.scroll.set_scroll(0.0, (top - middle).max(0.0));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rows_stand_under_each_other() {
        let rows = placed([("a", 48.0), ("b", 44.0), ("c", 32.0)], 2.0);
        let tops: Vec<f32> = rows.iter().map(|row| row.top).collect();
        assert_eq!(tops, [0.0, 50.0, 96.0]);
        assert_eq!(height(&rows), 128.0);
        assert_eq!(height::<()>(&[]), 0.0);
    }

    #[test]
    fn tiles_stand_beside_each_other_and_the_last_row_is_not_stretched() {
        let tiles = in_columns(1..=5, 3, (100.0, 112.0), 12.0);
        let places: Vec<_> = tiles.iter().map(|tile| (tile.across, tile.top)).collect();
        assert_eq!(
            places,
            [
                (Some((0.0, 100.0)), 0.0),
                (Some((112.0, 100.0)), 0.0),
                (Some((224.0, 100.0)), 0.0),
                (Some((0.0, 100.0)), 124.0),
                (Some((112.0, 100.0)), 124.0),
            ]
        );
        assert_eq!(height(&tiles), 236.0);
    }
}
