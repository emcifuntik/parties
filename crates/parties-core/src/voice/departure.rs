//! Why the session left its voice room, and why a share ended with it.
//!
//! The server says that a session left its room, and not who made it
//! leave: a request of the session itself, a moderator who moved or
//! disconnected the member, a room that was deleted. What it says comes
//! as events in one order, one after the other: the tracks of the session
//! end first, then its voice state says where it went, then a deleted room
//! goes. The session knows its own requests; the rest is read from that
//! order:
//!
//! * A leave or a join of the session's own was under way: the user's
//!   doing ([`LeaveCause::User`]), or the microphone went to a session of
//!   another party ([`LeaveCause::OtherParty`]).
//! * The voice state names another room: somebody moved the user
//!   ([`LeaveCause::Moved`]).
//! * It names none, and the room goes before [`LEAVE_CAUSE_GRACE`] is over
//!   ([`LeaveCause::Deleted`]); otherwise somebody took the user out
//!   ([`LeaveCause::Removed`]).
//!
//! A share whose track ended without a request of the session's own is
//! stopped at once, and what is said about it waits for the same events:
//! when the room follows, the share ended with the room; when nothing
//! follows within the grace, the server ended the share
//! ([`ShareEnd::Unpublished`]).
//!
//! Time is an argument: the session task gives the time since its origin.

use core::time::Duration;

use crate::limits::LEAVE_CAUSE_GRACE;
use crate::video::{ShareEnd, ShareKind};

/// Who or what took the user out of their voice room
/// ([`Change::LeftRoom`](crate::Change::LeftRoom),
/// [`ShareEnd::LeftRoom`]). The server does not say who did it; the
/// session reads it from its own requests and the order of the events.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum LeaveCause {
    /// The user left, or joined another room of the same party.
    User,
    /// The user joined a voice room of another party: there is one
    /// microphone, and one room it is in.
    OtherParty,
    /// Somebody else moved the user to another room of the party.
    Moved,
    /// Somebody else took the user out of voice, or the user lost the
    /// permission to be in the room.
    Removed,
    /// The room was deleted.
    Deleted,
}

/// A leave that is explained: what the session tells its readers.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Left {
    /// The room the session was in.
    pub channel_id: u64,
    /// Its name, as it was when the session left: a deleted room is gone
    /// from the state.
    pub name: String,
    /// The room the session went to, when it went to one.
    pub to: Option<u64>,
    /// Why.
    pub cause: LeaveCause,
    /// The shares that ended with the room.
    pub shares: Vec<ShareKind>,
}

/// What the machine decided: shares whose end can be told now, and the
/// leave of a room, in the order the session tells them (the room first).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Settled {
    /// The leave, when one was explained.
    pub left: Option<Left>,
    /// The shares that ended, and why.
    pub shares: Vec<(ShareKind, ShareEnd)>,
}

impl Settled {
    fn add_shares(&mut self, kinds: &[ShareKind], reason: &ShareEnd) {
        for kind in kinds {
            self.shares.push((*kind, reason.clone()));
        }
    }
}

/// A leave that waits for the room to go.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Waiting {
    channel_id: u64,
    name: String,
    shares: Vec<ShareKind>,
    until: Duration,
}

/// The state of the machine.
#[derive(Clone, Debug, Default)]
pub(crate) struct Departure {
    /// Why a join or a leave of the session's own is under way.
    own: Option<LeaveCause>,
    /// Shares whose track the server ended, not yet explained: at most one
    /// per kind.
    held: Vec<ShareKind>,
    /// When the held shares count as ended by the server.
    held_until: Option<Duration>,
    /// A leave to no room, waiting to learn whether the room was deleted.
    waiting: Option<Waiting>,
}

impl Departure {
    /// A join or a leave of the session's own is on its way to the server:
    /// the user's (`User`), or the session's for a session of another
    /// party that took the microphone (`OtherParty`).
    pub(crate) fn own_request(&mut self, cause: LeaveCause) {
        self.own = Some(cause);
    }

    /// The server answered it. Its events came before its answer.
    pub(crate) fn own_answered(&mut self) {
        self.own = None;
    }

    /// Why a join or a leave of the session's own is under way, if one is.
    pub(crate) const fn own(&self) -> Option<LeaveCause> {
        self.own
    }

    /// When the machine wants to be asked again ([`Self::poll`]).
    pub(crate) fn deadline(&self) -> Option<Duration> {
        let waiting = self.waiting.as_ref().map(|waiting| waiting.until);
        match (waiting, self.held_until) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        }
    }

    /// The server ended the track of a share while no join or leave of the
    /// session's own was under way. The share is stopped by the caller;
    /// what is said about it waits.
    pub(crate) fn track_ended(&mut self, kind: ShareKind, now: Duration) {
        if !self.held.contains(&kind) {
            self.held.push(kind);
        }
        self.held_until
            .get_or_insert(now.saturating_add(LEAVE_CAUSE_GRACE));
    }

    /// The session's room changed: `from` is the room it was in, with its
    /// name, `to` the room it is in now, `gone` whether `from` is gone from
    /// the state already, `shares` the shares that ended with it.
    pub(crate) fn room_changed(
        &mut self,
        from: Option<(u64, String)>,
        to: Option<u64>,
        gone: bool,
        shares: &[ShareKind],
        now: Duration,
    ) -> Settled {
        // A leave that waited is over: the session is in a room again, or
        // left another one.
        let mut settled = self.give_up_waiting();
        let mut ended: Vec<ShareKind> = core::mem::take(&mut self.held);
        self.held_until = None;
        for kind in shares {
            if !ended.contains(kind) {
                ended.push(*kind);
            }
        }
        let Some((channel_id, name)) = from else {
            // From no room: nothing was left. A share cannot run outside a
            // room; one that was held ended at the server.
            settled.add_shares(&ended, &ShareEnd::Unpublished);
            return settled;
        };
        let cause = match (self.own, to) {
            (Some(own), _) => own,
            (None, Some(_)) => LeaveCause::Moved,
            (None, None) if gone => LeaveCause::Deleted,
            (None, None) => {
                self.waiting = Some(Waiting {
                    channel_id,
                    name,
                    shares: ended,
                    until: now.saturating_add(LEAVE_CAUSE_GRACE),
                });
                return settled;
            }
        };
        settled.add_shares(&ended, &ShareEnd::LeftRoom(cause));
        settled.left = Some(Left {
            channel_id,
            name,
            to,
            cause,
            shares: ended,
        });
        settled
    }

    /// Looks again: a room that was waited for is gone (`exists` says
    /// which rooms the state holds), or the grace is over.
    pub(crate) fn poll(&mut self, exists: impl Fn(u64) -> bool, now: Duration) -> Settled {
        let mut settled = Settled::default();
        if let Some(waiting) = &self.waiting {
            let cause = if !exists(waiting.channel_id) {
                Some(LeaveCause::Deleted)
            } else if now >= waiting.until {
                Some(LeaveCause::Removed)
            } else {
                None
            };
            if let Some(cause) = cause
                && let Some(waiting) = self.waiting.take()
            {
                settled.add_shares(&waiting.shares, &ShareEnd::LeftRoom(cause));
                settled.left = Some(Left {
                    channel_id: waiting.channel_id,
                    name: waiting.name,
                    to: None,
                    cause,
                    shares: waiting.shares,
                });
            }
        }
        if self.held_until.is_some_and(|until| now >= until) {
            self.held_until = None;
            let held = core::mem::take(&mut self.held);
            settled.add_shares(&held, &ShareEnd::Unpublished);
        }
        settled
    }

    /// The connection is gone: what was held ended with it, and a leave
    /// that waited is not explained any more.
    pub(crate) fn disconnected(&mut self) -> Settled {
        let mut settled = Settled::default();
        let held = core::mem::take(&mut self.held);
        settled.add_shares(&held, &ShareEnd::Disconnected);
        if let Some(waiting) = self.waiting.take() {
            settled.add_shares(&waiting.shares, &ShareEnd::Disconnected);
        }
        self.held_until = None;
        self.own = None;
        settled
    }

    /// A leave that waited, and the shares held, are settled now as what
    /// they would have become: the room did not go meanwhile.
    fn give_up_waiting(&mut self) -> Settled {
        let mut settled = Settled::default();
        if let Some(waiting) = self.waiting.take() {
            let cause = LeaveCause::Removed;
            settled.add_shares(&waiting.shares, &ShareEnd::LeftRoom(cause));
            settled.left = Some(Left {
                channel_id: waiting.channel_id,
                name: waiting.name,
                to: None,
                cause,
                shares: waiting.shares,
            });
        }
        settled
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const T0: Duration = Duration::from_secs(10);

    fn ms(millis: u64) -> Duration {
        T0 + Duration::from_millis(millis)
    }

    fn room(id: u64) -> Option<(u64, String)> {
        Some((id, format!("Room {id}")))
    }

    #[test]
    fn a_leave_of_the_users_own_is_theirs() {
        let mut machine = Departure::default();
        machine.own_request(LeaveCause::User);
        let settled = machine.room_changed(room(1), None, false, &[ShareKind::Screen], T0);
        let left = settled.left.expect("explained at once");
        assert_eq!(left.cause, LeaveCause::User);
        assert_eq!(left.name, "Room 1");
        assert_eq!(
            settled.shares,
            [(ShareKind::Screen, ShareEnd::LeftRoom(LeaveCause::User))]
        );
        machine.own_answered();
        assert_eq!(machine.own(), None);
        assert_eq!(machine.deadline(), None);
    }

    #[test]
    fn a_room_of_another_party_takes_the_user_out_of_this_one() {
        let mut machine = Departure::default();
        machine.own_request(LeaveCause::OtherParty);
        let settled = machine.room_changed(room(1), None, false, &[ShareKind::Camera], T0);
        assert_eq!(
            settled.left.map(|left| left.cause),
            Some(LeaveCause::OtherParty)
        );
        assert_eq!(
            settled.shares,
            [(
                ShareKind::Camera,
                ShareEnd::LeftRoom(LeaveCause::OtherParty)
            )]
        );
    }

    #[test]
    fn a_move_by_somebody_else_ends_the_shares_whose_tracks_went_first() {
        let mut machine = Departure::default();
        // The server ends the track first: nothing is said yet.
        machine.track_ended(ShareKind::Screen, T0);
        assert_eq!(machine.deadline(), Some(T0 + LEAVE_CAUSE_GRACE));
        assert_eq!(machine.poll(|_| true, ms(10)), Settled::default());
        // Then the voice state names another room.
        let settled = machine.room_changed(room(1), Some(2), false, &[], ms(20));
        let left = settled.left.expect("a move is explained at once");
        assert_eq!((left.cause, left.to), (LeaveCause::Moved, Some(2)));
        assert_eq!(left.shares, [ShareKind::Screen]);
        assert_eq!(
            settled.shares,
            [(ShareKind::Screen, ShareEnd::LeftRoom(LeaveCause::Moved))]
        );
        assert_eq!(machine.deadline(), None);
    }

    #[test]
    fn a_room_that_goes_after_the_leave_was_deleted() {
        let mut machine = Departure::default();
        machine.track_ended(ShareKind::Screen, T0);
        let settled = machine.room_changed(room(1), None, false, &[ShareKind::Camera], ms(5));
        // To no room: it waits for the room to go.
        assert_eq!(settled, Settled::default());
        assert_eq!(machine.deadline(), Some(ms(5) + LEAVE_CAUSE_GRACE));
        assert_eq!(machine.poll(|_| true, ms(10)), Settled::default());
        let settled = machine.poll(|id| id != 1, ms(15));
        let left = settled.left.expect("the room went");
        assert_eq!(left.cause, LeaveCause::Deleted);
        assert_eq!(left.name, "Room 1");
        assert_eq!(left.shares, [ShareKind::Screen, ShareKind::Camera]);
        assert_eq!(settled.shares.len(), 2);
        assert_eq!(machine.deadline(), None);
    }

    #[test]
    fn a_room_that_is_gone_already_was_deleted() {
        let mut machine = Departure::default();
        let settled = machine.room_changed(room(1), None, true, &[], T0);
        assert_eq!(
            settled.left.map(|left| left.cause),
            Some(LeaveCause::Deleted)
        );
    }

    #[test]
    fn a_room_that_stays_was_left_by_a_removal() {
        let mut machine = Departure::default();
        machine.room_changed(room(1), None, false, &[], T0);
        let settled = machine.poll(|_| true, T0 + LEAVE_CAUSE_GRACE);
        assert_eq!(
            settled.left.map(|left| left.cause),
            Some(LeaveCause::Removed)
        );
        assert_eq!(machine.deadline(), None);
    }

    #[test]
    fn a_track_that_ends_alone_was_ended_by_the_server() {
        let mut machine = Departure::default();
        machine.track_ended(ShareKind::Camera, T0);
        // A second one in the same moment waits as long as the first.
        machine.track_ended(ShareKind::Screen, ms(100));
        assert_eq!(machine.deadline(), Some(T0 + LEAVE_CAUSE_GRACE));
        let settled = machine.poll(|_| true, T0 + LEAVE_CAUSE_GRACE);
        assert_eq!(settled.left, None);
        assert_eq!(
            settled.shares,
            [
                (ShareKind::Camera, ShareEnd::Unpublished),
                (ShareKind::Screen, ShareEnd::Unpublished)
            ]
        );
    }

    #[test]
    fn a_join_while_a_leave_waits_settles_it_as_a_removal() {
        let mut machine = Departure::default();
        machine.room_changed(room(1), None, false, &[ShareKind::Screen], T0);
        machine.own_request(LeaveCause::User);
        let settled = machine.room_changed(None, Some(3), false, &[], ms(50));
        assert_eq!(
            settled.left.map(|left| left.cause),
            Some(LeaveCause::Removed)
        );
        assert_eq!(
            settled.shares,
            [(ShareKind::Screen, ShareEnd::LeftRoom(LeaveCause::Removed))]
        );
    }

    #[test]
    fn a_lost_connection_ends_what_was_held() {
        let mut machine = Departure::default();
        machine.track_ended(ShareKind::Screen, T0);
        machine.own_request(LeaveCause::User);
        let settled = machine.disconnected();
        assert_eq!(settled.left, None);
        assert_eq!(
            settled.shares,
            [(ShareKind::Screen, ShareEnd::Disconnected)]
        );
        assert_eq!((machine.own(), machine.deadline()), (None, None));
    }
}
