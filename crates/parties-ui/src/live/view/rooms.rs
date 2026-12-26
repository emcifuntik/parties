//! What the window remembers of the user's presses about their voice room.

use super::super::source::SessionKey;

/// A press that asked for a voice room.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RoomPress {
    /// The join it became carries the number, and so does its end: the end of
    /// one the user took back by another press is not taken for that of the
    /// last.
    pub number: u32,
    pub session: SessionKey,
    pub room: u64,
}

/// The presses for a voice room: the number of the last, and the room it asked
/// for until that is answered or the user wants none. The engine names the
/// session the user is on the way to a room of
/// ([`Sources::on_the_way`](super::super::source::Sources)), and only the
/// window knows which of its rooms they pressed.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RoomPresses {
    last: u32,
    ahead: Option<RoomPress>,
}

impl RoomPresses {
    /// The press the user waits for the end of.
    pub const fn ahead(self) -> Option<RoomPress> {
        self.ahead
    }

    /// The user asks for a room: the number the join goes by.
    pub fn into_room(&mut self, session: SessionKey, room: u64) -> u32 {
        self.last = self.last.wrapping_add(1);
        self.ahead = Some(RoomPress {
            number: self.last,
            session,
            room,
        });
        self.last
    }

    /// The user wants to be in no room.
    pub const fn out(&mut self) {
        self.ahead = None;
    }

    /// The join with `number` ended, or was never made.
    pub fn ended(&mut self, number: u32) {
        self.ahead = self.ahead.filter(|ahead| ahead.number != number);
    }
}
