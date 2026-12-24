//! What the window remembers of the join dialog and of its connect.

use crate::model::Secret;

/// What the line of the party in the join dialog speaks of.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct JoinLine {
    /// The text of the dialog's field the line is about, trimmed: the
    /// join code whose party was asked. A line about another text than the
    /// field holds is no line.
    pub address: Secret<String>,
    /// The line is what a connect found out (the party asked for a join
    /// code), not what a query was answered: it is not asked about again.
    pub from_connect: bool,
}

/// The connects of the join dialog: which one it is, and whether the user
/// still waits for it.
///
/// Only the join dialog's own "Join" and the end of that connect write here.
/// A connect to a party of the list, and what the user answers when its key
/// is asked about, have nothing to do with it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct JoinAttempts {
    /// The number of the connect that was begun last. An outcome carries the
    /// number of the connect it answers.
    last: u32,
    waited_for: bool,
}

impl JoinAttempts {
    /// A connect is under way, and the user has not closed the dialog it
    /// belongs to.
    pub const fn is_under_way(self) -> bool {
        self.waited_for
    }

    /// The number of the connect that was begun last.
    pub const fn last(self) -> u32 {
        self.last
    }

    /// A connect begins: the number it goes by.
    pub const fn begin(&mut self) -> u32 {
        self.last = self.last.wrapping_add(1);
        self.waited_for = true;
        self.last
    }

    /// Nobody waits for the connect any more: its answer will be dropped.
    pub const fn give_up(&mut self) {
        self.waited_for = false;
    }

    /// The connect with `number` ended: whether it is the one the user waits
    /// for. A connect that was given up, and one before the last, is not.
    pub const fn ended(&mut self, number: u32) -> bool {
        let awaited = self.waited_for && number == self.last;
        if awaited {
            self.waited_for = false;
        }
        awaited
    }
}
