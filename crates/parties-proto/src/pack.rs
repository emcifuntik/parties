//! Spreading the entries of repeated fields over several frames: what the
//! `Ready` snapshot ([`crate::snapshot`]) and the pages of bulk requests
//! ([`crate::bulk`]) have in common.
//!
//! A part is a message of the type that is split. The fields that are sent
//! once open the first part; the entries follow in order, and a new part
//! starts whenever the next entry would not fit the budget of a frame.

use prost::Message;

/// The most a field key costs: two bytes cover every field number below
/// 2048, and no repeated field of this schema has a greater one.
const MAX_KEY_LEN: usize = 2;

/// What one entry of a repeated field adds to the encoded message, at
/// most: its key, its length and its bytes.
fn entry_cost(len: usize) -> usize {
    MAX_KEY_LEN + prost::length_delimiter_len(len) + len
}

/// A part of the message that does not fit a frame by itself: an entry, or
/// the fields that are sent once. Holds its encoded length.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct PartTooLarge(pub(crate) usize);

/// Fills parts of type `P` up to the budget of a frame.
pub(crate) struct Packer<P> {
    /// The part being filled.
    current: P,
    /// An upper bound of the encoded length of `current`.
    used: usize,
    /// The most a part may take.
    budget: usize,
    /// The parts that are full.
    full: Vec<P>,
}

impl<P: Message + Default> Packer<P> {
    /// Starts with `head`: the message with its repeated fields taken out,
    /// which is what the first part opens with.
    pub(crate) fn new(head: P, budget: usize) -> Result<Self, PartTooLarge> {
        let used = head.encoded_len();
        if used > budget {
            return Err(PartTooLarge(used));
        }
        Ok(Self {
            current: head,
            used,
            budget,
            full: Vec::new(),
        })
    }

    /// Adds one entry of a repeated field, starting a new part when the
    /// current one is full.
    pub(crate) fn push<T: Message>(
        &mut self,
        entry: T,
        field: impl FnOnce(&mut P) -> &mut Vec<T>,
    ) -> Result<(), PartTooLarge> {
        self.push_with(entry, |part, entry| field(part).push(entry))
    }

    /// As [`Packer::push`], where `put` puts the entry into the repeated
    /// field of the part.
    pub(crate) fn push_with<T: Message>(
        &mut self,
        entry: T,
        put: impl FnOnce(&mut P, T),
    ) -> Result<(), PartTooLarge> {
        let len = entry.encoded_len();
        let cost = entry_cost(len);
        if cost > self.budget {
            return Err(PartTooLarge(len));
        }
        if self.used + cost > self.budget {
            self.full.push(core::mem::take(&mut self.current));
            self.used = 0;
        }
        put(&mut self.current, entry);
        self.used += cost;
        Ok(())
    }

    /// The parts, in the order they are sent: at least one.
    pub(crate) fn finish(self) -> Vec<P> {
        let mut parts = self.full;
        parts.push(self.current);
        parts
    }
}
