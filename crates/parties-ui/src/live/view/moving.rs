//! The members the user moved to another voice room, until each move is
//! over.
//!
//! The party answers a move and says that the member is in another room
//! separately, in either order. Until both are known the window has the
//! member in the room they were in, and does not move them once more.

use core::time::Duration;

use crate::live::limits::{MAX_MOVING_MEMBERS, MOVE_SAID_AFTER, MOVE_SEEN_WITHIN};

/// Which move it is, of all the window asked for: an answer that comes late
/// is about the move it answers and not about the next one of the member.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MoveNumber(u64);

/// One member on the way to another voice room.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MovingMember {
    number: MoveNumber,
    pub party: u64,
    pub user: u64,
    /// The room they go to.
    pub to: u64,
    /// The room says "Moving": the move takes longer than most.
    pub said: bool,
    /// The rooms their sessions were in when the party was asked.
    from: Vec<u64>,
    /// The party said that it moved them.
    taken: bool,
    /// When "Moving" comes, or, once the party moved them, when the window
    /// stops waiting to see it. In milliseconds since the Unix epoch.
    due_ms: i64,
}

/// Every move that is under way: at most one for a member.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MovingMembers {
    moves: Vec<MovingMember>,
    /// The number of the last move that was begun.
    last: u64,
}

/// Why a move was not begun.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NotBegun {
    /// The member is on the way already.
    UnderWay,
    /// As many members are on the way as the window follows.
    TooMany,
}

fn after(now_ms: i64, wait: Duration) -> i64 {
    now_ms.saturating_add(i64::try_from(wait.as_millis()).unwrap_or(i64::MAX))
}

impl MovingMembers {
    /// The moves in one party.
    pub fn in_party(&self, party: u64) -> impl Iterator<Item = &MovingMember> {
        let moves = self.moves.iter();
        moves.filter(move |moving| moving.party == party)
    }

    /// The user asked for a move of `user`, who is in the rooms `from`.
    /// Returns the number the party's answer will name it by.
    pub fn begin(
        &mut self,
        party: u64,
        user: u64,
        (from, to): (Vec<u64>, u64),
        now_ms: i64,
    ) -> Result<MoveNumber, NotBegun> {
        if self.is_on_the_way(party, user) {
            return Err(NotBegun::UnderWay);
        }
        if self.moves.len() >= MAX_MOVING_MEMBERS {
            return Err(NotBegun::TooMany);
        }
        self.last = self.last.wrapping_add(1);
        let number = MoveNumber(self.last);
        self.moves.push(MovingMember {
            number,
            party,
            user,
            to,
            said: false,
            from,
            taken: false,
            due_ms: after(now_ms, MOVE_SAID_AFTER),
        });
        Ok(number)
    }

    /// The party said that it moved the member.
    pub fn taken(&mut self, number: MoveNumber, now_ms: i64) {
        let mut moves = self.moves.iter_mut();
        if let Some(moving) = moves.find(|moving| moving.number == number) {
            moving.taken = true;
            moving.due_ms = after(now_ms, MOVE_SEEN_WITHIN);
        }
    }

    /// The party did not move the member, or was not asked.
    pub fn failed(&mut self, number: MoveNumber) {
        self.moves.retain(|moving| moving.number != number);
    }

    /// Whether a member is on the way to another room.
    pub fn is_on_the_way(&self, party: u64, user: u64) -> bool {
        self.in_party(party).any(|moving| moving.user == user)
    }

    /// Lets go of the moves one sees the end of: `rooms` says which rooms
    /// the sessions of a member of a party are in, and `None` for a party
    /// that is not connected.
    pub fn keep(&mut self, rooms: impl Fn(u64, u64) -> Option<Vec<u64>>) {
        self.moves.retain(|moving| {
            rooms(moving.party, moving.user).is_some_and(|rooms| rooms == moving.from)
        });
    }

    /// Time passed.
    pub fn tick(&mut self, now_ms: i64) {
        self.moves
            .retain(|moving| !moving.taken || moving.due_ms > now_ms);
        for moving in &mut self.moves {
            moving.said |= moving.due_ms <= now_ms;
        }
    }

    /// When the next move has something new to show.
    pub fn next_due(&self) -> Option<i64> {
        self.moves
            .iter()
            .filter(|moving| moving.taken || !moving.said)
            .map(|moving| moving.due_ms)
            .min()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PARTY: u64 = 1;
    const JONAS: u64 = 8;
    const NOW: i64 = 10_000;

    fn begun() -> (MovingMembers, MoveNumber) {
        let mut moving = MovingMembers::default();
        let number = moving
            .begin(PARTY, JONAS, (vec![50], 51), NOW)
            .expect("the first move of Jonas");
        (moving, number)
    }

    fn users(moving: &MovingMembers) -> Vec<u64> {
        moving.in_party(PARTY).map(|moving| moving.user).collect()
    }

    #[test]
    fn a_member_is_on_the_way_at_most_once_and_the_moves_are_bounded() {
        let (mut moving, _) = begun();
        let again = moving.begin(PARTY, JONAS, (vec![50], 52), NOW);
        assert_eq!(again, Err(NotBegun::UnderWay));
        assert_eq!(moving.in_party(PARTY).next().map(|one| one.to), Some(51));
        // The same id in another party is somebody else.
        assert!(moving.begin(2, JONAS, (vec![50], 51), NOW).is_ok());
        for user in 100.. {
            if moving.begin(PARTY, user, (vec![50], 51), NOW) == Err(NotBegun::TooMany) {
                assert_eq!(moving.moves.len(), MAX_MOVING_MEMBERS);
                break;
            }
        }
    }

    #[test]
    fn a_slow_move_is_said_once_and_a_quick_one_never() {
        let (mut moving, _) = begun();
        let due = moving.next_due().expect("the word is yet to come");
        assert_eq!(due, NOW + 300);
        moving.tick(due - 1);
        assert!(!moving.moves[0].said);
        moving.tick(due);
        assert!(moving.moves[0].said);
        assert_eq!(moving.next_due(), None, "nothing more to wait for");
    }

    #[test]
    fn a_move_is_over_when_it_is_seen_and_not_when_it_is_answered() {
        let (mut moving, number) = begun();
        moving.taken(number, NOW);
        moving.keep(|_, _| Some(vec![50]));
        assert_eq!(
            users(&moving),
            [JONAS],
            "the window has them where they were"
        );
        moving.keep(|_, _| Some(vec![51]));
        assert_eq!(users(&moving), [0; 0]);
    }

    #[test]
    fn a_refusal_a_lost_party_and_time_end_a_move() {
        let (mut moving, number) = begun();
        moving.failed(number);
        assert_eq!(users(&moving), [0; 0], "refused");

        let (mut moving, _) = begun();
        moving.keep(|_, _| None);
        assert_eq!(users(&moving), [0; 0], "the party is not connected");

        // Moved, and back before the window looked.
        let (mut moving, number) = begun();
        moving.taken(number, NOW);
        let due = moving.next_due().expect("the window waits to see it");
        moving.tick(due);
        assert_eq!(users(&moving), [0; 0]);
    }

    #[test]
    fn a_late_answer_is_not_about_the_next_move_of_the_member() {
        let (mut moving, first) = begun();
        moving.keep(|_, _| Some(vec![52]));
        let second = moving
            .begin(PARTY, JONAS, (vec![52], 51), NOW)
            .expect("the first is over");
        moving.failed(first);
        assert_eq!(users(&moving), [JONAS], "the second is under way");
        moving.taken(first, NOW);
        moving.tick(NOW + 60_000);
        assert_eq!(users(&moving), [JONAS], "and was not answered");
        moving.failed(second);
        assert_eq!(users(&moving), [0; 0]);
    }
}
