//! Going into a voice channel, and taking a member from one to another
//! (`docs/architecture/05-permissions-and-roles.md` section 7.2).
//!
//! The server enforces these, and the client asks them before anything is
//! sent: who can be taken hold of ([`check_move_from`]) and which channel
//! takes them ([`check_move_into`]).

use crate::denied::Denied;
use crate::gate::require;
use crate::hierarchy::check_moderate;
use crate::model::{MemberView, ServerView};
use crate::permissions::Permissions;

/// What anybody needs in a voice channel to be in it.
pub const ENTER_VOICE: Permissions = Permissions::VIEW_CHANNEL.union(Permissions::CONNECT);

/// May somebody who holds `held` in a voice channel be in it?
pub const fn check_enter(held: Permissions) -> Result<(), Denied> {
    require(held, ENTER_VOICE)
}

/// How many are in a voice channel, and how many it is for.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Seats {
    /// The sessions in it.
    pub taken: usize,
    /// How many it admits; 0 is no limit.
    pub limit: usize,
}

impl Seats {
    /// Whether the channel has no seat for one more who joins it holding
    /// `held` there. It is not asked for a member somebody else moves: a
    /// move does not count the limit.
    #[must_use]
    pub const fn full_for(self, held: Permissions) -> bool {
        self.limit > 0 && self.taken >= self.limit && !held.contains(Permissions::BYPASS_USER_LIMIT)
    }
}

/// May `actor` take `target` out of the voice channels they are in? `held`
/// is what the actor holds in all of those channels.
pub fn check_move_from(
    held: Permissions,
    actor: &MemberView<'_>,
    target: &MemberView<'_>,
    server: &ServerView<'_>,
) -> Result<(), Denied> {
    require(held, Permissions::MOVE_MEMBERS)?;
    check_moderate(actor, target, server)
}

/// Who goes into the other voice channel.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mover {
    /// A member somebody else moves, with what the member holds in the
    /// channel.
    Member(Permissions),
    /// The actor, who joins it.
    Actor(Seats),
}

/// Why a voice channel does not take who is moved.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum MoveRefusal {
    /// They are in it.
    AlreadyThere,
    /// The member may not be in it.
    MemberMayNotEnter,
    /// The actor may not be in it, and moves nobody to where they may not
    /// go themself.
    ActorMayNotEnter,
    /// It has no seat left for who joins it.
    Full,
}

/// Does a voice channel take who is moved? `there`: they are in it. `actor`:
/// what the actor holds in it. When several refusals apply it names the
/// first in the order of [`MoveRefusal`].
pub fn check_move_into(there: bool, actor: Permissions, who: Mover) -> Result<(), MoveRefusal> {
    if there {
        return Err(MoveRefusal::AlreadyThere);
    }
    if let Mover::Member(held) = who {
        check_enter(held).map_err(|_| MoveRefusal::MemberMayNotEnter)?;
    }
    check_enter(actor).map_err(|_| MoveRefusal::ActorMayNotEnter)?;
    match who {
        Mover::Actor(seats) if seats.full_for(actor) => Err(MoveRefusal::Full),
        Mover::Actor(_) | Mover::Member(_) => Ok(()),
    }
}
