//! What the window says without being asked: that it is reconnecting, and
//! short notices of things that just happened.

use super::{Avatar, PartyId};
use crate::msg;

/// The client lost a party and is trying to get back to it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Reconnecting {
    /// The party: its name says nothing about which one it is, another may
    /// have the same. `None` for one that is not among the user's parties.
    pub party_id: Option<PartyId>,
    /// The name of the party.
    pub party: String,
    /// Which attempt comes next, counted from 1.
    pub attempt: u32,
    /// When it comes, ready to show: "in 4 s".
    pub next_try: String,
    /// The voice room the user will be put back into, if they were in one.
    pub rejoin: Option<String>,
}

impl Reconnecting {
    /// "Reconnecting to Night Shift, attempt 2".
    pub fn title(&self) -> String {
        msg::reconnect_title(&self.party, self.attempt)
    }

    /// Whether it is `party` that was lost.
    pub fn is_of(&self, party: PartyId) -> bool {
        self.party_id == Some(party)
    }

    /// "Next try in 4 s. You will rejoin General."
    pub fn detail(&self) -> String {
        match &self.rejoin {
            Some(room) => msg::reconnect_detail_rejoin(&self.next_try, room),
            None => msg::reconnect_detail(&self.next_try),
        }
    }
}

/// A short notice that leaves by itself.
#[derive(Clone, Debug, PartialEq)]
pub struct Toast {
    pub id: u32,
    pub kind: ToastKind,
    pub text: String,
}

#[derive(Clone, Debug, PartialEq)]
pub enum ToastKind {
    /// Something the user asked for was done: "Join code copied".
    Done,
    /// Something a member did: "Nadia joined with your join code".
    Member(Avatar),
    /// Somebody took the user to another room: "You were moved to Lobby."
    Moved,
    /// Something failed: "Could not reach night.example.org".
    Failed,
}

/// The most notices shown at once; an older one gives way to a new one.
pub const MAX_TOASTS: usize = 3;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_banner_says_what_happens_next() {
        let mut banner = Reconnecting {
            party_id: Some(PartyId(1)),
            party: "Night Shift".to_owned(),
            attempt: 2,
            next_try: "in 4 s".to_owned(),
            rejoin: Some("General".to_owned()),
        };
        assert_eq!(banner.title(), "Reconnecting to Night Shift, attempt 2");
        assert_eq!(banner.detail(), "Next try in 4 s. You will rejoin General.");
        banner.rejoin = None;
        assert_eq!(banner.detail(), "Next try in 4 s.");
    }
}
