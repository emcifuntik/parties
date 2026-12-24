//! A save that is under way.

/// A save the user asked for, from the request until the party has what was
/// saved: it answers and says that something changed separately, in either
/// order. Until then the window has the texts from before, and a second
/// save would name a revision the party has left behind. A save that was
/// refused, or that ends with the connection or its time, is dropped.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Saving {
    /// The revision the change was made of.
    base_revision: u64,
    /// The party said that it took it.
    taken: bool,
}

impl Saving {
    pub const fn new(base_revision: u64) -> Self {
        Self {
            base_revision,
            taken: false,
        }
    }

    /// The party said that it took the change.
    pub const fn taken(&mut self) {
        self.taken = true;
    }

    /// Whether the change is in what the window has, which is at
    /// `revision`.
    pub const fn is_over(self, revision: u64) -> bool {
        self.taken && revision > self.base_revision
    }
}
