//! Where the view of a list has to go to show the same while rows over it
//! come and go.
//!
//! The toolkit's list does so by itself, but builds every row it never built
//! for it, 256 in a frame: with more the messages are gone for that frame.
//! Asked for a place it builds what is there and no more. So the place is
//! counted here, from the same heights as the list counts with, and once
//! more when the rows that were built for it turn out higher or lower.

use std::{
    collections::{HashMap, HashSet},
    sync::{Mutex, MutexGuard, PoisonError},
};

use super::part::Item;

/// How high each row is, by its key: as it was laid out, or as it is guessed
/// to be until then.
#[derive(Default)]
pub(super) struct Heights(Mutex<HashMap<String, f32>>);

impl Heights {
    fn rows(&self) -> MutexGuard<'_, HashMap<String, f32>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The row was laid out with this height.
    pub(super) fn laid_out(&self, key: &str, height: f32) {
        if let Some(row) = self.rows().get_mut(key) {
            *row = height;
        }
    }

    pub(super) fn of(&self, item: &Item) -> f32 {
        let known = self.rows().get(&item.key).copied();
        known.unwrap_or_else(|| item.line.guessed_height())
    }

    /// The rows are these now. A guess is made once: the list has not counted
    /// anew when a line far away was changed meanwhile.
    pub(super) fn follow(&self, now: &[Item]) {
        let mut before = std::mem::take(&mut *self.rows());
        let heights = now.iter().map(|item| {
            let known = before.remove(&item.key);
            let height = known.unwrap_or_else(|| item.line.guessed_height());
            (item.key.clone(), height)
        });
        let heights = heights.collect();
        *self.rows() = heights;
    }

    /// The upper edge of each row, and the lower one of the last.
    fn edges(&self, items: &[Item]) -> Vec<f32> {
        let mut edge = 0.0;
        let under = items.iter().map(|item| {
            edge += self.of(item);
            edge
        });
        std::iter::once(0.0).chain(under).collect()
    }

    /// The upper edge of the row with this key.
    pub(super) fn top(&self, items: &[Item], key: &str) -> Option<f32> {
        let at = items.iter().position(|item| item.key == key)?;
        Some(items[..at].iter().map(|item| self.of(item)).sum())
    }

    /// What to hold while the rows `before` become `now`: the first row in
    /// the view from `y` on that is still there. `None` when nothing over it
    /// changed, or when there is no such row.
    pub(super) fn held(&self, before: &[Item], now: &[Item], y: f32) -> Option<Held> {
        let edges = self.edges(before);
        let first = edges[1..].partition_point(|under| *under <= y);
        let here: HashSet<_> = now.iter().map(|item| &item.key).collect();
        // The first row of all stays the first when others come under it.
        let is_kept = |at: &usize| before[*at].id().is_some() && here.contains(&before[*at].key);
        let mut from_the_view = (first..before.len()).chain((0..first).rev());
        let kept = from_the_view.find(is_kept)?;
        let through = first.max(kept).min(before.len() - 1);
        if now.get(..=through) == Some(&before[..=through]) {
            return None;
        }
        Some(Held {
            key: before[kept].key.clone(),
            under: y - edges[kept],
            asked: None,
            landed: None,
        })
    }
}

/// The row that stays where it is in view while those over it change.
#[derive(Debug, PartialEq)]
pub(super) struct Held {
    key: String,
    /// The upper edge of the view is so far under that of the row.
    under: f32,
    /// Where the view was sent for it.
    asked: Option<f32>,
    /// Where the layout after that put the view. `None` until then.
    landed: Option<f32>,
}

impl Held {
    /// Where the view, which is at `y`, has to begin. `None` when it is
    /// there: the layout showed nothing of the rows over it that was not
    /// known. Or when the user went on meanwhile.
    pub(super) fn place(&mut self, heights: &Heights, items: &[Item], y: f32) -> Option<f32> {
        if self.landed.is_some_and(|landed| landed != y) {
            return None;
        }
        let place = (heights.top(items, &self.key)? + self.under).max(0.0);
        if self.landed.is_some() && self.asked == Some(place) {
            return None;
        }
        self.asked = Some(place);
        self.landed = None;
        Some(place)
    }

    /// Where the view will be after the next layout.
    pub(super) fn on_its_way(&self) -> Option<f32> {
        self.asked.filter(|_| self.landed.is_none())
    }

    pub(super) fn landed(&mut self, y: f32) {
        self.landed = Some(y);
    }
}

#[cfg(test)]
#[path = "place_tests.rs"]
mod tests;
