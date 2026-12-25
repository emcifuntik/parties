//! Who can be taken to another voice room, which rooms take them, and who
//! is on the way.

pub use parties_perm::MoveRefusal;

use super::{RoomId, UserId};
use crate::msg;

/// The moves between the voice rooms of the party in view.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MemberMoves {
    /// Everybody the user may take to another room, themself included.
    pub movable: Vec<Movable>,
    /// The moves the party has not carried out yet, at most one for a
    /// member.
    pub under_way: Vec<MoveUnderWay>,
}

/// Somebody the user may take to another voice room.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Movable {
    pub user: UserId,
    /// It is the user, who joins a room and is not moved to it.
    pub is_self: bool,
    /// The rooms they are in: none for a user who is in no voice room.
    pub rooms: Vec<RoomId>,
    /// The rooms that do not take them, and why. Every other room does.
    pub refused: Vec<(RoomId, MoveRefusal)>,
}

/// A member on the way to another voice room.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MoveUnderWay {
    pub user: UserId,
    pub to: RoomId,
    /// It takes longer than most: the room says "Moving".
    pub said: bool,
}

impl Movable {
    /// Whether `room` takes them, and why not. What lights a room up, what
    /// a drop does and what the list of a card offers all ask this.
    pub fn taken_by(&self, room: RoomId) -> Result<(), MoveRefusal> {
        match self.refused.iter().find(|(refusing, _)| *refusing == room) {
            Some((_, refusal)) => Err(*refusal),
            None => Ok(()),
        }
    }
}

impl MemberMoves {
    /// The member, while the user may take them to another room and they
    /// are not on the way to one.
    pub fn movable(&self, user: UserId) -> Option<&Movable> {
        let there = self.movable.iter().find(|movable| movable.user == user);
        there.filter(|_| self.way_of(user).is_none())
    }

    /// The move of a member that is under way.
    pub fn way_of(&self, user: UserId) -> Option<&MoveUnderWay> {
        self.under_way.iter().find(|way| way.user == user)
    }

    /// The moves that lead into a room.
    pub fn leading_to(&self, room: RoomId) -> impl Iterator<Item = &MoveUnderWay> {
        self.under_way.iter().filter(move |way| way.to == room)
    }
}

/// Why a room does not take who is held over it, in the words that stand at
/// the pointer.
pub fn why_not_here(refusal: MoveRefusal) -> &'static str {
    match refusal {
        MoveRefusal::AlreadyThere => msg::move_already_here(),
        MoveRefusal::MemberMayNotEnter => msg::move_they_cannot(),
        MoveRefusal::ActorMayNotEnter => msg::move_you_cannot(),
        MoveRefusal::Full => msg::move_full(),
    }
}
