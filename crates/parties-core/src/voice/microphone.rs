//! Which session has the microphone (decision D-14: several sessions, one
//! microphone).
//!
//! The user is in one voice room at a time, whatever the number of
//! servers: the session whose room that is has the microphone, sends it and
//! plays what it receives. Joining a room on another server moves the
//! microphone there, and the session that had it leaves its room.
//!
//! The machine is told what happens and answers with who has the
//! microphone now and who has to leave. It does no I/O; the engine sends
//! the leaving.

use std::collections::BTreeSet;

use crate::engine::SessionId;

/// The owner of the microphone and the sessions that are in a voice room,
/// or want to be in one again once they are connected.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Microphone {
    owner: Option<SessionId>,
    /// At most one per session of the engine.
    in_room: BTreeSet<SessionId>,
}

impl Microphone {
    /// The session that has the microphone.
    pub(crate) const fn owner(&self) -> Option<SessionId> {
        self.owner
    }

    /// A session is in a voice room now: the server confirmed the join, or
    /// a moderator moved it. It takes the microphone. Returns the sessions
    /// that have to leave their rooms.
    pub(crate) fn joined(&mut self, session: SessionId) -> Vec<SessionId> {
        self.in_room.insert(session);
        self.owner = Some(session);
        self.others(session)
    }

    /// A session is in no voice room any more: it left, was disconnected
    /// from voice, or could not come back to its room. The microphone is
    /// free when it had it.
    pub(crate) fn left(&mut self, session: SessionId) {
        self.in_room.remove(&session);
        if self.owner == Some(session) {
            self.owner = None;
        }
    }

    /// The user gives the microphone to a session, or to none. A session
    /// that gets it while another one is in a room displaces that one;
    /// with `None` every session keeps its room and none of them sends or
    /// plays. Returns the sessions that have to leave their rooms.
    pub(crate) fn claim(&mut self, owner: Option<SessionId>) -> Vec<SessionId> {
        self.owner = owner;
        match owner {
            Some(session) => self.others(session),
            None => Vec::new(),
        }
    }

    /// The sessions in a room other than `session`.
    fn others(&self, session: SessionId) -> Vec<SessionId> {
        self.in_room
            .iter()
            .copied()
            .filter(|other| *other != session)
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NIGHT: SessionId = SessionId(1);
    const DAY: SessionId = SessionId(2);
    const DUSK: SessionId = SessionId(3);

    #[test]
    fn joining_a_room_takes_the_microphone() {
        let mut microphone = Microphone::default();
        assert_eq!(microphone.owner(), None);
        assert!(microphone.joined(NIGHT).is_empty());
        assert_eq!(microphone.owner(), Some(NIGHT));
        // Another room on the same server: nothing moves.
        assert!(microphone.joined(NIGHT).is_empty());
        assert_eq!(microphone.owner(), Some(NIGHT));
    }

    #[test]
    fn a_room_on_another_server_moves_the_microphone() {
        let mut microphone = Microphone::default();
        microphone.joined(NIGHT);
        assert_eq!(microphone.joined(DAY), [NIGHT]);
        assert_eq!(microphone.owner(), Some(DAY));
        // The displaced session reports that it left: the owner stays.
        microphone.left(NIGHT);
        assert_eq!(microphone.owner(), Some(DAY));
        // And back.
        assert_eq!(microphone.joined(NIGHT), [DAY]);
        microphone.left(DAY);
        assert_eq!(microphone.owner(), Some(NIGHT));
    }

    #[test]
    fn leaving_the_room_frees_the_microphone() {
        let mut microphone = Microphone::default();
        microphone.joined(NIGHT);
        microphone.left(NIGHT);
        assert_eq!(microphone.owner(), None);
        // Leaving twice, or leaving without having joined, changes nothing.
        microphone.left(NIGHT);
        microphone.left(DAY);
        assert_eq!(microphone, Microphone::default());
    }

    #[test]
    fn a_session_that_lost_the_microphone_does_not_free_it() {
        let mut microphone = Microphone::default();
        microphone.joined(NIGHT);
        microphone.joined(DAY);
        // The displaced session ends before it could leave.
        microphone.left(NIGHT);
        assert_eq!(microphone.owner(), Some(DAY));
    }

    #[test]
    fn the_user_may_give_the_microphone_away_and_take_it_back() {
        let mut microphone = Microphone::default();
        // A session that is in no room may hold it: it sends once it is
        // in one.
        assert!(microphone.claim(Some(NIGHT)).is_empty());
        assert_eq!(microphone.owner(), Some(NIGHT));
        assert!(microphone.claim(Some(DAY)).is_empty());
        assert_eq!(microphone.owner(), Some(DAY));

        // On hold: the session keeps its room, nobody has the microphone.
        microphone.joined(DAY);
        assert!(microphone.claim(None).is_empty());
        assert_eq!(microphone.owner(), None);
        assert!(microphone.claim(Some(DAY)).is_empty());
        assert_eq!(microphone.owner(), Some(DAY));

        // Giving it to another session makes the one in a room leave.
        assert_eq!(microphone.claim(Some(NIGHT)), [DAY]);
        assert_eq!(microphone.owner(), Some(NIGHT));
    }

    #[test]
    fn every_other_session_in_a_room_is_displaced() {
        let mut microphone = Microphone::default();
        microphone.joined(NIGHT);
        // On hold, then a second session joins before the first has left.
        microphone.claim(None);
        microphone.joined(DAY);
        assert_eq!(microphone.joined(DUSK), [NIGHT, DAY]);
        assert_eq!(microphone.owner(), Some(DUSK));
        microphone.left(NIGHT);
        microphone.left(DAY);
        assert!(microphone.joined(DUSK).is_empty());
    }
}
