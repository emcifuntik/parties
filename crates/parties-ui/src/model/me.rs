//! The user as the window shows them: their name and picture, the voice
//! room they are in, and what holds their microphone or their sound off.

use super::{Avatar, PartyId, Presence, RoomId, Streams, UserId};
use crate::msg;

#[derive(Clone, Debug, PartialEq)]
pub struct SelfState {
    pub user: UserId,
    pub name: String,
    pub avatar: Avatar,
    pub presence: Presence,
    /// The voice room the user is in: in the party in front, or in
    /// another one ([`RoomRef::party`]). The voice block, mute, deafen,
    /// "Leave" and the Stream menu act on it.
    pub room: Option<RoomRef>,
    /// The voice room the user asked for, here or in another party, and is not
    /// let into yet: "Leave" ends that too. They are in [`Self::room`] until
    /// then, and it is never that one.
    pub going_into: Option<GoingInto>,
    /// The latency, the flags and the streams of the user's voice: of the
    /// party of [`Self::room`], or of the party in front outside a room.
    pub latency_ms: Option<u32>,
    pub muted: bool,
    pub deafened: bool,
    /// A moderator muted the user: they cannot unmute themselves.
    pub server_muted: bool,
    /// A moderator deafened the user: they cannot undeafen themselves.
    pub server_deafened: bool,
    pub streams: Streams,
}

impl SelfState {
    /// Somebody who is online and in no voice room, with nothing off.
    pub fn new(user: UserId, name: impl Into<String>, avatar: Avatar) -> Self {
        Self {
            user,
            name: name.into(),
            avatar,
            presence: Presence::Online,
            room: None,
            going_into: None,
            latency_ms: None,
            muted: false,
            deafened: false,
            server_muted: false,
            server_deafened: false,
            streams: Streams::default(),
        }
    }

    /// Whether there is a voice room to leave: one the user is in, or one
    /// they are on the way into.
    pub const fn can_leave(&self) -> bool {
        self.room.is_some() || self.going_into.is_some()
    }

    /// The voice room the user is on the way into, where it can be said.
    pub fn room_ahead(&self) -> Option<&RoomRef> {
        self.going_into.as_ref().and_then(GoingInto::room)
    }

    /// The voice room the user is in, when it is a room of the party in
    /// front: the one its room list marks and its middle shows.
    pub fn room_here(&self) -> Option<&RoomRef> {
        self.room.as_ref().filter(|room| room.party.is_none())
    }

    /// Whether nobody hears the user in the room they are in, and they did not
    /// choose that, nor a moderator.
    pub fn is_unheard(&self) -> bool {
        let silent = self.muted || self.deafened || self.held_by_moderator().is_some();
        !silent && self.room.as_ref().is_some_and(|room| room.unheard)
    }

    /// What the voice block says under the user's name: the room they
    /// are in, with its party when that is not the party in front, or
    /// their presence. A user nobody hears ([`Self::is_unheard`]) reads that
    /// instead: nothing else in the window looks wrong then.
    pub fn place(&self) -> String {
        match &self.room {
            Some(_) if self.is_unheard() => msg::voice_unheard().to_owned(),
            Some(RoomRef {
                name,
                party: Some(party),
                ..
            }) => msg::voice_in_room_of_party(name, party),
            Some(room) => msg::voice_in_room(&room.name),
            None => self.presence.label().to_owned(),
        }
    }

    /// The line under the call controls while a moderator holds the
    /// microphone or the sound off.
    pub fn held_by_moderator(&self) -> Option<&'static str> {
        match (self.server_muted, self.server_deafened) {
            (true, true) => Some(msg::voice_held_both()),
            (true, false) => Some(msg::voice_held_mute()),
            (false, true) => Some(msg::voice_held_deafen()),
            (false, false) => None,
        }
    }
}

/// A voice room by where it is.
#[derive(Clone, Debug, PartialEq)]
pub struct RoomRef {
    pub id: RoomId,
    pub name: String,
    /// The party the room is in, whether it is in front or not.
    pub party_id: PartyId,
    /// The name of that party, when it is not the party in front.
    pub party: Option<String>,
    /// The server has no track of the user's microphone there, for longer
    /// than a join takes: nobody hears them. The engine goes on asking.
    pub unheard: bool,
}

impl RoomRef {
    /// A room of the party in front, where the user is heard.
    pub fn here(id: RoomId, name: impl Into<String>, party_id: PartyId) -> Self {
        Self {
            id,
            name: name.into(),
            party_id,
            party: None,
            unheard: false,
        }
    }
}

/// Where a user who asked for a voice room is on the way to.
#[derive(Clone, Debug, PartialEq)]
pub enum GoingInto {
    Room(RoomRef),
    /// Into a room nobody can name: its party does not list it any more.
    Unknown,
}

impl GoingInto {
    pub const fn room(&self) -> Option<&RoomRef> {
        match self {
            Self::Room(room) => Some(room),
            Self::Unknown => None,
        }
    }
}

/// The menus that open upwards from the voice block.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VoiceBlockMenu {
    Stream,
    Presence,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixtures::{self, Pictures};

    #[test]
    fn a_user_nobody_hears_reads_it_unless_they_are_silent_anyway() {
        let mut me = fixtures::glass_shell(&Pictures::none()).me;
        (me.muted, me.deafened) = (false, false);
        (me.server_muted, me.server_deafened) = (false, false);
        assert_eq!(me.place(), "In General");
        if let Some(room) = &mut me.room {
            room.unheard = true;
        }
        assert_eq!(me.place(), msg::voice_unheard());
        for silent in [
            |me: &mut SelfState| me.muted = true,
            |me: &mut SelfState| me.deafened = true,
            |me: &mut SelfState| me.server_muted = true,
        ] {
            let mut me = me.clone();
            silent(&mut me);
            assert_eq!(me.place(), "In General");
        }
    }
}
