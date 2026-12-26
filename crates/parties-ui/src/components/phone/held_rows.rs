//! What keeps a list where it is under the eyes of who reads it, while rows
//! over it come and go: people arrive, leave and change their group all the
//! time.

use std::sync::{Mutex, PoisonError};

/// How many rows from the edge of the view on are looked for. When all of
/// them have gone at once, there is nothing left to hold.
const LOOKED_FOR: usize = 64;

/// The rows of a list as they were drawn last: the key and the upper edge of
/// each, from the top down.
pub(super) struct HeldRows<K>(Mutex<Vec<(K, f32)>>);

impl<K> Default for HeldRows<K> {
    fn default() -> Self {
        Self(Mutex::default())
    }
}

impl<K: PartialEq> HeldRows<K> {
    /// The list is drawn anew with the rows `now`. Where a view that began at
    /// `view` has to begin to show the same: the first row in it that is still
    /// there and did not go past another stays where it was. `None` when that
    /// is where it is, or when there is no such row.
    pub(super) fn follow(&self, now: Vec<(K, f32)>, view: f32) -> Option<f32> {
        let mut rows = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let before = std::mem::replace(&mut *rows, now);
        if before == *rows {
            return None;
        }
        let is_at = |key: &K| rows.iter().find(|(here, _)| here == key).map(|row| row.1);
        let first = before
            .partition_point(|(_, top)| *top <= view)
            .saturating_sub(1);
        // The nearest row over the view tells whether the first in it moved.
        let above = before[..first].iter().rev().take(LOOKED_FOR);
        let mut over = above.map(|(key, _)| is_at(key)).find_map(|top| top);
        let in_view = before[first..].iter().take(LOOKED_FOR);
        let mut left = in_view
            .filter_map(|(key, was)| is_at(key).map(|is| (*was, is)))
            .peekable();
        while let Some((was, is)) = left.next() {
            let is_under = over.is_none_or(|over| over < is);
            if is_under && left.peek().is_none_or(|(_, next)| is < *next) {
                return (was != is).then_some((view + is - was).max(0.0));
            }
            over = Some(is);
        }
        None
    }

    /// The list is another one, of which nothing has to stay where it was.
    pub(super) fn forget(&self) {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A list whose rows are 10 high, called by the letters of `keys`.
    fn rows(keys: &str) -> Vec<(char, f32)> {
        (0..)
            .zip(keys.chars())
            .map(|(place, key): (u8, char)| (key, f32::from(place) * 10.0))
            .collect()
    }

    /// Where a view at `view` goes when the rows `before` become `now`.
    fn goes(before: &str, now: &str, view: f32) -> Option<f32> {
        let held = HeldRows::default();
        assert_eq!(held.follow(rows(before), view), None);
        held.follow(rows(now), view)
    }

    #[test]
    fn what_changes_over_the_view_moves_it_and_what_changes_under_it_does_not() {
        assert_eq!(goes("abcdef", "xabcdef", 25.0), Some(35.0));
        assert_eq!(goes("abcdef", "bcdef", 25.0), Some(15.0));
        assert_eq!(goes("abcdef", "abcdxyef", 25.0), None);
        assert_eq!(goes("abcdef", "abcdef", 25.0), None);
    }

    #[test]
    fn the_next_row_is_held_when_the_first_has_gone() {
        // The view began in the middle of "c".
        assert_eq!(goes("abcdef", "abdef", 25.0), Some(15.0));
        assert_eq!(goes("abcdef", "xabdef", 25.0), None);
        // It went elsewhere in the list, and is not run after.
        assert_eq!(goes("abcdef", "cabdef", 25.0), None);
        assert_eq!(goes("abcdef", "abdefc", 25.0), Some(15.0));
        assert_eq!(goes("abcdef", "abdcef", 25.0), None);
        assert_eq!(goes("abcdef", "xyz", 25.0), None);
        assert_eq!(goes("abcdef", "", 25.0), None);
    }

    #[test]
    fn another_list_holds_nothing_of_the_one_before() {
        let held = HeldRows::default();
        held.follow(rows("abc"), 15.0);
        held.forget();
        assert_eq!(held.follow(rows("xabc"), 15.0), None);
    }
}
