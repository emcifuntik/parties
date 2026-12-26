//! Small numbers for the rows of a window.

use std::collections::BTreeMap;

/// Small numbers for 64-bit identifiers. A handle is given once and kept as
/// long as the pages of the party are.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Handles {
    by_id: BTreeMap<u64, u32>,
    last: u32,
}

impl Handles {
    /// The handle of `id`, made on first use.
    pub fn of(&mut self, id: u64) -> u32 {
        if let Some(handle) = self.by_id.get(&id) {
            return *handle;
        }
        self.last = self.last.wrapping_add(1);
        self.by_id.insert(id, self.last);
        self.last
    }

    /// The handle of `id`, when it has one.
    pub fn get(&self, id: u64) -> Option<u32> {
        self.by_id.get(&id).copied()
    }

    /// The identifier a handle stands for.
    pub fn id(&self, handle: u32) -> Option<u64> {
        self.by_id
            .iter()
            .find(|(_, given)| **given == handle)
            .map(|(id, _)| *id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_handle_stays_with_its_identifier() {
        let mut handles = Handles::default();
        let big = u64::from(u32::MAX) + 77;
        let first = handles.of(big);
        let second = handles.of(5);
        assert_ne!(first, second);
        assert_eq!(handles.of(big), first);
        assert_eq!(handles.id(first), Some(big));
        assert_eq!(handles.id(second), Some(5));
        assert_eq!(handles.id(99), None);
    }
}
