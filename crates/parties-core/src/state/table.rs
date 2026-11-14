//! One collection of the mirror: rows by id, shared and immutable.

use core::ops::RangeBounds;
use std::collections::BTreeMap;
use std::sync::Arc;

use crate::limits::MAX_TABLE_ROWS;

/// The rows of one collection, ordered by id.
///
/// Cloning a table copies one pointer: a snapshot shares its rows with the
/// session task and with every other snapshot. The task changes its own
/// copy, and the first change after a snapshot was published copies the
/// index (one pointer per row), never the rows.
#[derive(Debug)]
pub struct Table<K, V> {
    rows: Arc<BTreeMap<K, Arc<V>>>,
}

impl<K, V> Clone for Table<K, V> {
    fn clone(&self) -> Self {
        Self {
            rows: Arc::clone(&self.rows),
        }
    }
}

impl<K, V> Default for Table<K, V> {
    fn default() -> Self {
        Self {
            rows: Arc::new(BTreeMap::new()),
        }
    }
}

/// Two tables are equal when they hold equal rows under the same ids. Two
/// copies of one table are found equal without looking at a row.
impl<K: Ord, V: PartialEq> PartialEq for Table<K, V> {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.rows, &other.rows) || *self.rows == *other.rows
    }
}

/// A collection is full: the server sent more rows than
/// [`MAX_TABLE_ROWS`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct TableFull;

impl<K: Ord + Copy, V> Table<K, V> {
    /// The row with this id.
    #[must_use]
    pub fn get(&self, id: K) -> Option<&Arc<V>> {
        self.rows.get(&id)
    }

    /// Whether this table and `other` are one and the same: no row was
    /// added, changed or removed between the two. It compares one pointer,
    /// so `false` does not say that the rows differ.
    pub(crate) fn same(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.rows, &other.rows)
    }

    /// Whether there is a row with this id.
    #[must_use]
    pub fn contains(&self, id: K) -> bool {
        self.rows.contains_key(&id)
    }

    /// How many rows there are.
    #[must_use]
    pub fn len(&self) -> usize {
        self.rows.len()
    }

    /// Whether there is no row.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }

    /// Every row with its id, in ascending order of the ids.
    pub fn iter(&self) -> impl Iterator<Item = (K, &Arc<V>)> {
        self.rows.iter().map(|(id, row)| (*id, row))
    }

    /// Every row, in ascending order of the ids.
    pub fn values(&self) -> impl Iterator<Item = &Arc<V>> {
        self.rows.values()
    }

    /// Every id, in ascending order.
    pub fn ids(&self) -> impl Iterator<Item = K> {
        self.rows.keys().copied()
    }

    /// The ids within a range, in ascending order; from the far end, in
    /// descending order.
    pub fn ids_in(&self, range: impl RangeBounds<K>) -> impl DoubleEndedIterator<Item = K> {
        self.rows.range(range).map(|(id, _)| *id)
    }

    /// Puts a row in place whatever the table held, without comparing the
    /// two. For rows that are costly to compare and known to differ.
    pub(crate) fn put(&mut self, id: K, row: V) -> Arc<V> {
        let row = Arc::new(row);
        Arc::make_mut(&mut self.rows).insert(id, Arc::clone(&row));
        row
    }

    /// Removes a row. Returns whether there was one.
    pub(crate) fn remove(&mut self, id: K) -> bool {
        if !self.rows.contains_key(&id) {
            return false;
        }
        Arc::make_mut(&mut self.rows).remove(&id).is_some()
    }

    /// The ids of the rows `matches` holds for.
    pub(crate) fn ids_where(&self, mut matches: impl FnMut(&V) -> bool) -> Vec<K> {
        self.rows
            .iter()
            .filter(|(_, row)| matches(row))
            .map(|(id, _)| *id)
            .collect()
    }
}

impl<K: Ord + Copy, V: PartialEq> Table<K, V> {
    /// Puts a row in place. Returns the row when the table changed, and
    /// `None` when it already held an equal one.
    ///
    /// # Errors
    ///
    /// [`TableFull`] when a new row would be one too many.
    pub(crate) fn upsert(&mut self, id: K, row: V) -> Result<Option<Arc<V>>, TableFull> {
        match self.rows.get(&id) {
            Some(current) if **current == row => return Ok(None),
            Some(_) => {}
            None if self.rows.len() >= MAX_TABLE_ROWS => return Err(TableFull),
            None => {}
        }
        let row = Arc::new(row);
        Arc::make_mut(&mut self.rows).insert(id, Arc::clone(&row));
        Ok(Some(row))
    }
}

impl<K: Ord + Copy, V> FromIterator<(K, V)> for Table<K, V> {
    /// A table of these rows; of two rows with one id the later stays. The
    /// table holds at most [`MAX_TABLE_ROWS`] rows: what comes after that
    /// is left out.
    fn from_iter<I: IntoIterator<Item = (K, V)>>(rows: I) -> Self {
        let mut map = BTreeMap::new();
        for (id, row) in rows {
            if map.len() >= MAX_TABLE_ROWS && !map.contains_key(&id) {
                continue;
            }
            map.insert(id, Arc::new(row));
        }
        Self {
            rows: Arc::new(map),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_equal_row_changes_nothing() {
        let mut table: Table<u64, String> = Table::default();
        assert!(table.upsert(1, "a".to_owned()).unwrap().is_some());
        assert!(table.upsert(1, "a".to_owned()).unwrap().is_none());
        assert!(table.upsert(1, "b".to_owned()).unwrap().is_some());
        assert_eq!(table.get(1).map(|row| row.as_str()), Some("b"));
    }

    #[test]
    fn a_snapshot_keeps_its_rows_when_the_table_changes() {
        let mut table: Table<u64, u32> = [(1, 10), (2, 20)].into_iter().collect();
        let snapshot = table.clone();
        assert!(table.remove(1));
        assert!(!table.remove(1));
        table.upsert(3, 30).unwrap();
        assert_eq!(snapshot.ids().collect::<Vec<_>>(), [1, 2]);
        assert_eq!(table.ids().collect::<Vec<_>>(), [2, 3]);
    }

    #[test]
    fn a_full_table_takes_changes_but_no_new_row() {
        let rows = (0..MAX_TABLE_ROWS as u64 + 5).map(|id| (id, 0u8));
        let mut table: Table<u64, u8> = rows.collect();
        assert_eq!(table.len(), MAX_TABLE_ROWS);
        assert_eq!(table.upsert(u64::MAX, 1), Err(TableFull));
        assert!(table.upsert(0, 1).unwrap().is_some());
        assert!(table.remove(0));
        assert!(table.upsert(u64::MAX, 1).unwrap().is_some());
    }
}
