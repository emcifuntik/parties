//! The user as the window shows them: who they are, the voice room they are
//! in and what their microphone and sound do.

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
    /// The voice room the user is in, when it is a room of the party in
    /// front: the one its room list marks and its middle shows.
    pub fn room_here(&self) -> Option<&RoomRef> {
        self.room.as_ref().filter(|room| room.party.is_none())
    }

    /// What the voice block says under the user's name: the room they
    /// are in, with its party when that is not the party in front, or
    /// their presence.
    pub fn place(&self) -> String {
        match &self.room {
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
}

impl RoomRef {
    /// A room of the party in front.
    pub fn here(id: RoomId, name: &str, party_id: PartyId) -> Self {
        Self {
            id,
            name: name.to_owned(),
            party_id,
            party: None,
        }
    }
}

/// The menus that open upwards from the voice block.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VoiceBlockMenu {
    Stream,
    Presence,
}
