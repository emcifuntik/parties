//! What is being attached to the message being written and is no upload yet.
//!
//! A pasted picture becomes an upload once it was made a file, and files
//! once the disk said what their paths lead to. Until then the engine
//! knows nothing of them, but the user does: they pasted them. So the
//! window holds a row for each from the moment of the paste, shows it as a
//! chip and does not send the message without it.
//!
//! A row ends when the driver says what became of it, when its chip is
//! taken off, when the connection is lost, and when the window leaves the
//! chat. The driver watches the rows: what is not among them any more is
//! not attached ([`super::super::driver`]).

use crate::live::effect::Effect;

/// One paste, or the files of one dialog, on the way to being uploads.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Attaching {
    /// The number of its chip. It is no number of a transfer: those are
    /// counted up from one, these down from the largest.
    pub number: u64,
    /// The name in its chip.
    pub name: String,
    /// How many files of a message it takes at most.
    pub places: usize,
}

/// What is being attached to the message being written in the chat on
/// show, in the order it was asked for. Each row takes a place of a
/// message or more, so there are never more rows than
/// [`Chat::MAX_UPLOADS`](crate::model::Chat::MAX_UPLOADS).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AttachingRows {
    rows: Vec<Attaching>,
    /// How many rows there ever were.
    begun: u64,
}

impl AttachingRows {
    /// Adds a row and returns its number.
    pub fn begin(&mut self, name: String, places: usize) -> u64 {
        let number = u64::MAX - self.begun;
        self.begun += 1;
        self.rows.push(Attaching {
            number,
            name,
            places,
        });
        number
    }

    /// Takes a row away. Returns whether it was there.
    pub fn end(&mut self, number: u64) -> bool {
        let rows = self.rows.len();
        self.rows.retain(|row| row.number != number);
        self.rows.len() != rows
    }

    /// Takes every row away.
    pub fn clear(&mut self) {
        self.rows.clear();
    }

    /// Takes the rows away whose effect is among `effects`, which nobody
    /// runs: the driver will say nothing of them.
    pub fn not_asked(&mut self, effects: &[Effect]) {
        for effect in effects {
            if let Effect::Chat(ask) = effect
                && let Some(number) = ask.call.row()
            {
                self.end(number);
            }
        }
    }

    pub fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }

    pub fn iter(&self) -> impl Iterator<Item = &Attaching> {
        self.rows.iter()
    }

    /// How many files of a message the rows take at most.
    pub fn places(&self) -> usize {
        self.rows.iter().map(|row| row.places).sum()
    }
}
