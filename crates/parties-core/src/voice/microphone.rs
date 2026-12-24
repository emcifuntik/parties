//! Which session has the microphone (decision D-14: several sessions, one
//! microphone).
//!
//! The user is in one voice room at a time, whatever the number of
//! servers: the session whose room that is has the microphone, sends it and
//! plays what it receives. Joining a room on another server moves the
//! microphone there, and the session that had it leaves its room.
//!
//! Which room that is the user says, and the last press counts, whatever the
//! servers answer first: every press has a number, given where all sessions
//! meet, and a session that is let into a room by an older press than that of
//! another session takes nothing.
//!
//! The machine is told what happens, and says who has the microphone and
//! which rooms are over ([`Over`]). It does no I/O; each session compares its
//! room with that and leaves it by itself.

use crate::engine::SessionId;

/// The number of a press of the user about their voice room: a later press
/// has a greater one, on whichever session it was made.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct Press {
    number: u64,
    /// The room the user was in or on the way into was one of the session it
    /// was made on, and no "Leave" pressed elsewhere had ended it.
    is_there: bool,
}

impl Press {
    /// Whether the user was in a room of the session it was made on, or on
    /// the way into one.
    pub(crate) const fn is_there(self) -> bool {
        self.is_there
    }
}

/// The last press of the user about their voice room.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct LastPress {
    press: Press,
    session: SessionId,
    /// It asked for a room, and what became of it is not known yet.
    on_the_way: bool,
}

/// The rooms the user is not in any more: the ones an older press than this
/// led to. A "Leave" says so of every room, a room that lets the user in of
/// the rooms of the other sessions.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Over {
    press: Press,
    but_of: Option<SessionId>,
    /// The session "Leave" was pressed on, when that ended them.
    left_on: Option<SessionId>,
    /// That session did not take the press yet.
    awaited: bool,
}

impl Over {
    /// The press that ended them.
    pub(crate) const fn press(&self) -> Press {
        self.press
    }

    /// Whether they are over by a "Leave" that is on its way to `session`:
    /// it leaves when it has the press, and not twice.
    pub(crate) fn is_awaited_by(&self, session: SessionId) -> bool {
        self.awaited && self.left_on == Some(session)
    }

    /// Whether the room `press` led to on `session` is one of them.
    pub(crate) fn holds_for(&self, session: SessionId, press: Press) -> bool {
        self.but_of != Some(session) && self.press > press
    }
}

/// The owner of the microphone, the last press, and which rooms are over.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Microphone {
    owner: Option<SessionId>,
    last: Option<LastPress>,
    over: Over,
}

impl Microphone {
    /// The session that has the microphone.
    pub(crate) const fn owner(&self) -> Option<SessionId> {
        self.owner
    }

    /// The rooms the user is not in any more.
    pub(crate) const fn over(&self) -> Over {
        self.over
    }

    /// The session the user is on the way into a voice room of.
    pub(crate) fn on_the_way_to(&self) -> Option<SessionId> {
        self.last
            .filter(|last| last.on_the_way)
            .map(|last| last.session)
    }

    /// The user asked a session for a room, or, not `into_room`, to be in
    /// none. Returns the number of the press. A "Leave" ends every room; a
    /// room may refuse the user, and ends none yet.
    pub(crate) fn pressed(&mut self, session: SessionId, into_room: bool) -> Press {
        let before = self.last.map_or(0, |last| last.press.number);
        // Said here and not by the session: it may see both presses at once.
        let had_left = self.over.left_on.is_some_and(|on| on != session);
        let is_in = self.owner == Some(session) && !had_left;
        let press = Press {
            number: before + 1,
            is_there: is_in || self.on_the_way_to() == Some(session),
        };
        self.last = Some(LastPress {
            press,
            session,
            on_the_way: into_room,
        });
        if !into_room {
            self.over = Over {
                press,
                but_of: None,
                left_on: Some(session),
                awaited: true,
            };
        }
        press
    }

    /// A session took a press, or never will: a "Leave" is its own to carry
    /// out from here on.
    pub(crate) fn arrived(&mut self, session: SessionId, press: Press) {
        if self.over.is_awaited_by(session) && self.over.press <= press {
            self.over.awaited = false;
        }
    }

    /// A session knows what became of its presses up to `press`.
    pub(crate) fn settled(&mut self, session: SessionId, press: Press) {
        if let Some(last) = &mut self.last
            && last.session == session
            && last.press <= press
        {
            last.on_the_way = false;
        }
    }

    /// Whether the user pressed something on another session after `press`
    /// on this one.
    pub(crate) fn is_overtaken(&self, session: SessionId, press: Press) -> bool {
        self.last
            .is_some_and(|last| last.session != session && last.press > press)
    }

    /// A session is in the voice room `press` led to. It takes the
    /// microphone, and the rooms of the others are over, unless the user is
    /// elsewhere or on the way there since: then it returns `false`, and the
    /// session is to leave.
    pub(crate) fn joined(&mut self, session: SessionId, press: Press) -> bool {
        let too_late = self.is_overtaken(session, press) || self.over.holds_for(session, press);
        if too_late && self.owner != Some(session) {
            return false;
        }
        self.owner = Some(session);
        if press >= self.over.press {
            self.over = Over {
                press,
                but_of: Some(session),
                left_on: None,
                awaited: false,
            };
        }
        true
    }

    /// A session is in no voice room any more: it left, was disconnected
    /// from voice, or could not come back to its room. The microphone is
    /// free when it had it.
    pub(crate) fn left(&mut self, session: SessionId) {
        if self.owner == Some(session) {
            self.owner = None;
        }
    }

    /// A session is over, with whatever it was asked for.
    pub(crate) fn ended(&mut self, session: SessionId) {
        self.left(session);
        if let Some(last) = &mut self.last
            && last.session == session
        {
            last.on_the_way = false;
        }
    }

    /// The user gives the microphone to a session, or to none. The rooms of
    /// the other sessions are over then; with `None` every session keeps its
    /// room and none of them sends or plays.
    pub(crate) fn claim(&mut self, owner: Option<SessionId>) {
        self.owner = owner;
        if let Some(session) = owner {
            // The user's last word, as a press is; nobody is on the way for
            // it.
            let press = self.pressed(session, true);
            self.settled(session, press);
            self.over = Over {
                press,
                but_of: owner,
                left_on: None,
                awaited: false,
            };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NIGHT: SessionId = SessionId(1);
    const DAY: SessionId = SessionId(2);
    const DUSK: SessionId = SessionId(3);

    /// The user asks for a room of a session, and is let in.
    fn join(microphone: &mut Microphone, session: SessionId) -> Press {
        let before = microphone.over();
        let press = microphone.pressed(session, true);
        assert_eq!(microphone.over(), before, "the room may refuse the user");
        assert_eq!(microphone.on_the_way_to(), Some(session));
        assert!(microphone.joined(session, press));
        microphone.settled(session, press);
        assert_eq!(microphone.on_the_way_to(), None);
        press
    }

    /// The session a "Leave" was pressed on leaves for the press and not
    /// before it; the others leave at once.
    #[test]
    fn the_session_leave_was_pressed_on_waits_for_the_press() {
        let mut microphone = Microphone::default();
        join(&mut microphone, NIGHT);
        let first = microphone.pressed(NIGHT, false);
        let second = microphone.pressed(NIGHT, false);
        assert!(!microphone.over().is_awaited_by(DAY));
        microphone.arrived(DAY, second);
        microphone.arrived(NIGHT, first);
        assert!(microphone.over().is_awaited_by(NIGHT), "the second one");
        microphone.arrived(NIGHT, second);
        assert!(!microphone.over().is_awaited_by(NIGHT));
    }

    /// A "Leave" the server refuses keeps the user where they were, which is
    /// not where they never got to.
    #[test]
    fn a_press_knows_whether_the_user_was_in_a_room_of_its_session() {
        let mut microphone = Microphone::default();
        assert!(!microphone.pressed(NIGHT, false).is_there());
        assert!(!microphone.pressed(NIGHT, true).is_there());
        assert!(microphone.pressed(NIGHT, false).is_there(), "on the way");
        join(&mut microphone, NIGHT);
        assert!(microphone.pressed(NIGHT, false).is_there(), "in its room");
        join(&mut microphone, NIGHT);
        assert!(!microphone.pressed(DAY, false).is_there());
        join(&mut microphone, DAY);
        assert!(!microphone.pressed(NIGHT, false).is_there());
        // That one ended the room of the day, too.
        assert!(!microphone.pressed(DAY, false).is_there(), "left before");
        join(&mut microphone, DAY);
        assert!(microphone.pressed(DAY, false).is_there());
        assert!(microphone.pressed(DAY, false).is_there(), "refused, again");
    }

    #[test]
    fn joining_a_room_takes_the_microphone() {
        let mut microphone = Microphone::default();
        assert_eq!(microphone.owner(), None);
        let first = join(&mut microphone, NIGHT);
        assert_eq!(microphone.owner(), Some(NIGHT));
        assert!(!microphone.over().holds_for(NIGHT, first));
        // Another room on the same server: nothing moves.
        join(&mut microphone, NIGHT);
        assert_eq!(microphone.owner(), Some(NIGHT));
    }

    #[test]
    fn a_room_on_another_server_moves_the_microphone() {
        let mut microphone = Microphone::default();
        let night = join(&mut microphone, NIGHT);
        let day = join(&mut microphone, DAY);
        assert!(microphone.over().holds_for(NIGHT, night));
        assert!(!microphone.over().holds_for(DAY, day));
        assert_eq!(microphone.owner(), Some(DAY));
        // The other session reports that it left: the owner stays.
        microphone.left(NIGHT);
        assert_eq!(microphone.owner(), Some(DAY));
        // And back.
        let night = join(&mut microphone, NIGHT);
        assert!(microphone.over().holds_for(DAY, day));
        assert!(!microphone.over().holds_for(NIGHT, night));
        microphone.left(DAY);
        assert_eq!(microphone.owner(), Some(NIGHT));
    }

    #[test]
    fn leaving_the_room_frees_the_microphone() {
        let mut microphone = Microphone::default();
        join(&mut microphone, NIGHT);
        microphone.left(NIGHT);
        assert_eq!(microphone.owner(), None);
        // Leaving twice, or leaving without having joined, changes nothing.
        microphone.left(NIGHT);
        microphone.left(DAY);
        assert_eq!(microphone.owner(), None);
    }

    #[test]
    fn the_user_may_give_the_microphone_away_and_take_it_back() {
        let mut microphone = Microphone::default();
        // A session that is in no room may hold it: it sends once it is
        // in one.
        microphone.claim(Some(NIGHT));
        assert_eq!(microphone.owner(), Some(NIGHT));
        microphone.claim(Some(DAY));
        assert_eq!(microphone.owner(), Some(DAY));

        // On hold: the session keeps its room, nobody has the microphone.
        let day = join(&mut microphone, DAY);
        microphone.claim(None);
        assert_eq!(microphone.owner(), None);
        assert!(!microphone.over().holds_for(DAY, day));
        microphone.claim(Some(DAY));
        assert_eq!(microphone.owner(), Some(DAY));
        assert!(!microphone.over().holds_for(DAY, day));

        // Giving it to another session ends the room of the first.
        microphone.claim(Some(NIGHT));
        assert!(microphone.over().holds_for(DAY, day));
        assert_eq!(microphone.owner(), Some(NIGHT));
    }

    #[test]
    fn the_rooms_of_all_other_sessions_are_over() {
        let mut microphone = Microphone::default();
        let night = join(&mut microphone, NIGHT);
        // On hold, then a second session joins before the first has left.
        microphone.claim(None);
        let day = join(&mut microphone, DAY);
        let dusk = join(&mut microphone, DUSK);
        assert_eq!(microphone.owner(), Some(DUSK));
        for (session, press, over) in [(NIGHT, night, true), (DAY, day, true), (DUSK, dusk, false)]
        {
            assert_eq!(microphone.over().holds_for(session, press), over);
        }
    }

    #[test]
    fn a_room_that_lets_the_user_in_after_a_later_press_takes_nothing() {
        let mut microphone = Microphone::default();
        let first = microphone.pressed(NIGHT, true);
        let second = microphone.pressed(DAY, true);
        assert_eq!(microphone.on_the_way_to(), Some(DAY));
        assert!(microphone.is_overtaken(NIGHT, first));
        assert!(!microphone.is_overtaken(DAY, second));
        // The servers answer in the wrong order, and then in the right one.
        for order in [[NIGHT, DAY], [DAY, NIGHT]] {
            let mut microphone = microphone.clone();
            for session in order {
                if session == NIGHT {
                    assert!(!microphone.joined(NIGHT, first));
                    assert_ne!(microphone.owner(), Some(NIGHT));
                } else {
                    assert!(microphone.joined(DAY, second));
                    microphone.settled(DAY, second);
                }
            }
            assert_eq!(microphone.owner(), Some(DAY));
        }
    }

    /// Two presses on one session with a room of another between them that
    /// has let the user in: the first of them takes nothing any more, though
    /// the last press of all is on its session.
    #[test]
    fn an_older_join_of_the_session_pressed_last_takes_nothing() {
        let mut microphone = Microphone::default();
        let first = microphone.pressed(NIGHT, true);
        join(&mut microphone, DAY);
        let last = microphone.pressed(NIGHT, true);
        assert!(!microphone.joined(NIGHT, first));
        assert_eq!(microphone.owner(), Some(DAY));
        assert!(microphone.joined(NIGHT, last));
        assert_eq!(microphone.owner(), Some(NIGHT));
    }

    #[test]
    fn the_room_the_user_is_in_stays_theirs_until_the_other_lets_them_in() {
        let mut microphone = Microphone::default();
        let press = join(&mut microphone, NIGHT);
        let away = microphone.pressed(DAY, true);
        // A moderator moves the user, or their session comes back.
        assert!(microphone.joined(NIGHT, press));
        assert_eq!(microphone.owner(), Some(NIGHT));
        // The other room refuses them: nothing is on the way any more.
        microphone.settled(DAY, away);
        assert_eq!(microphone.on_the_way_to(), None);
        assert_eq!(microphone.owner(), Some(NIGHT));
        assert!(!microphone.over().holds_for(NIGHT, press));
    }

    #[test]
    fn a_leave_ends_every_room_whichever_session_it_was_pressed_on() {
        for pressed_on in [NIGHT, DAY] {
            let mut microphone = Microphone::default();
            let night = join(&mut microphone, NIGHT);
            let away = microphone.pressed(DAY, true);
            let leave = microphone.pressed(pressed_on, false);
            assert_eq!(microphone.on_the_way_to(), None);
            assert!(microphone.over().holds_for(NIGHT, night));
            microphone.left(NIGHT);
            assert!(!microphone.joined(DAY, away), "it was asked for before");
            assert_eq!(microphone.owner(), None);
            // An old press settles nothing of a newer one.
            microphone.pressed(pressed_on, true);
            microphone.settled(pressed_on, leave);
            assert_eq!(microphone.on_the_way_to(), Some(pressed_on));
            microphone.ended(pressed_on);
            assert_eq!(microphone.on_the_way_to(), None);
        }
    }
}
